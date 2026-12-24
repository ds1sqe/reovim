//! File names for buffer commands before and after a first save.
use super::{
    Calls, Editor, Error, Listed, ROOT, Rd, as_given, bufferlist, cell,
    draft_source, named, ops,
};
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write as _;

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

    pub(super) fn listed(&self, ctx: &dyn Calls) -> Result<Vec<Listed>, Error> {
        let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
        let mut listed = Vec::new();
        let files = self.file_drafts(ctx, None)?;
        for (draft, source) in
            files.into_iter().filter_map(|(d, s)| Some((d, s?)))
        {
            listed.push(Listed {
                draft,
                source,
                name: named(ctx, draft)?,
                path: self.listed_path(ctx, &root, source)?,
            });
        }
        Ok(listed)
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
            let _ = writeln!(out, "{line}");
        }
        self.says(&out);
        Ok(())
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
