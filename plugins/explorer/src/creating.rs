//! Creation through the directory's declared filesystem operations.

use super::{Calls, Error, Loaded, Rd, Rights, String, Vec, ops, prompt};
use alloc::format;
use reovim_client_api::chrome::{
    TOO_LONG, first_line, minibuffer, paste_whole, regions,
};
use reovim_client_api::{Key, keyboard, origin, resolver};
use reovim_fs_api::fs;
use reovim_sdk::{cell, walk::ROOT};

impl Loaded {
    pub(super) fn bind_regions(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let rd = cell::resolve(ctx, ROOT, "/self/dev/regions")?;
        self.regions.set(rd).map_err(|_| Error::Busy)
    }

    /// `press` as the line that has the keys answers it, if one does.
    pub(super) fn route(
        &self,
        mut ctx: &dyn Calls,
        press: keyboard::Press,
    ) -> Result<bool, Error> {
        let rd = *self.regions.get().ok_or(Error::Closed)?;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = regions::Call(&mut ctx, h).route(resolver::Input {
            press,
            origin: origin::TYPED,
            released: false,
        });
        ops::close(ctx, h)?;
        result
    }

    pub(super) fn routed(
        &self,
        ctx: &dyn Calls,
        press: keyboard::Press,
    ) -> Result<bool, Error> {
        let result = self.route(ctx, press);
        if let Err(error @ (Error::Invalid | Error::NoSpace)) = result {
            self.creation_result(ctx, Err(error))?;
            return Ok(true);
        }
        result
    }

    /// The first line of the paste `press` is, on the line that took it.
    pub(super) fn paste_routed(
        &self,
        ctx: &dyn Calls,
        press: &keyboard::Press,
    ) -> Result<(), Error> {
        let text = self.text_of(Key::of(press.key));
        let (line, more) = first_line(&text);
        let whole = paste_whole(line, |key| {
            self.route(
                ctx,
                keyboard::Press { key: key.code(), ..press.clone() },
            )
        })?;
        if !whole {
            return self.messages.push(ctx, 3, TOO_LONG);
        }
        more.map_or(Ok(()), |more| self.messages.push(ctx, 6, &more))
    }

    pub(super) fn create_prompt(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<(), Error> {
        let dir = self.state.borrow().dir.ok_or(Error::Closed)?;
        if !ops::info(ctx, dir)?.apis.contains(&fs::hash()) {
            return Err(Error::Unsupported);
        }
        let rd = cell::resolve(ctx, ROOT, "/self/minibuffer/line")?;
        let h = ctx.open(rd, Rights::WRITE)?;
        self.creating.set(true);
        let result = minibuffer::Call(&mut ctx, h).open(minibuffer::Open {
            owner: *self.prompt.get().ok_or(Error::Closed)?,
            prompt: "Create: ".into(),
            history: "explorer-create".into(),
            text: String::new(),
        });
        let closed = ops::close(ctx, h);
        if result.is_err() {
            self.creating.set(false);
        }
        result.and(closed)
    }

    pub(super) fn creation_result(
        &self,
        ctx: &dyn Calls,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        match result {
            Ok(()) => Ok(()),
            Err(error) => self.messages.push(
                ctx,
                3,
                &format!("Explorer create: {error:?}"),
            ),
        }
    }

    fn create(&self, ctx: &dyn Calls, text: &str) -> Result<(), Error> {
        if text.is_empty() {
            return Ok(());
        }
        let dir = self.state.borrow().dir.ok_or(Error::Closed)?;
        let rd = create(ctx, dir, text)?;
        self.fill(ctx)?;
        let mut state = self.state.borrow_mut();
        state.at = state
            .entries
            .iter()
            .position(|entry| entry.rd == rd)
            .ok_or(Error::Stale)?;
        Ok(())
    }

    fn active_creation(&self) -> Result<(), Error> {
        self.creating.get().then_some(()).ok_or(Error::Invalid)
    }
}

impl prompt::Api for Loaded {
    fn changed(&self, _: &dyn Calls, _: Rd, _: String) -> Result<(), Error> {
        self.active_creation()
    }

    fn submit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<(), Error> {
        self.active_creation()?;
        self.creating.set(false);
        let result = self.create(ctx, &text);
        self.creation_result(ctx, result)
    }

    fn cancel(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        self.active_creation()?;
        self.creating.set(false);
        Ok(())
    }

    fn complete(
        &self,
        _: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<prompt::Completion, Error> {
        self.active_creation()?;
        Ok(prompt::Completion {
            text,
            from: 0,
            candidates: Vec::new(),
            form: String::new(),
        })
    }
}

pub fn create(mut ctx: &dyn Calls, dir: Rd, text: &str) -> Result<Rd, Error> {
    let name = text.strip_suffix('/').unwrap_or(text);
    if name.is_empty()
        || name.len() > 255
        || matches!(name, "." | "..")
        || name.contains(['/', '\0'])
    {
        return Err(Error::Invalid);
    }
    let h = ctx.open(dir, Rights::WRITE)?;
    let result = if text.ends_with('/') {
        fs::Call(&mut ctx, h).mkdir(name.into())
    } else {
        fs::Call(&mut ctx, h).create(name.into())
    };
    let closed = ops::close(ctx, h);
    let rd = result?;
    closed?;
    Ok(rd)
}
