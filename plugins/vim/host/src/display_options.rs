//! Shared set-word execution and the adapters for Client-owned settings.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use reovim_client_api::{chrome::theme, windows::scrolling};
use reovim_kernel_interface::{Calls, Error, Handle, Kind, Rd, Rights};
use reovim_plugin_vim::options::{self, OptionSpec};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

use crate::{Editor, options_list::Previous};

impl Editor {
    pub(super) fn set_options(
        &self,
        ctx: &dyn Calls,
        words: &str,
    ) -> Result<String, Error> {
        let origin = self.preview_origin()?;
        let mut rows = Vec::new();
        let mut failed = None;
        let mut words = words.split_whitespace();
        while failed.is_none()
            && let Some(word) = words.next()
        {
            match self.option_word(ctx, origin, word)? {
                Ok(Some(row)) => rows.push(row),
                Ok(None) => (),
                Err(error) => failed = Some(error),
            }
        }
        if let Some(origin) = origin {
            self.redraw_options(ctx, origin)?;
        }
        self.publish_options(ctx)?;
        self.publish_hints(ctx)?;
        if failed.is_some() && !self.initializing.get() {
            self.messages.borrow().push(ctx, 6, &rows.join(", "))?;
        }
        if let Some(error) = failed {
            self.fails(&error);
            return Ok(error);
        }
        if origin.is_none()
            && !self.initializing.get()
            && rows.iter().any(|row| row.starts_with("point"))
        {
            rows.extend(self.point_sample(ctx)?);
        }
        Ok(if self.initializing.get() {
            String::new()
        } else {
            rows.join(", ")
        })
    }

    fn option_word(
        &self,
        ctx: &dyn Calls,
        origin: Option<reovim_kernel_interface::Rd>,
        word: &str,
    ) -> Result<Result<Option<String>, String>, Error> {
        let parsed = match options::parse(word) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => return Ok(Ok(None)),
            Err(message) => return Ok(Err(message)),
        };
        let spec = parsed.spec;
        let preview = if origin.is_some() && parsed.writes() {
            self.vim.borrow().source()
        } else {
            None
        };
        if !spec.client_owned() && self.initializing.get() {
            return Ok(self.vim.borrow_mut().init_option(parsed).map(Some));
        }
        if !spec.client_owned() {
            let target = origin.unwrap_or(self.stay()?.window);
            return self.vim_option_word(target, parsed, preview);
        }
        self.client_word(ctx, parsed, word, preview)
    }

    fn vim_option_word(
        &self,
        target: Rd,
        word: options::Word<'_>,
        preview: Option<Rd>,
    ) -> Result<Result<Option<String>, String>, Error> {
        let spec = word.spec;
        let old = preview
            .map(|_| self.vim.borrow().opening_option(target, spec))
            .transpose()?;
        let result = self.vim.borrow_mut().preview_option(target, word)?;
        if result.is_ok()
            && let Some((source, old)) = preview.zip(old)
        {
            let after = self.vim.borrow().opening_option(target, spec)?;
            self.remember_option(
                source,
                spec,
                Previous::Vim(old),
                Previous::Vim(after),
            )?;
        }
        Ok(result.map(Some))
    }

    fn client_word(
        &self,
        ctx: &dyn Calls,
        parsed: options::Word<'_>,
        word: &str,
        preview: Option<Rd>,
    ) -> Result<Result<Option<String>, String>, Error> {
        let spec = parsed.spec;
        let theme = (preview.is_some() && spec.name == "colorscheme")
            .then(|| current_theme(ctx))
            .transpose()?;
        let before = if let Some(theme) = &theme {
            theme.name.clone()
        } else {
            client_value(ctx, spec.name)?
        };
        let Some(value) = requested(ctx, parsed, &before)? else {
            return Ok(Ok(Some(spec.feedback(&before, false))));
        };
        let result = write_client(ctx, spec.name, &value);
        if spec.name == "colorscheme"
            && matches!(result, Err(Error::Invalid | Error::Gone))
        {
            return Ok(Err(format!(
                "E185: Cannot find color scheme '{}'",
                value.escape_debug()
            )));
        }
        if result == Err(Error::Invalid) {
            return Ok(Err(format!("E474: Invalid argument: {word}")));
        }
        result?;
        let after = client_value(ctx, spec.name)?;
        if let Some(source) = preview {
            use Previous::{Client, Theme};
            let (old, written) = match theme {
                Some(old) => (Theme(old), Theme(current_theme(ctx)?)),
                None => (Client(before.clone()), Client(after.clone())),
            };
            self.remember_option(source, spec, old, written)?;
        }
        if before != after {
            self.client_option_changed(ctx, spec)?;
        }
        Ok(Ok(Some(spec.feedback(&after, before == after))))
    }

    pub(super) fn client_option_changed(
        &self,
        ctx: &dyn Calls,
        spec: &OptionSpec,
    ) -> Result<(), Error> {
        let legacy = self.legacy.borrow();
        let stays = self.stays.borrow();
        let cells = stays.values().map(|s| &s.cells).chain(legacy.iter());
        for cells in cells {
            let (rd, _) = cells
                .options
                .iter()
                .find(|(_, s)| s.name == spec.name)
                .ok_or(Error::Invalid)?;
            ctx.changed(*rd, Kind::Modify)?;
            ctx.changed(cells.options_root, Kind::Modify)?;
        }
        Ok(())
    }
}

pub fn client_value(ctx: &dyn Calls, name: &str) -> Result<String, Error> {
    match name {
        "colorscheme" => Ok(current_theme(ctx)?.name),
        "kinetic" => {
            at(ctx, "/self/dev/scrolling", Rights::READ, |mut c, h| {
                scrolling::Call(&mut c, h)
                    .kinetic()
                    .map(|on| u8::from(on).to_string())
            })
        }
        _ => {
            let rd = display_cell(ctx, name)?;
            let raw = ops::bytes(ctx, rd)?;
            let value =
                core::str::from_utf8(&raw).map_err(|_| Error::Invalid)?;
            Ok(value.trim_end().into())
        }
    }
}

pub fn write_client(
    ctx: &dyn Calls,
    name: &str,
    value: &str,
) -> Result<(), Error> {
    match name {
        "colorscheme" => {
            let rd = cell::resolve(ctx, ROOT, "/self/dev/theme")?;
            let preset = ops::lookup(ctx, rd, value)?;
            install_theme(ctx, decode(&ops::bytes(ctx, preset)?)?)
        }
        "kinetic" => {
            at(ctx, "/self/dev/scrolling", Rights::WRITE, |mut c, h| {
                scrolling::Call(&mut c, h).configure(value == "1")
            })
        }
        _ => ops::put(ctx, display_cell(ctx, name)?, value.as_bytes().to_vec())
            .map(drop),
    }
}

fn display_cell(
    ctx: &dyn Calls,
    name: &str,
) -> Result<reovim_kernel_interface::Rd, Error> {
    cell::resolve(ctx, ROOT, &format!("/self/dev/display/0/options/{name}"))
}

pub fn current_theme(ctx: &dyn Calls) -> Result<theme::Theme, Error> {
    at(ctx, "/self/dev/theme", Rights::READ, |mut c, h| {
        theme::Call(&mut c, h).current()
    })
}

pub fn install_theme(
    ctx: &dyn Calls,
    theme: theme::Theme,
) -> Result<(), Error> {
    at(ctx, "/self/dev/theme", Rights::WRITE, |mut c, h| {
        theme::Call(&mut c, h).set(theme)
    })
}

fn at<T>(
    ctx: &dyn Calls,
    path: &str,
    rights: Rights,
    call: impl FnOnce(&dyn Calls, Handle) -> Result<T, Error>,
) -> Result<T, Error> {
    let h = ctx.open(cell::resolve(ctx, ROOT, path)?, rights)?;
    let result = call(ctx, h);
    ops::close(ctx, h)?;
    result
}

pub fn requested(
    ctx: &dyn Calls,
    word: options::Word<'_>,
    current: &str,
) -> Result<Option<String>, Error> {
    word.value(current, |path, current| next_preset(ctx, path, current))
}

fn next_preset(
    ctx: &dyn Calls,
    path: &str,
    current: &str,
) -> Result<String, Error> {
    let root = cell::resolve(ctx, ROOT, path)?;
    let mut names = Vec::new();
    for rd in ops::children(ctx, root)? {
        names.push(crate::named(ctx, rd)?);
    }
    let first = names.first().ok_or(Error::Gone)?;
    let next = names
        .iter()
        .position(|s| s == current)
        .and_then(|i| names.get(i + 1))
        .unwrap_or(first);
    Ok(next.clone())
}

#[test]
fn scheme_successors_follow_all_registered_presets() {
    use reovim_kernel_interface::{DriverId, Flags};
    let rig = reovim_rig::Rig::new("scheme-successors");
    let host = rig.host();
    let ctx = host.own();
    let node = |parent, name, flags| {
        let rd = ctx.register(DriverId(0), parent, Some(name)).unwrap();
        ctx.report(rd, flags, &[]).unwrap();
        rd
    };
    let directory = Flags::READ.union(Flags::CONTAINER);
    let dev = node(reovim_client::SELF, "dev", directory);
    let themes = node(dev, "theme", directory);
    for name in ["default", "alternate", "sepia"] {
        node(themes, name, Flags::READ);
    }
    let cycle = options::parse("colorscheme!").unwrap().unwrap();
    for (from, to) in [
        ("custom", "default"),
        ("default", "alternate"),
        ("alternate", "sepia"),
        ("sepia", "default"),
    ] {
        assert_eq!(requested(&ctx, cycle, from).unwrap().as_deref(), Some(to));
    }
}
