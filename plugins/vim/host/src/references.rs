//! Document navigation in the window that owns the jump.

use alloc::format;
use alloc::string::{String, ToString};
use core::fmt::Write as _;

use reovim_client_api::reference;
use reovim_fs_api::climb;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_plugin_vim::heading_line;
use reovim_sdk::{cell, ops, path};

use crate::output::ListingKind;
use crate::{E32, Editor, Mode, Stay, Vim};

/// What stands at the end of a climb, `None` where nothing does or a `..`
/// led nowhere.
fn present(
    ctx: &dyn Calls,
    climbed: Result<(Rd, &str), Error>,
) -> Result<Option<Rd>, Error> {
    let Ok((from, path)) = climbed else { return Ok(None) };
    match cell::resolve(ctx, from, path) {
        Ok(target) => Ok(Some(target)),
        Err(Error::Gone) => Ok(None),
        Err(error) => Err(error),
    }
}

enum Reference {
    Link(String),
    Plain(String),
    Selected(String),
    Jump(String),
    Missing(String),
}

impl Editor {
    /// Supply the absolute home directory of the filesystem being edited.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.set_home_directory(Some("/home/reader".into()));
    /// ```
    pub fn set_home_directory(&self, home: Option<String>) {
        self.home_directory.replace(home.filter(|h| h.starts_with('/')));
    }

    /// Supply the name of the host that has the files being edited. Without
    /// one, no copied reference has a host.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.set_host_name(Some("x1c".into()));
    /// ```
    pub fn set_host_name(&self, host: Option<String>) {
        self.host_name.replace(host);
    }

    /// Have `source` open at `locator` when it is first shown.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.open_at(reovim_kernel_interface::Rd(7), "12-14");
    /// ```
    pub fn open_at(&self, source: Rd, locator: &str) {
        self.places.borrow_mut().insert(source, locator.into());
    }

    /// The place `asked` for in `source`, or else the one it waits with.
    pub(super) fn place_in(
        &self,
        source: Option<Rd>,
        asked: String,
        arriving: bool,
    ) -> String {
        let waits = source.and_then(|rd| self.places.borrow_mut().remove(&rd));
        waits.filter(|_| asked.is_empty() && !arriving).unwrap_or(asked)
    }

    /// Land at `place` in the window that has the cursor, if one is given.
    pub(super) fn placed(&self, place: &str) {
        if !place.is_empty() {
            self.vim.borrow_mut().open_locator(place);
        }
    }

    /// Land at `place` in the file already shown, without its selection.
    pub(super) fn reopened(&self, place: &str) {
        if !place.is_empty() {
            let mut vim = self.vim.borrow_mut();
            vim.deselect();
            vim.goto(place);
        }
    }

    pub(super) fn window_point(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        vim: &Vim,
        active: bool,
    ) -> Result<String, Error> {
        let source = vim.window_source(stay.window)?;
        let Some(path) =
            self.where_source(ctx, false, source, stay.name.as_deref())?
        else {
            return Ok(format!("{E32}\n"));
        };
        let locator = if active && matches!(vim.mode(), Mode::Visual(_)) {
            vim.locator(false, None, false)
        } else {
            let line = match vim.window_page_wanted(stay.window)? {
                Some(want) => want.line,
                None => vim.window_position(stay.window)?.0,
            };
            (line + 1).to_string()
        };
        let point = reference::format(
            &path,
            self.home_directory.borrow().as_deref(),
            locator,
        );
        Ok(format!("{point}\n"))
    }

    pub(super) fn go_to_position(
        &self,
        ctx: &dyn Calls,
        file_key: bool,
    ) -> Result<(), Error> {
        if !self.follow_document(ctx, file_key)? {
            self.fails(no_reference(file_key));
        }
        Ok(())
    }

    fn follow_document(
        &self,
        ctx: &dyn Calls,
        file_key: bool,
    ) -> Result<bool, Error> {
        let output = self.active_output()?;
        let (origin, kind) = output.unzip();
        let window = origin.unwrap_or(self.stay()?.window);
        if !self.stays.borrow().contains_key(&window) {
            self.fails("The window that opened this listing has closed");
            return Ok(true);
        }
        let target = self.cursor_reference(ctx, file_key, kind)?;
        self.vim.borrow_mut().deselect();
        let Some(target) = target else {
            return Ok(false);
        };
        self.visit_reference(ctx, origin, window, &target, file_key)
    }

    fn cursor_reference(
        &self,
        ctx: &dyn Calls,
        file_key: bool,
        kind: Option<ListingKind>,
    ) -> Result<Option<Reference>, Error> {
        let vim = self.vim.borrow();
        if file_key && let Some(name) = vim.selected_reference() {
            return Ok(Some(Reference::Selected(name.into())));
        }
        if kind == Some(ListingKind::Jumps) {
            let row = vim.text().lines().nth(vim.position().0);
            let name = row.and_then(|row| row.split('\t').nth(1));
            return Ok(name.map(|name| Reference::Jump(name.into())));
        }
        let name = self.wherever(ctx, false)?;
        if name.as_deref().is_some_and(reference::markdown)
            && let Some(link) = vim.link_at_cursor()
        {
            return Ok(Some(match link {
                Ok(name) => Reference::Link(name.into()),
                Err(label) => Reference::Missing(label.into()),
            }));
        }
        Ok(vim.plain_reference(file_key).map(|p| Reference::Plain(p.into())))
    }

    fn visit_reference(
        &self,
        ctx: &dyn Calls,
        origin: Option<Rd>,
        window: Rd,
        reference: &Reference,
        file_key: bool,
    ) -> Result<bool, Error> {
        let (target, strict) = match reference {
            Reference::Link(name)
            | Reference::Selected(name)
            | Reference::Jump(name) => (name, true),
            Reference::Plain(name) => (name, !file_key),
            Reference::Missing(label) => {
                self.missing_file(label);
                return Ok(true);
            }
        };
        if target.starts_with("https://") || target.starts_with("http://") {
            self.says(&format!("Web link: {target}"));
            return Ok(true);
        }
        let source = self.vim.borrow().window_source(window)?;
        let found = |name: &str| {
            self.document_target(ctx, source, name, strict) != Ok(None)
        };
        let name = match self.name_here(target, found) {
            Ok(name) => name,
            Err(said) => {
                self.fails(&said);
                return Ok(true);
            }
        };
        if matches!(reference, Reference::Jump(_))
            && source.is_none()
            && let Some(line) = self.own_jump_line(window, &name)?
        {
            self.return_to_origin(ctx, origin)?;
            self.vim.borrow_mut().goto(line);
            return Ok(true);
        }
        if matches!(reference, Reference::Link(_)) && name.starts_with('#') {
            self.vim.borrow_mut().goto(&name);
            return Ok(true);
        }
        let resolved = self.document_target(ctx, source, &name, strict)?;
        if let Some((rd, locator)) = resolved {
            self.open_reference(ctx, rd, locator, origin)?;
            return Ok(true);
        }
        if !strict && self.leave_reference(ctx, origin, crate::NONE)? {
            self.edited(ctx, &name, false)?;
        }
        if !strict {
            return Ok(true);
        }
        if matches!(reference, Reference::Plain(_))
            && !target.contains(['/', '.', ':', '~', '#'])
        {
            return Ok(false);
        }
        self.missing_file(target);
        Ok(true)
    }

    fn own_jump_line<'a>(
        &self,
        window: Rd,
        name: &'a str,
    ) -> Result<Option<&'a str>, Error> {
        let stays = self.stays.borrow();
        let origin = stays.get(&window).ok_or(Error::Gone)?;
        let line = match name.rsplit_once(':') {
            Some((path, line))
                if Some(path.trim_start_matches('/'))
                    == origin.name.as_deref() =>
            {
                line
            }
            Some(_) => return Ok(None),
            None => name,
        };
        Ok(line.parse::<usize>().is_ok().then_some(line))
    }

    fn open_reference(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        locator: &str,
        origin: Option<Rd>,
    ) -> Result<(), Error> {
        let Some(slug) = locator.strip_prefix('#') else {
            return self.visit_location(ctx, rd, locator, origin);
        };
        let Some(line) = self.find_heading(ctx, rd, slug)? else {
            self.fails(&format!("Heading not found: {locator}"));
            return Ok(());
        };
        self.visit_location(ctx, rd, &line.to_string(), origin)
    }

    fn visit_location(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        locator: &str,
        origin: Option<Rd>,
    ) -> Result<(), Error> {
        if origin.is_some()
            && self.serves_directories()
            && crate::buffer_list::lists(ctx, rd)?
        {
            return self.opening(ctx, rd, false, locator);
        }
        if self.leave_reference(ctx, origin, rd)? {
            self.opening(ctx, rd, false, locator)?;
        }
        Ok(())
    }

    fn leave_reference(
        &self,
        ctx: &dyn Calls,
        origin: Option<Rd>,
        rd: Rd,
    ) -> Result<bool, Error> {
        let Some(origin) = origin else { return Ok(true) };
        let stay =
            self.stays.borrow().get(&origin).cloned().ok_or(Error::Gone)?;
        let file = rd == crate::NONE || !crate::buffer_list::lists(ctx, rd)?;
        if self.vim.borrow().window_source(origin)? != Some(rd)
            && !self.can_leave_for(ctx, &stay, file, "", false)?
        {
            return Ok(false);
        }
        self.close_output(ctx)?;
        Ok(true)
    }

    /// `gd` looks beside the file first and `gF` where the editor stands
    /// first, each in the other's place after that.
    fn document_target<'a>(
        &self,
        ctx: &dyn Calls,
        source: Option<Rd>,
        name: &'a str,
        file_first: bool,
    ) -> Result<Option<(Rd, &'a str)>, Error> {
        let here = || self.typed_target(ctx, name);
        let parent = source
            .filter(|_| !name.starts_with('/'))
            .map(|rd| ops::parent(ctx, rd))
            .transpose()?
            .filter(|&parent| Some(parent) != self.cwd.get());
        let from = |path| {
            let dir = parent.ok_or(Error::Gone)?;
            climb::climbed(ctx, dir, path, climb::parent)
        };
        let beside = || reference::find(name, |path| present(ctx, from(path)));
        let first = if file_first { beside() } else { here() }?;
        if first.is_some() {
            return Ok(first);
        }
        if file_first { here() } else { beside() }
    }

    /// The name `typed` has on this host, from the root if it was from the
    /// home directory. The host in front goes unless something is `found` by
    /// the name with it.
    ///
    /// # Errors
    /// What to say if that is another host.
    fn name_here(
        &self,
        typed: &str,
        found: impl FnOnce(&str) -> bool,
    ) -> Result<String, String> {
        let hosted = reference::hosted(typed).filter(|_| !found(typed));
        let own = self.host_name.borrow();
        let own = own.as_deref().unwrap_or_default();
        let name = match hosted {
            Some((host, path)) if !host.eq_ignore_ascii_case(own) => {
                return Err(format!("\"{path}\" is on the host {host}"));
            }
            Some((_, path)) => path,
            None => typed,
        };
        let home = self.home_directory.borrow();
        Ok(path::expand_home(name, home.as_deref()).into())
    }

    /// [`Self::name_here`] of a name typed on the `:` line.
    pub(super) fn typed_here(
        &self,
        ctx: &dyn Calls,
        typed: &str,
    ) -> Option<String> {
        let found = |name: &str| self.typed_target(ctx, name) != Ok(None);
        self.name_here(typed, found).inspect_err(|said| self.fails(said)).ok()
    }

    /// The same for the name of a file to write, which can be a new one.
    pub(super) fn written_here(
        &self,
        ctx: &dyn Calls,
        typed: &str,
    ) -> Option<String> {
        crate::saves::file_name(typed)
            .and_then(|name| {
                self.name_here(&name, |name| self.at(ctx, name).is_some())
                    .map_err(|said| format!("{said}. A file here: ./{typed}"))
            })
            .inspect_err(|said| self.fails(said))
            .ok()
    }

    /// What a typed reference names from where the editor stands.
    pub(super) fn typed_target<'a>(
        &self,
        ctx: &dyn Calls,
        name: &'a str,
    ) -> Result<Option<(Rd, &'a str)>, Error> {
        let home = self.home_directory.borrow();
        reference::find(name, |path| {
            let path = path::expand_home(path, home.as_deref());
            present(ctx, self.from(ctx, &path))
        })
    }

    fn missing_file(&self, name: &str) {
        self.fails(&format!("E447: Can't find file \"{name}\" in path"));
    }

    fn return_to_origin(
        &self,
        ctx: &dyn Calls,
        origin: Option<Rd>,
    ) -> Result<(), Error> {
        origin.map_or(Ok(()), |_| self.close_output(ctx))
    }

    fn find_heading(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        slug: &str,
    ) -> Result<Option<usize>, Error> {
        let vim = self.vim.borrow();
        if vim.source() == Some(source) {
            return Ok(heading_line(vim.text(), slug));
        }
        drop(vim);
        let draft = self.listed(ctx)?.into_iter().find(|d| d.source == source);
        let rd = draft.map_or(source, |d| d.draft);
        let bytes = ops::bytes(ctx, rd)?;
        Ok(heading_line(&String::from_utf8_lossy(&bytes), slug))
    }

    pub(super) fn jump_output(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let window =
            self.active_output()?.map_or(self.stay()?.window, |(rd, _)| rd);
        let (at, places) = self.vim.borrow().jump_listing(window)?;
        let drafts = self.listed(ctx)?;
        let stays = self.stays.borrow();
        let current = stays.get(&window).ok_or(Error::Gone)?;
        let mut out = String::new();
        for (i, (pos, source)) in places.into_iter().enumerate() {
            let name =
                self.where_source(ctx, false, source, current.name.as_deref())?;
            let rd = jump_draft(&drafts, source, current.draft);
            let row = self.jump_line(ctx, rd, pos.line)?;
            let home = self.home_directory.borrow();
            write_jump(
                &mut out,
                at.abs_diff(i),
                name.as_deref(),
                home.as_deref(),
                pos.line + 1,
                &row,
            );
        }
        Ok(out)
    }

    fn jump_line(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        line: usize,
    ) -> Result<String, Error> {
        if let Some(row) = self.vim.borrow().draft_line(draft, line) {
            return Ok(row.into());
        }
        let mut ctx = ctx;
        let h = ctx.open(draft, reovim_kernel_interface::Rights::READ)?;
        let mut call = reovim_text_api::pages::Call(&mut ctx, h);
        let row = page_line(&mut call, line);
        ops::close(ctx, h)?;
        row
    }
}

fn page_line(
    call: &mut reovim_text_api::pages::Call<'_, &dyn Calls>,
    line: usize,
) -> Result<String, Error> {
    use reovim_text_api::pages::Page;
    let shape = call.snapshot()?;
    let row = call.read(Page {
        expected: shape.generation,
        first: line as u64,
        count: 1,
    })?;
    Ok(row.text.trim_end_matches('\n').into())
}

fn jump_draft(drafts: &[crate::Listed], source: Option<Rd>, here: Rd) -> Rd {
    source.map_or(here, |src| {
        drafts.iter().find(|d| d.source == src).map_or(src, |d| d.draft)
    })
}

fn write_jump(
    out: &mut String,
    distance: usize,
    name: Option<&str>,
    home: Option<&str>,
    line: usize,
    row: &str,
) {
    let mark = if distance == 0 { '>' } else { ' ' };
    let point = name.map_or_else(
        || line.to_string(),
        |name| reference::format(name, home, line),
    );
    let _ = writeln!(out, "{mark}{distance}\t{point}\t{row}");
}

const fn no_reference(file_key: bool) -> &'static str {
    if file_key {
        "E446: No file name under cursor"
    } else {
        "Nothing to go to"
    }
}
