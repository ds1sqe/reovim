//! File names for buffer commands before and after a first save.
use super::{
    Calls, Editor, Error, Listed, ROOT, Rd, as_given, bufferlist, cell,
    changes, draft_source, named, ops,
};
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write as _;
use reovim_client_api::one_line;

impl Editor {
    // A new file has a retained name before it has a source. Only
    // navigation by source needs to omit it.
    pub(super) fn file_drafts(
        &self,
        ctx: &dyn Calls,
        include: Option<Rd>,
    ) -> Result<Vec<(Rd, Option<Rd>)>, Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let mut drafts = Vec::new();
        for draft in ops::children(ctx, list)? {
            drafts.extend(self.file_draft(
                ctx,
                draft,
                Some(draft) == include,
            )?);
        }
        Ok(drafts)
    }

    fn file_draft(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        current: bool,
    ) -> Result<Option<(Rd, Option<Rd>)>, Error> {
        if !current && !bufferlist::listed(ctx, draft)? {
            return Ok(None);
        }
        let source = draft_source(ctx, draft)?;
        let keep =
            current || source.is_some() || self.intended(draft).is_some();
        Ok(keep.then_some((draft, source)))
    }

    /// Without their paths, which the server would have to be asked for.
    pub(super) fn listed(&self, ctx: &dyn Calls) -> Result<Vec<Listed>, Error> {
        let mut listed = Vec::new();
        let files = self.file_drafts(ctx, None)?;
        for (draft, source) in
            files.into_iter().filter_map(|(d, s)| Some((d, s?)))
        {
            listed.push(Listed { draft, source, name: named(ctx, draft)? });
        }
        Ok(listed)
    }

    pub(super) fn alternate(&self, window: Rd) -> Result<Option<Rd>, Error> {
        let alternate = self.vim.borrow().window_alternate(window)?;
        if alternate.is_none() {
            self.fails("E23: No alternate file");
        }
        Ok(alternate)
    }

    pub(super) fn by_name(&self, list: &[Listed], name: &str) -> Option<Rd> {
        let found = list.iter().find(|item| item.name == name);
        if found.is_none() {
            self.fails(&format!("E86: Buffer {name} does not exist"));
        }
        found.map(|item| item.source)
    }

    pub(super) fn abandon(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        if self.stays.borrow().values().any(|stay| stay.draft == draft) {
            return Ok(());
        }
        if self.discard_after_save(ctx, draft)? {
            return Ok(());
        }
        self.discard_modified(ctx, draft)?;
        self.retire_source(ctx, draft)
    }

    pub(super) fn intended(&self, draft: Rd) -> Option<String> {
        self.draft_names.borrow().get(&draft).filter(|n| !n.is_empty()).cloned()
    }

    pub(super) fn draft_path(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
    ) -> Result<Option<String>, Error> {
        if let Some(source) = source {
            let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
            return self.listed_path(ctx, &root, source).map(Some);
        }
        Ok(self
            .intended(draft)
            .map(|n| String::from(as_given(&self.dir.borrow(), &n))))
    }

    pub(super) fn listed_path(
        &self,
        ctx: &dyn Calls,
        root: &str,
        source: Rd,
    ) -> Result<String, Error> {
        let path = ops::where_is(ctx, source)?;
        let name = path.strip_prefix(root).and_then(|p| p.strip_prefix('/'));
        Ok(String::from(as_given(&self.dir.borrow(), name.unwrap_or(&path))))
    }

    pub(super) fn list(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut out = String::new();
        for (draft, source) in self.file_drafts(ctx, None)? {
            let line = self.buffer_line(ctx, draft, source)?;
            // A name may hold a line end, and one file has one line.
            let _ = writeln!(out, "{}", one_line(&line));
        }
        self.says(&out);
        Ok(())
    }

    /// The listed buffer `name` numbers or whose path it is.
    pub(super) fn selected<'a>(
        &self,
        ctx: &dyn Calls,
        list: &'a [Listed],
        name: &str,
    ) -> Result<Option<&'a Listed>, Error> {
        if name.is_empty() {
            return Ok(None);
        }
        let is = |item: &Listed| -> Result<bool, Error> {
            let path = || self.draft_path(ctx, item.draft, Some(item.source));
            Ok(item.name == name || path()?.as_deref() == Some(name))
        };
        let found = list.iter().find_map(|item| match is(item) {
            Ok(found) => found.then_some(Ok(item)),
            Err(error) => Some(Err(error)),
        });
        found.transpose()
    }

    fn buffer_line(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
    ) -> Result<String, Error> {
        let path = self.draft_path(ctx, draft, source)?.ok_or(Error::Gone)?;
        let vim = self.vim.borrow();
        let marker = if Some(draft) == vim.buffer() {
            '%'
        } else if source.is_some() && source == vim.alternate() {
            '#'
        } else {
            ' '
        };
        drop(vim);
        let unsaved = self.unsaved_draft(ctx, draft)?;
        let modified = if unsaved { '+' } else { ' ' };
        let name = named(ctx, draft)?;
        Ok(format!("{name} {marker}{modified} {path}"))
    }
}

/// The Plugin a switch names: this editor for a Buffer whose file is
/// a directory now, or the directory would be listed instead.
pub fn kept_plugin(
    ctx: &dyn Calls,
    item: Option<&Listed>,
    current: Option<Rd>,
) -> Result<&'static str, Error> {
    let Some(item) = item.filter(|item| Some(item.draft) != current) else {
        return Ok("");
    };
    let lists = reovim_text_api::lists(ctx, item.source)?;
    Ok(if lists { "vim" } else { "" })
}

/// Whether `rd` is shown as a listing in this Client. Its own unsaved text
/// goes before the directory too: the Server may hold that Buffer saved.
pub fn lists(ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
    Ok(reovim_text_api::lists(ctx, rd)? && !own_unsaved(ctx, rd)?)
}

/// Whether a draft of this Client over `source` holds unsaved text.
pub fn own_unsaved(ctx: &dyn Calls, source: Rd) -> Result<bool, Error> {
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    for draft in ops::children(ctx, list)? {
        if draft_source(ctx, draft)? != Some(source) {
            continue;
        }
        let now = changes(ctx, draft)?;
        if now.head != now.published {
            return Ok(true);
        }
    }
    Ok(false)
}
