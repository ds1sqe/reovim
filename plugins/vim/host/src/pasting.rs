//! A paste in the queue of keys: when it is its turn, and the line it is
//! put on.

use reovim_client_api::Key;
use reovim_client_api::chrome::{TOO_LONG, first_line, paste_whole};

use super::{Calls, Editor, Error, Input, ROOT, String, TYPED, Vim, cell, ops};
use core::cell::RefMut;

/// The number of the paste `input` is, when it is one.
fn paste(input: &Input) -> Option<u32> {
    match Key::of(input.press.key) {
        Some(Key::Paste(number)) => Some(number),
        _ => None,
    }
}

impl Editor {
    /// The engine, told whether this window's draft takes edits: a refusal
    /// after the key would find Insert mode begun, and what is typed lost.
    pub(super) fn modifies(&self) -> RefMut<'_, Vim> {
        let on = self.stay().is_ok_and(|s| s.modifiable && s.editable);
        let mut vim = self.vim.borrow_mut();
        vim.modifiable(on);
        vim
    }

    /// Keep `text`, which a terminal pasted, and give the key that puts it
    /// in; see `Vim::pasted`.
    pub fn keep_paste(&self, text: &str) -> Key {
        self.vim.borrow_mut().pasted(text)
    }

    /// The next input to run. A paste typed behind half a command is laid
    /// aside until the command has ended, in whichever window that is, and
    /// the keys it fed, as a macro does, have run.
    ///
    /// The window counts the keys taken from the front of what it has, and
    /// gives the rest to the next one: each is counted as it is taken.
    pub(super) fn next_input(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Option<Input>, Error> {
        let fed = |input: &Input| input.origin != TYPED;
        let feeding = self.queue.borrow().front().is_some_and(fed);
        if self.vim.borrow().awaits_key() {
            self.lay_aside(ctx)?;
        } else if !feeding
            && let Some(input) = self.aside.borrow_mut().pop_front()
        {
            return Ok(Some(input));
        }
        let next = self.queue.borrow_mut().pop_front();
        if let Some(input) = &next {
            self.acknowledged(ctx, input)?;
        }
        Ok(next)
    }

    /// Take the pastes at the front of the queue.
    fn lay_aside(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let pasted =
            |input: &&Input| input.origin == TYPED && paste(input).is_some();
        let mut queue = self.queue.borrow_mut();
        let count = queue.iter().take_while(pasted).count();
        let rest = queue.split_off(count);
        let taken = core::mem::replace(&mut *queue, rest);
        drop(queue);
        taken.into_iter().try_for_each(|input| {
            self.acknowledged(ctx, &input)?;
            self.aside.borrow_mut().push_back(input);
            Ok(())
        })
    }

    /// What was laid aside, typed again where the command that ended left
    /// for a Plugin that is not Vim: the Editor does not run there.
    pub(super) fn hand_on(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let none = self.aside.borrow().is_empty();
        if none || self.vim.borrow().awaits_key() {
            return Ok(());
        }
        let stay = self.stay()?;
        if self.active_context(ctx, &stay)? {
            return Ok(());
        }
        let keyboard = cell::resolve(ctx, ROOT, "/self/dev/input/keyboard")?;
        let aside = core::mem::take(&mut *self.aside.borrow_mut());
        aside.into_iter().try_for_each(|input| {
            let code = input.press.key.to_le_bytes().to_vec();
            ops::put(ctx, keyboard, code).map(|_| ())
        })
    }

    /// The text of the paste `number`. Empty where it is no longer kept.
    #[must_use]
    pub fn pasted_text(&self, number: u32) -> String {
        let text = self.vim.borrow().pasted_text(number);
        text.as_deref().unwrap_or_default().into()
    }

    /// The first line of a paste, each char as if typed on the line that
    /// took `input`. Nothing in it ends the line or runs it. Where there
    /// is no room for all of it, none of it goes in. Lines left out are
    /// said.
    pub(super) fn paste_routed(
        &self,
        ctx: &dyn Calls,
        input: &Input,
    ) -> Result<(), Error> {
        let Some(number) = paste(input) else { return Ok(()) };
        let text = self.pasted_text(number);
        let (line, more) = first_line(&text);
        let whole = paste_whole(line, |key| {
            let mut input = input.clone();
            input.press.key = key.code();
            self.route(ctx, input)
        })?;
        if !whole {
            self.fails(TOO_LONG);
        } else if let Some(more) = more {
            self.says(&more);
        }
        Ok(())
    }
}
