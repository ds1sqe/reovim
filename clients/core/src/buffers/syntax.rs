//! Both READ children share one view. Cache hits are fresh up to
//! the last event the Client polled; they never poll the server themselves.

use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{Calls, Error, Handle, Kind, Op, Rd, Rights};
use reovim_sdk::{cell, ops};
use reovim_syntax_api::{EDIT_BYTES, syntax, view};
use reovim_text_api::{history, text};

use crate::Host;
use crate::client::ROOT;

mod decorations;
mod discovery;
use reovim_client_api::filetypes::language;
pub(super) mod geometry;
pub(in crate::buffers) use discovery::Discovery;

#[derive(Default)]
pub(super) struct Notices {
    pub(super) stream: reovim_client_region::messages::Stream,
    said: RefCell<BTreeSet<&'static str>>,
}

impl Notices {
    fn missing(&self, ctx: &dyn Calls, language: &'static str, reason: &str) {
        if self.said.borrow().contains(language) {
            return;
        }
        let message = missing_message(reason, language);
        if self.say(ctx, 6, &message).is_ok() {
            self.said.borrow_mut().insert(language);
        }
    }

    /// One line in this Client's own messages, started at the first.
    pub(super) fn say(
        &self,
        ctx: &dyn Calls,
        level: u8,
        message: &str,
    ) -> Result<(), Error> {
        match self.start(ctx) {
            Ok(_) | Err(Error::Busy) => self.stream.push(ctx, level, message),
            Err(error) => Err(error),
        }
    }

    fn start(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let home = cell::resolve(ctx, ROOT, "/self/dev")?;
        self.stream.start_on(ctx, home, super::ME)
    }
}

fn missing_message(reason: &str, language: &str) -> alloc::string::String {
    let mut message = alloc::format!("{reason} for {language}");
    if reovim_syntax_api::is_pinned(language) {
        message.push_str(": scripts/syntax-install.sh ");
        message.push_str(language);
    }
    message
}

#[test]
fn an_unpinned_language_gets_no_install_hint() {
    assert_eq!(
        missing_message("no usable parser", "unlisted"),
        "no usable parser for unlisted"
    );
}

/// At most eight viewports per query kind at one visible generation.
const VIEWPORTS: usize = 8;

pub(super) struct Syntax {
    endpoint: Rd,
    source: Rd,
    source_handle: Handle,
    language: &'static str,
    notices: Rc<Notices>,
    handle: Option<Handle>,
    rd: Option<Rd>,
    generation: u64,
    cursor: u64,
    cache: Vec<(view::Range, view::Tokens)>,
    decorations: decorations::Cache,
    refused: bool,
    failed: Option<(u64, Error)>,
}

impl Syntax {
    pub(super) fn for_source(
        ctx: &dyn Calls,
        source: Option<Rd>,
        over: Rd,
        h: Handle,
        notices: &Rc<Notices>,
    ) -> Result<Option<Self>, Error> {
        let Some(source) = source else { return Ok(None) };
        let name = ops::info(ctx, source)?.name.unwrap_or_default();
        let Some(language) = language(&name) else { return Ok(None) };
        let endpoint = match cell::resolve(ctx, ROOT, "/module/syntax/open") {
            Ok(rd) => rd,
            Err(Error::Invalid | Error::Gone | Error::Unsupported) => {
                notices.missing(ctx, language, "syntax module missing");
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        Ok(Some(Self::new(endpoint, over, h, language, notices.clone())))
    }

    fn new(
        endpoint: Rd,
        source: Rd,
        source_handle: Handle,
        language: &'static str,
        notices: Rc<Notices>,
    ) -> Self {
        Self {
            endpoint,
            source,
            source_handle,
            language,
            notices,
            handle: None,
            rd: None,
            generation: 0,
            cursor: 0,
            cache: Vec::new(),
            decorations: decorations::Cache::default(),
            refused: false,
            failed: None,
        }
    }

    fn clear_cache(&mut self) {
        self.cache.clear();
        self.decorations = decorations::Cache::default();
    }

    pub(super) fn retire(&mut self, ctx: &dyn Calls) {
        self.clear_cache();
        self.failed = None;
        self.rd = None;
        if let Some(h) = self.handle.take() {
            let _ = ops::close(ctx, h);
        }
    }

    pub(super) const fn retry(&mut self) {
        self.refused = false;
    }

    fn open(&mut self, mut ctx: &dyn Calls, bytes: &[u8]) -> Result<(), Error> {
        if self.refused {
            return Err(Error::Invalid);
        }
        let h = ctx.open(self.endpoint, Rights::WRITE)?;
        let args = syntax::Open {
            source: self.source,
            language: self.language.into(),
        };
        let opened = syntax::Call(&mut ctx, h).open(args);
        let _ = ops::close(ctx, h);
        if opened == Err(Error::Unsupported) {
            self.notices.missing(ctx, self.language, "no usable parser");
        }
        self.refused =
            matches!(opened, Err(Error::Invalid | Error::Unsupported));
        if self.refused {
            // Draft consumers use Invalid for an unavailable syntax view.
            return Err(Error::Invalid);
        }
        let rd = opened?;
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE))?;
        self.handle = Some(h);
        self.rd = Some(rd);
        ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        self.generation = 1;
        let head = history::Call(&mut ctx, self.source_handle).current()?.head;
        let source = ops::whole(ctx, self.source_handle)?;
        // Fence changes the lazy view may not have observed between reads.
        if history::Call(&mut ctx, self.source_handle).current()?.head != head {
            return Err(Error::Stale);
        }
        if source != bytes {
            let text =
                core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
            self.replace(ctx, 0, source.len() as u64, text)?;
        }
        Ok(())
    }

    /// Split only at UTF-8 boundaries; text's edit bound exceeds view's.
    fn replace(
        &mut self,
        ctx: &dyn Calls,
        mut at: u64,
        len: u64,
        mut text: &str,
    ) -> Result<(), Error> {
        let end = chunk_end(text);
        self.one(ctx, at, len, &text[..end])?;
        at += end as u64;
        text = &text[end..];
        while !text.is_empty() {
            let end = chunk_end(text);
            self.one(ctx, at, 0, &text[..end])?;
            at += end as u64;
            text = &text[end..];
        }
        Ok(())
    }

    fn one(
        &mut self,
        mut ctx: &dyn Calls,
        at: u64,
        len: u64,
        text: &str,
    ) -> Result<(), Error> {
        let h = self.handle.ok_or(Error::Gone)?;
        let edit = view::Edit {
            base: self.generation,
            at,
            len,
            text: text.to_string(),
        };
        self.generation = view::Call(&mut ctx, h).edit(edit)?;
        Ok(())
    }

    pub(super) fn feed(&mut self, ctx: &dyn Calls, edits: &[text::Edit]) {
        self.clear_cache();
        self.failed = None;
        if self.handle.is_none() {
            return;
        }
        if self.push(ctx, edits).is_err() {
            // A failed optional view must never reject an accepted edit.
            self.retire(ctx);
        }
    }

    fn push(
        &mut self,
        ctx: &dyn Calls,
        edits: &[text::Edit],
    ) -> Result<(), Error> {
        for edit in edits {
            self.replace(ctx, edit.at, edit.len, &edit.text)?;
        }
        Ok(())
    }

    pub(super) fn refresh(&mut self, ctx: &dyn Calls) {
        self.clear_cache();
        // A no-op edit fences source acknowledgement without spending
        // another parse slice before the next paint.
        if self.handle.is_some() && self.one(ctx, 0, 0, "").is_err() {
            self.retire(ctx);
        }
    }

    fn polled(&mut self, ctx: &dyn Calls, host: &Host) {
        let (events, cursor) = host.polled(self.cursor);
        self.cursor = cursor;
        let (source, view) = (self.source, self.rd);
        let concerns = |event: &&reovim_kernel_interface::Event| {
            event.rd == source
                || Some(event.rd) == view
                || event.kind == Kind::Overflow
        };
        let mut relevant = events.iter().filter(concerns);
        if relevant.any(|event| {
            matches!(event.kind, Kind::Modify | Kind::Overflow | Kind::Gone)
        }) {
            self.clear_cache();
        }
        if events
            .iter()
            .filter(concerns)
            .any(|event| matches!(event.kind, Kind::Overflow | Kind::Gone))
        {
            self.retire(ctx);
        }
    }

    pub(super) fn tokens(
        &mut self,
        ctx: &dyn Calls,
        host: &Host,
        bytes: impl FnOnce() -> Result<Vec<u8>, Error>,
        range: view::Range,
    ) -> Result<view::Tokens, Error> {
        self.polled(ctx, host);
        if range.from > range.to {
            return Err(Error::Invalid);
        }
        if let Some(tokens) = self.cached(&range) {
            return Ok(tokens);
        }
        if let Some((generation, error)) = self.failed
            && generation == self.generation
        {
            return Err(error);
        }
        let bytes = bytes()?;
        if range.to > bytes.len() as u64 {
            return Err(Error::Invalid);
        }
        let result =
            self.queried(ctx, &bytes, range.clone()).and_then(|tokens| {
                geometry::spans(
                    tokens.items.iter().map(|item| (item.at, item.len)),
                    &range,
                    bytes.len() as u64,
                )?;
                Ok(tokens)
            });
        let tokens = match result {
            Ok(tokens) => tokens,
            Err(error @ (Error::NoSpace | Error::Unsupported)) => {
                self.failed = Some((self.generation, error));
                self.grumbled(ctx, error);
                return Err(error);
            }
            Err(error) => {
                self.retire(ctx);
                return Err(error);
            }
        };
        self.generation = tokens.generation;
        if !tokens.settled {
            return Ok(tokens);
        }
        if self.cache.len() == VIEWPORTS {
            self.cache.remove(0);
        }
        self.cache.push((range, tokens.clone()));
        Ok(tokens)
    }

    fn ready(
        &mut self,
        ctx: &dyn Calls,
        host: &Host,
        bytes: impl FnOnce() -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        self.polled(ctx, host);
        let opened = match self.handle {
            None => self.open(ctx, &bytes()?),
            Some(_) => Ok(()),
        };
        if let Err(error) = opened {
            self.retire(ctx);
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn exact<T>(
        &mut self,
        ctx: &mut &dyn Calls,
        query: impl FnOnce(&mut &dyn Calls, Handle) -> Result<(u64, T), Error>,
    ) -> Result<T, Error> {
        let result = query(ctx, self.handle.ok_or(Error::Gone)?);
        let answer = result.and_then(|(generation, answer)| {
            (generation == self.generation)
                .then_some(answer)
                .ok_or(Error::Stale)
        });
        if matches!(answer, Err(Error::Stale | Error::Gone)) {
            self.retire(*ctx);
        }
        answer
    }

    fn grumbled(&self, ctx: &dyn Calls, error: Error) {
        let said = alloc::format!(
            "<4>syntax source={} generation={} {error:?}",
            self.source.0,
            self.generation
        );
        let Ok(log) = cell::resolve(ctx, ROOT, "/sys/log") else { return };
        let _ = ops::put(ctx, log, said.into_bytes());
    }

    fn queried(
        &mut self,
        ctx: &dyn Calls,
        bytes: &[u8],
        range: view::Range,
    ) -> Result<view::Tokens, Error> {
        if self.handle.is_none() {
            self.open(ctx, bytes)?;
        }
        match self.query(ctx, range.clone()) {
            Err(Error::Stale) => {
                self.retire(ctx);
                self.open(ctx, bytes)?;
                self.query(ctx, range)
            }
            answer => answer,
        }
    }

    fn query(
        &self,
        mut ctx: &dyn Calls,
        range: view::Range,
    ) -> Result<view::Tokens, Error> {
        let h = self.handle.ok_or(Error::Gone)?;
        let tokens = view::Call(&mut ctx, h).tokens(range)?;
        // A source refresh may advance the view ahead of the local draft.
        if tokens.generation != self.generation {
            return Err(Error::Stale);
        }
        Ok(tokens)
    }

    fn cached(&self, range: &view::Range) -> Option<view::Tokens> {
        let (_, tokens) = self.cache.iter().rev().find(|(held, tokens)| {
            tokens.generation == self.generation
                && range.from >= held.from
                && range.to <= held.to
        })?;
        if range.from == range.to {
            return Some(view::Tokens {
                generation: tokens.generation,
                items: Vec::new(),
                settled: true,
            });
        }
        let items = tokens
            .items
            .iter()
            .filter(|item| {
                item.at < range.to && item.at + item.len > range.from
            })
            .cloned()
            .collect();
        Some(view::Tokens {
            generation: tokens.generation,
            items,
            settled: true,
        })
    }
}

impl super::Buffers {
    pub(super) fn projected<T>(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        query: impl FnOnce(&mut Syntax, u64) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let draft = match self.state.borrow().nodes.get(&rd) {
            Some(super::Node::Syntax(draft)) => *draft,
            _ => return Err(Error::Unsupported),
        };
        let length = self.on(draft, |draft| draft.length())?;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let mut answer = Err(Error::Unsupported);
        self.syntax(draft, |syntax| {
            let bytes = || self.on(draft, |draft| draft.bytes.as_ref().clone());
            answer = syntax
                .ready(ctx, &host, bytes)
                .and_then(|()| query(syntax, length));
        })?;
        answer
    }
}

fn chunk_end(text: &str) -> usize {
    let mut end = text.len().min(EDIT_BYTES as usize);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[test]
fn chunks_keep_complete_unicode_scalars() {
    let prefix = "\u{2003}".repeat(EDIT_BYTES as usize / 3);
    let text = alloc::format!("{prefix}\u{2003}alpha");
    let end = chunk_end(&text);
    assert_eq!(&text[..end], prefix);
    assert_eq!(&text[end..], "\u{2003}alpha");
    assert_eq!(chunk_end("alpha"), "alpha".len());
    assert_eq!(chunk_end(""), 0);
}
