//! Read-only command output in ordinary Vim windows.

use alloc::format;
use alloc::string::String;
use reovim_client_api::windows::windows;
use reovim_kernel_interface::{Calls, Error, Flags, Rd};

use crate::{
    DRIVER, Editor, Input, Key, Mode, NONE, drafted, encode, open, ops,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListingKind {
    Text,
    Jumps,
    Options,
}

pub enum OutputKey {
    Close,
    TakeJump,
    EditOption(Rd),
    KeepOptions,
    RestoreOptions,
}

impl OutputKey {
    pub(super) fn apply(
        self,
        editor: &Editor,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        match self {
            Self::Close => editor.close_output(ctx),
            Self::EditOption(origin) => editor.edit_option(ctx, origin),
            Self::KeepOptions => editor.keep_options(ctx),
            Self::RestoreOptions => {
                editor.close_output(ctx)?;
                editor.says("Options restored");
                Ok(())
            }
            Self::TakeJump => {
                editor.performed(ctx, crate::Effect::GoToPosition)
            }
        }
    }
}

pub struct Listing {
    kind: ListingKind,
    origin: Rd,
    name: String,
    text: String,
    error: bool,
}

pub struct Output {
    pub(super) preview: Option<crate::options_list::Preview>,
    kind: ListingKind,
    pub(super) text: String,
    origin: Rd,
    draft: Rd,
    pane: Option<(Rd, Rd)>,
}

impl Editor {
    // Init and window changes temporarily take the opening text. Restoring
    // it for the local row must not append another notice to the stream.
    pub(super) fn restore_notice(&self, text: String, published: bool) {
        let mut vim = self.vim.borrow_mut();
        vim.say(text);
        if published {
            self.message_seq.set(vim.notice().0);
        }
    }

    pub(super) fn command_output(
        &self,
        ctx: &dyn Calls,
        line: &str,
        text: String,
        bound: bool,
        failed: bool,
    ) -> Result<(), Error> {
        let mut lines = text.lines();
        let first = lines.next().unwrap_or_default();
        let more = lines.count();
        let (_, name, _, _) = reovim_plugin_vim::ex_parts(line);
        let name = reovim_plugin_vim::bins::canonical(name);
        let kind = if name == "jumps" && !failed {
            ListingKind::Jumps
        } else {
            ListingKind::Text
        };
        let row = if kind == ListingKind::Jumps && !bound {
            String::new()
        } else if more == 0 {
            String::from(first)
        } else if bound {
            format!("{first}  (+{more} lines)")
        } else {
            String::new()
        };
        if failed {
            self.fails(&row);
        } else {
            self.says(&row);
        }
        let (seq, level, _) = self.vim.borrow().notice();
        let history = !failed && name == "messages";
        if history {
            self.listing.set(Some(seq));
        }
        if (more != 0 || kind == ListingKind::Jumps) && !bound {
            self.show_output(&format!(":{line}"), text, kind)?;
        } else if more != 0 && !history {
            let (_, rest) = text.split_once('\n').ok_or(Error::Invalid)?;
            let notice = format!("{row}\n{rest}");
            let notice = notice.strip_suffix('\n').unwrap_or(&notice);
            self.messages.borrow().push(ctx, level, notice)?;
            self.message_seq.set(seq);
        }
        Ok(())
    }

    /// Display a snapshot in a named, read-only bottom window.
    pub(super) fn show_output(
        &self,
        name: &str,
        text: String,
        kind: ListingKind,
    ) -> Result<(), Error> {
        let error = self.vim.borrow().notice().1 == 3;
        self.pending_output.borrow_mut().push_back(Listing {
            kind,
            origin: self.stay()?.window,
            // open::Ask bounds its display name in UTF-8 bytes.
            name: name[..name.floor_char_boundary(4096)].into(),
            text,
            error,
        });
        Ok(())
    }

    // The Vim Driver owns registration of the immutable source. A Rust
    // caller of Editor::line can be the Client, so present on Vim's turn.
    pub(super) fn present_output(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let next = self.pending_output.borrow_mut().pop_front();
        let Some(mut listing) = next else { return Ok(()) };
        let replaced = self
            .windows_call(ctx, |call| self.replace_output(call, &mut listing));
        match replaced {
            Ok(true) => {
                // Finish retiring the old source before attaching the next.
                self.pending_output.borrow_mut().push_front(listing);
                return Ok(());
            }
            Err(Error::Gone) => {
                self.fails("The window that opened this listing has closed");
                return Ok(());
            }
            Ok(false) => (),
            Err(error) => return Err(error),
        }
        if listing.error {
            let text = &listing.text;
            let notice = text.strip_suffix('\n').unwrap_or(text);
            self.messages.borrow().push(ctx, 3, notice)?;
        }
        match self.open_output(ctx, listing) {
            Err(Error::Busy) => {
                self.fails(
                    "E36: Not enough room for output; enlarge the window",
                );
                Ok(())
            }
            result => result,
        }
    }

    fn replace_output(
        &self,
        call: &mut windows::Call<'_, &dyn Calls>,
        listing: &mut Listing,
    ) -> Result<bool, Error> {
        let tab = call.inspect(listing.origin)?.tab;
        let previous = self.outputs.borrow().values().find_map(|out| {
            let (owner_tab, window) = out.pane?;
            (owner_tab == tab).then_some((window, out.origin))
        });
        let Some((old, origin)) = previous else { return Ok(false) };
        // Preserve the open listing when its original file has closed.
        if listing.origin == old && !self.stays.borrow().contains_key(&origin) {
            return Err(Error::Gone);
        }
        if listing.origin == old {
            listing.origin = origin;
        }
        call.close(old)?;
        Ok(true)
    }

    fn open_output(
        &self,
        ctx: &dyn Calls,
        listing: Listing,
    ) -> Result<(), Error> {
        let Listing { origin, name, mut text, kind, .. } = listing;
        let preview = if kind == ListingKind::Options {
            text = self.options_text(ctx, origin)?;
            Some(crate::options_list::Preview::default())
        } else {
            None
        };
        let stay =
            self.stays.borrow().get(&origin).cloned().ok_or(Error::Gone)?;
        let lines = text.lines().count() as u64;
        let parent = self.home.get().ok_or(Error::Closed)?;
        let source = ctx.register(DRIVER, parent, None)?;
        if let Err(error) = ctx.report(source, Flags::READ, &[]) {
            ctx.unregister(source)?;
            return Err(error);
        }
        self.outputs.borrow_mut().insert(
            source,
            Output { preview, kind, text, origin, draft: NONE, pane: None },
        );
        let result = self.place_output(ctx, source, stay.window, &name, lines);
        if result.is_err() {
            self.retire_output(ctx, source)?;
        }
        result
    }

    fn place_output(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        window: Rd,
        name: &str,
        lines: u64,
    ) -> Result<(), Error> {
        let draft = drafted(ctx, Some(source))?;
        self.outputs.borrow_mut().get_mut(&source).ok_or(Error::Gone)?.draft =
            draft;
        let owner = ops::lookup(ctx, draft, "owner")?;
        ops::put(ctx, owner, encode(&source))?;
        let ask = open::Ask {
            target: draft,
            plugin: "vim".into(),
            name: name.into(),
            line: 0,
            locator: String::new(),
        };
        let pane = self.windows_call(ctx, |call| {
            let tab = call.current()?.tab;
            let place = self.vim.borrow().output_place().into();
            let opened = call.place(windows::Place {
                origin: window,
                ask,
                place,
                content_lines: lines,
                retain: true,
            })?;
            Ok((tab, opened))
        })?;
        self.outputs.borrow_mut().get_mut(&source).ok_or(Error::Gone)?.pane =
            Some(pane);
        Ok(())
    }

    pub(super) fn output_draft(&self, draft: Rd) -> bool {
        self.outputs.borrow().values().any(|o| o.draft == draft)
    }

    pub(super) fn output_key(
        &self,
        key: &Input,
    ) -> Result<Option<OutputKey>, Error> {
        let key = Key::of(key.press.key);
        let vim = self.vim.borrow();
        if vim.mode() != Mode::Normal
            || !matches!(
                key,
                Some(Key::Char('q' | 'x') | Key::Esc | Key::Enter)
            )
            || (key == Some(Key::Char('q')) && vim.recording().is_some())
            || !vim.showcmd().is_empty()
            || !vim.binding_state().0.is_empty()
        {
            return Ok(None);
        }
        let active = self.active_output()?;
        Ok(match (key, active) {
            (Some(Key::Char('x')), Some((rd, ListingKind::Options))) => {
                Some(OutputKey::EditOption(rd))
            }
            (Some(Key::Enter), Some((_, ListingKind::Options))) => {
                Some(OutputKey::KeepOptions)
            }
            (Some(Key::Enter), Some((_, ListingKind::Jumps))) => {
                Some(OutputKey::TakeJump)
            }
            (
                Some(Key::Esc | Key::Char('q')),
                Some((_, ListingKind::Options)),
            ) => Some(OutputKey::RestoreOptions),
            (Some(Key::Esc | Key::Char('q')), Some(_)) => {
                Some(OutputKey::Close)
            }
            _ => None,
        })
    }

    pub(super) fn preview_origin(&self) -> Result<Option<Rd>, Error> {
        let window = self.stay()?.window;
        let Some(source) = self.vim.borrow().source() else { return Ok(None) };
        Ok(self.outputs.borrow().get(&source).and_then(|output| {
            (output.preview.is_some()
                && output.pane.is_some_and(|(_, pane)| pane == window))
            .then_some(output.origin)
        }))
    }

    pub(super) fn active_output(
        &self,
    ) -> Result<Option<(Rd, ListingKind)>, Error> {
        let window = self.stay()?.window;
        Ok(self
            .outputs
            .borrow()
            .values()
            .find(|output| output.pane.is_some_and(|(_, rd)| rd == window))
            .map(|output| (output.origin, output.kind)))
    }

    pub(super) fn close_output(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.windows_call(ctx, |call| call.close(NONE))
    }

    pub(super) fn restore_origin_preview(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<(), Error> {
        let preview = self
            .outputs
            .borrow_mut()
            .values_mut()
            .find(|out| out.origin == origin && out.preview.is_some())
            .and_then(|out| out.preview.take());
        if let Some(preview) = preview {
            self.restore_preview(ctx, origin, preview)?;
        }
        Ok(())
    }

    pub(super) fn output_unshown(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        draft: Rd,
    ) -> Result<(), Error> {
        let mut outputs = self.outputs.borrow_mut();
        let Some((&source, output)) =
            outputs.iter_mut().find(|(_, output)| output.draft == draft)
        else {
            return Ok(());
        };
        let stays = self.stays.borrow();
        if stays.get(&window).is_some_and(|stay| stay.draft == draft) {
            return Ok(());
        }
        let closing = output.pane.is_some_and(|(_, rd)| rd == window);
        let preview = closing.then(|| output.preview.take()).flatten();
        let origin = output.origin;
        output.pane = output.pane.filter(|(_, rd)| *rd != window);
        let retained = stays.values().any(|stay| stay.draft == draft);
        drop(stays);
        drop(outputs);
        if let Some(preview) = preview {
            self.restore_preview(ctx, origin, preview)?;
        }
        if retained {
            return Ok(());
        }
        self.retire_output(ctx, source)
    }

    fn retire_output(&self, ctx: &dyn Calls, source: Rd) -> Result<(), Error> {
        let draft = self.outputs.borrow().get(&source).map(|o| o.draft);
        let Some(draft) = draft else { return Ok(()) };
        self.retire_owned_draft(ctx, draft, source)?;
        self.outputs.borrow_mut().remove(&source);
        ctx.unregister(source)
    }

    pub(super) fn retire_owned_draft(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Rd,
    ) -> Result<(), Error> {
        if draft != NONE {
            already_closed(self.close_draft(ctx, draft))?;
            self.vim.borrow_mut().retired(draft, source);
        }
        Ok(())
    }
}

// :bdelete can already have closed the outgoing draft during rebinding.
const fn already_closed(result: Result<(), Error>) -> Result<(), Error> {
    match result {
        Err(Error::Gone | Error::Invalid) => Ok(()),
        result => crate::closed_draft(result),
    }
}
