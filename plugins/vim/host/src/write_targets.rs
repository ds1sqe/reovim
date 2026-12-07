//! Resolve a named write against the entry that exists at admission.
use super::{
    Calls, E13, E212, Editor, Error, Flags, Rd, Rights, as_given, ops,
};
use alloc::format;
use reovim_fs_api::entry;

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
            Ok(entry::Entry::Special) => return Err(Error::Busy),
            Err(Error::Gone) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some(Self { rd, directory, identity: Some(id) }))
    }

    fn matches(&self, ctx: &dyn Calls, source: Rd) -> Result<bool, Error> {
        if source == self.rd {
            return Ok(true);
        }
        let Some(id) = &self.identity else { return Ok(false) };
        let other = Self::read(ctx, source)?;
        Ok(other.and_then(|entry| entry.identity).as_ref() == Some(id))
    }
}

impl Editor {
    pub(super) fn write_target(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
    ) -> Option<Rd> {
        match self.destination(ctx, path, bang) {
            Ok(target) => target,
            Err(error) => {
                self.fails(&format!("{E212}: {error:?}"));
                None
            }
        }
    }

    fn destination(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
    ) -> Result<Option<Rd>, Error> {
        let rd = self.at(ctx, path)?;
        let target = rd.map(|rd| Target::read(ctx, rd)).transpose()?.flatten();
        let source = self.vim.borrow().source();
        let own = match (&target, source) {
            (Some(target), Some(rd)) => target.matches(ctx, rd)?,
            _ => false,
        };
        let code = if bang || own { "E502" } else { "E17" };
        if target.as_ref().is_some_and(|entry| entry.directory) {
            self.fails(&format!("{code}: \"{path}\" is a directory"));
            return Ok(None);
        }
        if own {
            return Ok(source);
        }
        if loaded_write_target(self, ctx, path, rd, target.as_ref())? {
            self.fails("E139: File is loaded in another buffer");
            return Ok(None);
        }
        let dest = match target {
            Some(target) => bang.then_some(target.rd),
            None => self.making(ctx, path, bang)?,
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
    path: &str,
    rd: Option<Rd>,
    target: Option<&Target>,
) -> Result<bool, Error> {
    let current = editor.stay()?.draft;
    let anchored = editor.new_name(ctx, path)?;
    let dir = editor.dir.borrow();
    let path = anchored.as_deref().map(|name| as_given(&dir, name));
    for item in editor.listed(ctx)?.iter().filter(|i| i.draft != current) {
        if Some(item.source) == rd || Some(item.path.as_str()) == path {
            return Ok(true);
        }
        if let Some(target) = target
            && target.matches(ctx, item.source)?
        {
            return Ok(true);
        }
    }
    Ok(editor.draft_names.borrow().iter().any(|(draft, name)| {
        *draft != current && anchored.as_ref() == Some(name)
    }))
}
