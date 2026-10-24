//! The tokens cell serves `view.tokens` only. Cache hits are fresh up to
//! the last event the Client polled; they never poll the server themselves.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Handle, Kind, Op, Rd, Rights};
use reovim_sdk::{cell, ops};
use reovim_syntax_api::{EDIT_BYTES, syntax, view};
use reovim_text_api::{history, text};

use crate::Host;
use crate::client::ROOT;

mod filetypes;

/// At most eight queried viewports, all tied to one visible generation.
const VIEWPORTS: usize = 8;

pub(super) struct Syntax {
    endpoint: Rd,
    source: Rd,
    source_handle: Handle,
    language: String,
    handle: Option<Handle>,
    rd: Option<Rd>,
    generation: u64,
    cursor: u64,
    cache: Vec<(view::Range, view::Tokens)>,
    refused: Option<Error>,
}

impl Syntax {
    pub(super) fn for_source(
        ctx: &dyn Calls,
        source: Option<Rd>,
        over: Rd,
        h: Handle,
    ) -> Result<Option<Self>, Error> {
        let Some(source) = source else { return Ok(None) };
        let name = ops::info(ctx, source)?.name.unwrap_or_default();
        let Some(language) = language(&name) else { return Ok(None) };
        let endpoint = match cell::resolve(ctx, ROOT, "/module/syntax/open") {
            Ok(rd) => rd,
            Err(Error::Invalid | Error::Gone | Error::Unsupported) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        Ok(Some(Self {
            endpoint,
            source: over,
            source_handle: h,
            language: language.to_string(),
            handle: None,
            rd: None,
            generation: 0,
            cursor: 0,
            cache: Vec::new(),
            refused: None,
        }))
    }

    pub(super) fn retire(&mut self, ctx: &dyn Calls) {
        self.cache.clear();
        self.rd = None;
        if let Some(h) = self.handle.take() {
            let _ = ops::close(ctx, h);
        }
    }

    pub(super) const fn retry(&mut self) {
        self.refused = None;
    }

    fn open(&mut self, mut ctx: &dyn Calls, bytes: &[u8]) -> Result<(), Error> {
        if let Some(error) = self.refused {
            return Err(error);
        }
        let h = ctx.open(self.endpoint, Rights::WRITE)?;
        let args = syntax::Open {
            source: self.source,
            language: self.language.clone(),
        };
        let opened = syntax::Call(&mut ctx, h).open(args);
        let _ = ops::close(ctx, h);
        self.refused = opened.as_ref().err().copied().filter(|error| {
            matches!(error, Error::Invalid | Error::Unsupported)
        });
        let rd = opened?;
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE))?;
        self.handle = Some(h);
        self.rd = Some(rd);
        ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        self.generation = view::Call(&mut ctx, h)
            .tokens(view::Range { from: 0, to: 0 })?
            .generation;
        let head = history::Call(&mut ctx, self.source_handle).tree()?.head;
        let source = ops::whole(ctx, self.source_handle)?;
        self.query(ctx, view::Range { from: 0, to: 0 })?;
        // Fence changes the lazy view may not have observed between reads.
        if history::Call(&mut ctx, self.source_handle).tree()?.head != head {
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
        self.cache.clear();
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
        self.cache.clear();
        if self.handle.is_some()
            && self.query(ctx, view::Range { from: 0, to: 0 }).is_err()
        {
            self.retire(ctx);
        }
    }

    fn polled(&mut self, ctx: &dyn Calls, host: &Host) {
        let (events, cursor) = host.polled(self.cursor);
        self.cursor = cursor;
        let concerns = |event: &&reovim_kernel_interface::Event| {
            event.rd == self.source
                || Some(event.rd) == self.rd
                || event.kind == Kind::Overflow
        };
        let mut relevant = events.iter().filter(concerns);
        if relevant.any(|event| {
            matches!(event.kind, Kind::Modify | Kind::Overflow | Kind::Gone)
        }) {
            self.cache.clear();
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
        let bytes = bytes()?;
        if range.to > bytes.len() as u64 {
            return Err(Error::Invalid);
        }
        let tokens = self
            .queried(ctx, &bytes, range.clone())
            .inspect_err(|_| self.retire(ctx))?;
        self.generation = tokens.generation;
        if self.cache.len() == VIEWPORTS {
            self.cache.remove(0);
        }
        self.cache.push((range, tokens.clone()));
        Ok(tokens)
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
        Some(view::Tokens { generation: tokens.generation, items })
    }
}

fn language(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1;
    filetypes::EXTENSIONS
        .iter()
        .find_map(|&(ext, language)| (ext == extension).then_some(language))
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
