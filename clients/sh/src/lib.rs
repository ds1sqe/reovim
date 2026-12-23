#![no_std]
#![forbid(unsafe_code)]
//! Line editing and declaration-based completion for typed surfaces.

extern crate alloc;
mod complete;
mod line;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
pub use complete::{Completion, complete};
pub use line::{Act, Line};
use reovim_kernel_interface::{Calls, Error, Flags, Rd};
use reovim_sdk::{ops, walk::ROOT};
const HELP: usize = 32;

fn declared(
    ctx: &dyn Calls,
    shell: &Shell,
) -> Result<Vec<reovim_client_api::exec::Command>, Error> {
    let surface = shell.surface.as_ref().ok_or(Error::Invalid)?;
    let rd = reovim_sdk::cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let method = &reovim_client_api::exec::decl().methods[3];
    let out = ops::call(
        ctx,
        rd,
        reovim_client_api::exec::hash(),
        method,
        reovim_sdk::encode(surface),
    )?;
    let output = reovim_sdk::decode(&out)?;
    let metadata: reovim_client_api::exec::Metadata =
        reovim_sdk::decode(&ops::bytes(ctx, output)?)?;
    Ok(metadata.commands)
}

fn declared_line(command: &reovim_client_api::exec::Command) -> String {
    if command.doc.is_empty() {
        return command.form.clone();
    }
    let pad = HELP.saturating_sub(command.form.chars().count()).max(2);
    format!("{}{}{}", command.form, " ".repeat(pad), command.doc)
}

/// The surface and cached cwd used for prompts and path completion.
#[derive(Clone, Debug)]
pub struct Shell {
    surface: Option<String>,
    cwd: Rd,
    path: String,
}
impl Default for Shell {
    fn default() -> Self {
        Self::at(ROOT, "/".into())
    }
}
impl Shell {
    /// Start completion at a known directory.
    #[must_use]
    pub const fn at(cwd: Rd, path: String) -> Self {
        Self { surface: None, cwd, path }
    }
    /// Bind prompt and completion state to this surface's env child.
    ///
    /// ```ignore
    /// shell.bind(ctx, surface_home)?;
    /// ```
    ///
    /// # Errors
    /// Invalid cwd paths and environment failures propagate.
    pub fn bind(&mut self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let path = ops::where_is(ctx, home)?;
        self.surface = Some(path);
        if reovim_sdk::env::get(ctx, home, "cwd")?.is_none() {
            reovim_sdk::env::set(
                ctx,
                home,
                reovim_sdk::env::Level::Surface,
                "cwd",
                &self.path,
            )?;
        }
        self.refresh(ctx)
    }

    /// Refresh cached cwd values after another consumer sets the env.
    ///
    /// ```ignore
    /// shell.refresh(ctx)?;
    /// ```
    ///
    /// # Errors
    /// Tree and environment failures propagate.
    pub fn refresh(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(surface) = &self.surface else { return Ok(()) };
        let home = reovim_sdk::cell::resolve(ctx, ROOT, surface)?;
        let path = reovim_sdk::env::get(ctx, home, "cwd")?
            .unwrap_or_else(|| "/".into());
        if path == self.path {
            return Ok(());
        }
        let cwd = reovim_sdk::cell::resolve(ctx, ROOT, &path)?;
        if !ops::info(ctx, cwd)?.flags.contains(Flags::CONTAINER) {
            return Err(Error::Unsupported);
        }
        self.cwd = cwd;
        self.path = ops::where_is(ctx, cwd)?;
        Ok(())
    }

    /// The rd a relative target is read from.
    #[must_use]
    pub const fn cwd(&self) -> Rd {
        self.cwd
    }

    /// Where the line stands, as `pwd` prints it.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `<path> > `, the prompt the line is drawn after.
    #[must_use]
    pub fn prompt(&self) -> String {
        format!("{} > ", self.path)
    }
}
/// The executor's usage line for one declared name.
#[must_use]
pub fn form(ctx: &dyn Calls, shell: &Shell, name: &str) -> Option<String> {
    declared(ctx, shell)
        .ok()?
        .iter()
        .find(|command| command.name == name)
        .map(declared_line)
}
