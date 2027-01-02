//! Resolve a named write against the entry that exists at admission.
use super::{
    Calls, E13, E212, Editor, Error, Flags, Rd, Rights, as_given, ops,
};
use crate::climbing::refusal;
use crate::saves::repeatable;
use alloc::{format, string::String, vec::Vec};
use reovim_fs_api::entry;
use reovim_sdk::{cell, decode, encode, walk::ROOT};
use reovim_text_api::{file, open, special};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Existing(Rd),
    Missing(bool),
}

struct Target {
    rd: Rd,
    directory: bool,
    identity: Option<entry::Identity>,
}

impl Target {
    fn read(mut ctx: &dyn Calls, rd: Rd) -> Result<Option<Self>, Error> {
        let info = ops::info(ctx, rd)?;
        if !info.apis.contains(&entry::hash()) {
            let directory = info.flags.contains(Flags::CONTAINER);
            return Ok(Some(Self { rd, directory, identity: None }));
        }
        let h = ctx.open(rd, Rights::READ)?;
        let result = entry::Call(&mut ctx, h).inspect();
        let _ = ops::close(ctx, h);
        let (directory, id) = match result {
            Ok(entry::Entry::File(id)) => (false, id),
            Ok(entry::Entry::Directory(id)) => (true, id),
            Ok(entry::Entry::Special) => return Err(Error::Unsupported),
            Err(Error::Gone) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some(Self { rd, directory, identity: Some(id) }))
    }

    fn matches(
        &self,
        mut ctx: &dyn Calls,
        draft: Rd,
        source: Rd,
    ) -> Result<bool, Error> {
        if source == self.rd {
            return Ok(true);
        }
        let Some(id) = &self.identity else { return Ok(false) };
        if self.directory {
            return Ok(false);
        }
        let over = ops::lookup(ctx, draft, "over")?;
        let buffer = reovim_sdk::decode(&ops::bytes(ctx, over)?)?;
        if !ops::info(ctx, buffer)?.apis.contains(&file::hash()) {
            return Ok(false);
        }
        let h = ctx.open(buffer, Rights::READ)?;
        let result = file::Call(&mut ctx, h).holds(id.clone());
        ops::close(ctx, h)?;
        result
    }
}

pub fn no_file(name: &str) -> String {
    format!("E503: \"{name}\" is not a file or writable device")
}

impl Editor {
    /// Whether `target` has no text to open, as it is no file. The text of
    /// the file that was there opens as long as somebody holds it.
    pub(super) fn no_text(
        &self,
        mut ctx: &dyn Calls,
        target: Rd,
    ) -> Result<bool, Error> {
        if !special(ctx, target) {
            return Ok(false);
        }
        let factory = cell::resolve(ctx, ROOT, "/module/text/open")?;
        let h = ctx.open(factory, Rights::WRITE)?;
        let held = open::Call(&mut ctx, h).open(target);
        ops::close(ctx, h)?;
        if held.is_err() {
            self.fails(&no_file(&self.path_name(ctx, target)));
        }
        Ok(held.is_err())
    }

    pub(super) fn is_there(&self, ctx: &dyn Calls, path: &str) -> bool {
        self.at(ctx, path)
            .is_some_and(|rd| matches!(Target::read(ctx, rd), Ok(Some(_))))
    }

    pub(super) fn path_name(&self, ctx: &dyn Calls, rd: Rd) -> String {
        let name = self.where_source(ctx, true, Some(rd), None);
        name.ok().flatten().unwrap_or_default()
    }

    pub(super) fn resolve_target(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
        dest: Destination,
    ) -> Option<(Rd, Option<String>)> {
        if let Destination::Existing(rd) = dest {
            return Some((rd, None));
        }
        let (parent, name) = self
            .write_parent(ctx, path)
            .inspect_err(|line| self.fails(line))
            .ok()?;
        let mut result = made(ctx, parent.dir, "create", name);
        if result == Err(Error::Cancelled) {
            let made = Some((parent.dir, String::from(name)));
            self.unwritten.borrow_mut().made = made;
            // The text was not sent, so it is not written.
            result = Err(Error::Busy);
        }
        if result == Err(Error::Stale)
            && let Ok(rd) = ops::lookup(ctx, parent.dir, name)
            && (bang || self.made_empty(ctx, rd))
        {
            result = Ok(rd);
        }
        match result {
            Ok(rd) => return Some((rd, parent.first)),
            Err(Error::Stale) => self.fails(E13),
            Err(error) => self.fails(&format!("{E212}: {error:?}")),
        }
        None
    }

    /// Whether `:update` writes: the draft is changed, or its file is
    /// not there. `Busy` where a silent server leaves that open.
    pub(super) fn outdated(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let stay = self.stay()?;
        if self.unsaved_draft(ctx, stay.draft)? {
            return Ok(true);
        }
        let source = self.vim.borrow().source();
        let Some(source) = source else { return Ok(stay.name.is_some()) };
        match Target::read(ctx, source) {
            Err(Error::Busy) if self.commanded.attached() => Err(Error::Busy),
            read => Ok(matches!(read, Ok(None))),
        }
    }

    pub(super) fn admitted(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        path: &str,
        bang: bool,
    ) -> Option<Destination> {
        match self.destination(ctx, draft, path, bang) {
            Ok(target) => target,
            Err(Error::Unsupported) => {
                self.fails(&no_file(path));
                None
            }
            Err(error) => {
                self.fails(&format!("{E212}: {error:?}"));
                None
            }
        }
    }

    /// Whether `rd` is the empty file that an earlier `:w` of this editor
    /// made without an answer. One that has text is another one's by now.
    fn made_empty(&self, ctx: &dyn Calls, rd: Rd) -> bool {
        let Some(made) = self.unwritten.borrow().made.clone() else {
            return false;
        };
        let name = ops::info(ctx, rd).ok().and_then(|info| info.name);
        let at = ops::parent(ctx, rd).ok().zip(name);
        at == Some(made) && ops::bytes(ctx, rd).is_ok_and(|b| b.is_empty())
    }

    fn destination(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        path: &str,
        bang: bool,
    ) -> Result<Option<Destination>, Error> {
        if self.start(ctx, path, E212).is_none() {
            return Ok(None);
        }
        let rd = self.at(ctx, path);
        let target = rd.map(|rd| Target::read(ctx, rd)).transpose()?.flatten();
        let source = super::draft_source(ctx, draft)?;
        let own = match (&target, source) {
            (Some(target), Some(rd)) => target.matches(ctx, draft, rd)?,
            _ => false,
        };
        let code = if bang || own { "E502" } else { "E17" };
        if target.as_ref().is_some_and(|entry| entry.directory) {
            self.fails(&format!("{code}: \"{path}\" is a directory"));
            return Ok(None);
        }
        if own {
            return Ok(source.map(Destination::Existing));
        }
        if loaded_write_target(self, ctx, draft, path, rd, target.as_ref())? {
            self.fails("E139: File is loaded in another buffer");
            return Ok(None);
        }
        let dest = match target {
            Some(Target { rd, .. }) => (bang || self.made_empty(ctx, rd))
                .then_some(Destination::Existing(rd)),
            None => Some(Destination::Missing(bang)),
        };
        if dest.is_none() {
            self.fails(E13);
        }
        Ok(dest)
    }
}

fn loaded_write_target(
    editor: &Editor,
    ctx: &dyn Calls,
    current: Rd,
    path: &str,
    rd: Option<Rd>,
    target: Option<&Target>,
) -> Result<bool, Error> {
    let anchored = editor.new_name(ctx, path)?;
    let dir = editor.dir.borrow();
    let path = anchored.as_deref().map(|name| as_given(&dir, name));
    for item in editor.listed(ctx)?.iter().filter(|i| i.draft != current) {
        let own = editor.draft_path(ctx, item.draft, Some(item.source))?;
        if Some(item.source) == rd || own.as_deref() == path {
            return Ok(true);
        }
        if let Some(target) = target
            && target.matches(ctx, item.draft, item.source)?
        {
            return Ok(true);
        }
    }
    Ok(editor.draft_names.borrow().iter().any(|(draft, name)| {
        *draft != current && anchored.as_ref() == Some(name)
    }))
}

/// The directory reached so far and the first successful mkdir on this walk.
pub struct Parent {
    pub dir: Rd,
    pub first: Option<String>,
}

impl Editor {
    pub(super) fn write_parent<'a>(
        &self,
        ctx: &dyn Calls,
        path: &'a str,
    ) -> Result<(Parent, &'a str), String> {
        let (from, rest) =
            self.from(ctx, path).map_err(|error| refusal(E212, path, error))?;
        let mut steps = rest.split('/').filter(|n| !n.is_empty() && *n != ".");
        let name =
            steps.next_back().ok_or_else(|| write_error(Error::Invalid))?;
        let mut parent = Parent { dir: from, first: None };
        parent.restore(self, ctx)?;
        for step in steps {
            parent.step(self, ctx, step)?;
        }
        Ok((parent, name))
    }

    pub(super) fn directory_failure(
        &self,
        directory: &str,
        cause: &str,
    ) -> String {
        let path = self.directory_name(directory);
        let reason = match cause {
            reovim_fs_api::MKDIR_DENIED => ": permission denied",
            reovim_fs_api::MKDIR_TAKEN => ": name already taken",
            _ => "",
        };
        format!("{E212}: Cannot make directory {path}/{reason}")
    }

    pub(super) fn directory_name<'a>(&self, path: &'a str) -> &'a str {
        let shell = self.shell.borrow();
        let dir = self.dir.borrow();
        let cwd = shell.path().strip_prefix("/module/fs/root");
        let cwd = cwd.map_or(dir.as_str(), |p| p.trim_start_matches('/'));
        let name = path.trim_start_matches('/');
        if cwd.is_empty() {
            return name;
        }
        name.strip_prefix(cwd)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
    }

    fn mirror_path(
        &self,
        ctx: &dyn Calls,
        mut dir: Rd,
    ) -> Result<String, String> {
        let mut parts = Vec::new();
        while Some(dir) != self.root.get() {
            let info = ops::info(ctx, dir).map_err(write_error)?;
            parts.push(info.name.ok_or_else(|| write_error(Error::Invalid))?);
            dir = ops::parent(ctx, dir).map_err(write_error)?;
        }
        parts.reverse();
        Ok(parts.join("/"))
    }
}

/// `create` or `mkdir` of the fs api on the directory `dir`: the rd
/// it made.
fn made(
    ctx: &dyn Calls,
    dir: Rd,
    method: &str,
    name: &str,
) -> Result<Rd, Error> {
    let input = encode(&String::from(name));
    let out = ops::call_by_name(ctx, dir, method, input)?;
    decode(&out)
}

fn write_error(error: Error) -> String {
    format!("{E212}: {error:?}")
}

impl Parent {
    fn step(
        &mut self,
        editor: &Editor,
        ctx: &dyn Calls,
        step: &str,
    ) -> Result<(), String> {
        self.dir = match ops::lookup(ctx, self.dir, step) {
            Ok(rd) => rd,
            Err(Error::Gone) => return self.mkdir(editor, ctx, step),
            Err(error) => return Err(write_error(error)),
        };
        self.restore(editor, ctx)
    }

    fn present(
        &self,
        editor: &Editor,
        ctx: &dyn Calls,
    ) -> Result<bool, String> {
        if Some(self.dir) == editor.root.get() {
            return Ok(true);
        }
        match Target::read(ctx, self.dir) {
            Ok(None) => return Ok(false),
            Ok(Some(target)) if target.directory => return Ok(true),
            Ok(_) | Err(Error::Unsupported) => {}
            Err(error) => return Err(write_error(error)),
        }
        let path = format!("/{}", editor.mirror_path(ctx, self.dir)?);
        let name = editor.directory_name(&path);
        Err(format!(
            "{E212}: Cannot make directory {name}/: a file is in its place"
        ))
    }

    // Lookup can return a registered directory long after it disappeared
    // on disk. Inspect back to the first live ancestor before rebuilding.
    fn restore(
        &mut self,
        editor: &Editor,
        ctx: &dyn Calls,
    ) -> Result<(), String> {
        let mut missing = Vec::new();
        while !self.present(editor, ctx)? {
            let info = ops::info(ctx, self.dir).map_err(write_error)?;
            missing.push(info.name.ok_or_else(|| write_error(Error::Invalid))?);
            self.dir = ops::parent(ctx, self.dir).map_err(write_error)?;
        }
        for name in missing.iter().rev() {
            self.mkdir(editor, ctx, name)?;
        }
        Ok(())
    }

    fn mkdir(
        &mut self,
        editor: &Editor,
        ctx: &dyn Calls,
        name: &str,
    ) -> Result<(), String> {
        let parent = editor.mirror_path(ctx, self.dir)?;
        let path = format!("/{name}");
        let path =
            if parent.is_empty() { path } else { format!("/{parent}{path}") };
        self.dir = made(ctx, self.dir, "mkdir", name).map_err(|error| {
            let cause = match repeatable(error) {
                Error::Busy => return write_error(Error::Busy),
                Error::Denied => reovim_fs_api::MKDIR_DENIED,
                Error::Stale => reovim_fs_api::MKDIR_TAKEN,
                _ => reovim_fs_api::MKDIR_FAILED,
            };
            editor.directory_failure(&path, cause)
        })?;
        self.first.get_or_insert(path);
        Ok(())
    }
}
