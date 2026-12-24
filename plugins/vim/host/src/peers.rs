//! Text the file on disk has not, and who else holds it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::{draft, one_line};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::{history, open};

use super::{
    Calls, Editor, Error, Handle, NONE, Quit, Rd, Rights, as_given,
    draft_source, saves,
};

/// Whether this Client made edits the source of `draft` has not.
pub fn own_edits(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    Ok(whose(ctx, draft)?.is_some_and(|whose| whose.mine))
}

/// Whether text of another Client is in `draft` and not in its source.
pub fn theirs(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    Ok(whose(ctx, draft)?.is_some_and(|whose| whose.theirs))
}

/// Whether the draft behind `h` has edits this Client made.
pub fn mine(mut ctx: &dyn Calls, h: Handle) -> Result<bool, Error> {
    Ok(draft::Call(&mut ctx, h).whose()?.mine)
}

fn whose(mut ctx: &dyn Calls, rd: Rd) -> Result<Option<draft::Whose>, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&history::hash()) {
        return Ok(None);
    }
    let h = ctx.open(rd, Rights::READ)?;
    let whose = draft::Call(&mut ctx, h).whose();
    ops::close(ctx, h)?;
    whose.map(Some)
}

/// The newest change of `draft`, and the newest one in its file.
pub fn changes(
    mut ctx: &dyn Calls,
    draft: Rd,
) -> Result<history::Current, Error> {
    if !ops::info(ctx, draft)?.apis.contains(&history::hash()) {
        return Ok(history::Current { head: 0, published: 0 });
    }
    let h = ctx.open(draft, Rights::READ)?;
    let result = history::Call(&mut ctx, h).current();
    let closed = ops::close(ctx, h);
    let now = result?;
    closed.map(|()| now)
}

/// Tell the Server which new file the Buffer of `draft` is for.
pub fn intend(mut ctx: &dyn Calls, draft: Rd, name: &str) -> Result<(), Error> {
    let intent = open::Intent { buffer: over(ctx, draft)?, path: name.into() };
    let h = texts(ctx, Rights::WRITE)?;
    let told = open::Call(&mut ctx, h).intend(intent);
    ops::close(ctx, h)?;
    told
}

/// The Buffer a draft is over.
pub fn over(ctx: &dyn Calls, draft: Rd) -> Result<Rd, Error> {
    decode(&ops::bytes(ctx, ops::lookup(ctx, draft, "over")?)?)
}

fn draft_over(ctx: &dyn Calls, buffer: Rd) -> Result<Option<Rd>, Error> {
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    let drafts = ops::children(ctx, list)?;
    Ok(drafts.into_iter().find(|draft| over(ctx, *draft) == Ok(buffer)))
}

fn texts(ctx: &dyn Calls, rights: Rights) -> Result<Handle, Error> {
    ctx.open(cell::resolve(ctx, ROOT, "/module/text/open")?, rights)
}

/// Every text of the Server that is not saved. A Server that is gone
/// has none left to save.
fn unsaved(mut ctx: &dyn Calls) -> Result<Vec<open::Unsaved>, Error> {
    let found = texts(ctx, Rights::READ).and_then(|h| {
        let found = open::Call(&mut ctx, h).unsaved();
        ops::close(ctx, h)?;
        found
    });
    match found {
        Err(Error::Busy) => Err(Error::Busy),
        found => Ok(found.unwrap_or_default()),
    }
}

/// Where the Buffer of `draft` stands on the Server.
pub fn shared(ctx: &dyn Calls, draft: Rd) -> Result<history::Current, Error> {
    changes(ctx, over(ctx, draft)?)
}

/// Whether `draft`, with `[+]`, still shows text of another Client that
/// the Server has dropped, or has saved with later changes. The Server
/// lists no unsaved text for the file then.
fn stray(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    if !theirs(ctx, draft)? {
        return Ok(false);
    }
    let shown = changes(ctx, draft)?;
    Ok(shown.head != shared(ctx, draft)?.published)
}

/// What the Server lists for the file of `draft`.
fn unsaved_in<'a>(
    ctx: &dyn Calls,
    texts: &'a [open::Unsaved],
    draft: Rd,
) -> Result<Option<&'a open::Unsaved>, Error> {
    let buffer = over(ctx, draft)?;
    Ok(texts.iter().find(|text| text.buffer == buffer))
}

/// Whether this Client may go from the text of `draft` with its `own`
/// handles. 0 tells that it stays.
fn leave(mut ctx: &dyn Calls, draft: Rd, own: usize) -> Result<bool, Error> {
    let own = u32::try_from(own).map_err(|_| Error::Invalid)?;
    let h = ctx.open(draft, Rights::WRITE)?;
    let may = draft::Call(&mut ctx, h).leave(own);
    ops::close(ctx, h)?;
    // An older Server only counts who holds a text.
    if may == Err(Error::Unsupported) { Ok(true) } else { may }
}

/// The Server counts this Client again among those who hold `draft`.
pub fn stays(ctx: &dyn Calls, draft: Rd) {
    // One that is told nothing asks the others too often, no more.
    let _ = leave(ctx, draft, 0);
}

impl Editor {
    /// This editor runs the Server, which ends with it. A quit then
    /// asks about the unsaved text of every Client.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.runs_server(true);
    /// ```
    pub fn runs_server(&self, on: bool) {
        self.runs_server.set(on);
    }

    /// E37 for text that goes with this editor though it made none of
    /// it: nobody else holds it, or it is on the Server that ends here.
    /// The Server's editor waits for text that is just being saved, and
    /// `how` is asked again when that ends.
    pub(super) fn guard_peers(
        &self,
        ctx: &dyn Calls,
        how: Quit,
    ) -> Result<bool, Error> {
        let texts = unsaved(ctx)?;
        let waits = saves::runs_after_save(how);
        let names = texts.iter().map(|text| self.lost_name(ctx, text, waits));
        let names = names.filter_map(Result::transpose);
        let mut names = names.collect::<Result<Vec<_>, _>>()?;
        names.extend(self.stray_names(ctx, &texts)?);
        if names.is_empty() {
            // An own save that runs is waited for first.
            let waits = self.runs_server.get()
                && self.installing().is_none()
                && texts.iter().any(|text| text.saving);
            self.leaving.set(waits.then_some(how));
            return Ok(waits);
        }
        self.refuse_quit(&names);
        Ok(true)
    }

    /// The Server's word on a quit that nothing else holds up: it counts
    /// this Client as gone from each unsaved text, or tells that nobody
    /// who stays holds one. Another Client may be leaving just now.
    pub(super) fn last_to_leave(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        // Its Server ends with it, whoever stays.
        if self.runs_server.get() {
            return Ok(false);
        }
        let (texts, mut gone) = (unsaved(ctx)?, Vec::new());
        let mut kept = texts.iter().map(|text| self.goes(ctx, text, &mut gone));
        let Some(kept) = kept.find_map(Result::transpose) else {
            return Ok(false);
        };
        for draft in gone {
            stays(ctx, draft);
        }
        self.refuse_quit(&[kept?]);
        Ok(true)
    }

    /// Whether this Client may go from `text`: into `gone` then, or else
    /// the name of the file.
    fn goes(
        &self,
        ctx: &dyn Calls,
        text: &open::Unsaved,
        gone: &mut Vec<Rd>,
    ) -> Result<Option<String>, Error> {
        let Some(draft) = draft_over(ctx, text.buffer)? else {
            return Ok(None);
        };
        if leave(ctx, draft, 1 + self.mounted_views(text.buffer))? {
            gone.push(draft);
            return Ok(None);
        }
        self.text_name(ctx, text).map(Some)
    }

    fn refuse_quit(&self, names: &[String]) {
        self.fails(&format!(
            "E37: No write since last change by another Client: \"{}\" \
             (add ! to override)",
            names.join("\", \"")
        ));
    }

    /// Take up a quit that waits for the saves of other Clients.
    pub(super) fn leave_later(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(how) = self.leaving.take() else { return Ok(()) };
        self.finish_quit(ctx, how)?;
        if self.leaving.get().is_none() && !self.stay()?.asked.get() {
            // As after a failed save: the keys behind the quit counted on it.
            self.drop_typed(ctx)?;
        }
        Ok(())
    }

    /// Give up a quit that waits for the saves of other Clients, with the
    /// keys before `cut`, and name the files they save.
    pub(super) fn stop_leaving(
        &self,
        ctx: &dyn Calls,
        cut: usize,
    ) -> Result<(), Error> {
        self.vim.borrow_mut().unpicked();
        self.vim.borrow_mut().unheld();
        let dropped = self.drop_wait(ctx, cut);
        let texts = unsaved(ctx).unwrap_or_default();
        let names = texts.iter().filter(|text| text.saving);
        let names = names.map(|text| self.text_name(ctx, text));
        let names = names.collect::<Result<Vec<_>, _>>()?;
        self.says(&if names.is_empty() {
            String::from("Stopped waiting")
        } else {
            format!(
                "Stopped waiting, still saving \"{}\"",
                one_line(&names.join("\", \""))
            )
        });
        self.publish_message(ctx).and(dropped)
    }

    /// Whether this Client made edits that `draft` holds unsaved.
    pub(super) fn unsaved_here(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        if !self.unsaved_draft(ctx, draft)? {
            return Ok(false);
        }
        let whose = whose(ctx, draft)?;
        Ok(whose.is_none_or(|whose| whose.mine || !whose.theirs))
    }

    /// Text only this editor still shows, by the name of its file.
    fn stray_names(
        &self,
        ctx: &dyn Calls,
        texts: &[open::Unsaved],
    ) -> Result<Vec<String>, Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let mut names = Vec::new();
        for draft in ops::children(ctx, list)? {
            names.extend(self.stray_name(ctx, texts, draft)?);
        }
        Ok(names)
    }

    fn stray_name(
        &self,
        ctx: &dyn Calls,
        texts: &[open::Unsaved],
        draft: Rd,
    ) -> Result<Option<String>, Error> {
        if self.mounted_file(draft).is_some()
            || unsaved_in(ctx, texts, draft)?.is_some()
            || !stray(ctx, draft)?
        {
            return Ok(None);
        }
        let source = draft_source(ctx, draft)?;
        let path = self.draft_path(ctx, draft, source)?;
        Ok(Some(path.unwrap_or_default()))
    }

    /// The name of `text` where it is lost with this editor.
    fn lost_name(
        &self,
        ctx: &dyn Calls,
        text: &open::Unsaved,
        waits: bool,
    ) -> Result<Option<String>, Error> {
        let lost = self.goes_along(ctx, text, waits)?;
        lost.then(|| self.text_name(ctx, text)).transpose()
    }

    /// Whether `text` is lost with this editor. A quit that `waits` for
    /// the save of this editor loses nothing that save writes.
    fn goes_along(
        &self,
        ctx: &dyn Calls,
        text: &open::Unsaved,
        waits: bool,
    ) -> Result<bool, Error> {
        if self.runs_server.get() {
            return Ok(!text.saving);
        }
        let Some(draft) = draft_over(ctx, text.buffer)? else {
            return Ok(false);
        };
        Ok(self.only_here(text)
            && !(waits && self.text_state(ctx, draft)? == saves::Text::Saving))
    }

    /// E89 for a draft whose text would go with it.
    pub(super) fn close_refused(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        let whose = if self.unsaved_here(ctx, draft)? {
            ""
        } else if self.last_holder(ctx, draft)?
            || self.last_to_close(ctx, draft)?
        {
            " by another Client"
        } else {
            return Ok(false);
        };
        self.fails(&format!(
            "E89: No write since last change{whose} for buffer {} \
             (add ! to override)",
            self.short_name(ctx, draft)
        ));
        Ok(true)
    }

    fn last_holder(&self, ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
        let file = self.mounted_file(draft).map_or(draft, |(file, _)| file);
        let texts = unsaved(ctx)?;
        unsaved_in(ctx, &texts, file)?
            .map_or_else(|| stray(ctx, file), |text| Ok(self.only_here(text)))
    }

    /// The Server's word on it, as for a quit.
    fn last_to_close(&self, ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
        let file = self.mounted_file(draft).map_or(draft, |(file, _)| file);
        let texts = unsaved(ctx)?;
        let Some(text) = unsaved_in(ctx, &texts, file)? else {
            return Ok(false);
        };
        let own = 1 + self.mounted_views(text.buffer);
        leave(ctx, file, own).map(|may| !may)
    }

    /// Whether no link but this one holds `text`: a view of it holds it
    /// once more than its draft does.
    fn only_here(&self, text: &open::Unsaved) -> bool {
        let views = self.mounted_views(text.buffer);
        usize::try_from(text.holders).is_ok_and(|links| links <= 1 + views)
    }

    fn text_name(
        &self,
        ctx: &dyn Calls,
        text: &open::Unsaved,
    ) -> Result<String, Error> {
        if text.source == NONE {
            return Ok(as_given(&self.dir.borrow(), &text.path).into());
        }
        let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
        self.listed_path(ctx, &root, text.source)
    }
}
