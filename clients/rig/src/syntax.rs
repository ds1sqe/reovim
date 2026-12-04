//! Server-only word-parser test fixture, without tree-sitter.
//!
//! ```
//! let rig = reovim_rig::Rig::new("word-parser");
//! rig.load("syntax", reovim_rig::syntax::boot()).unwrap();
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Module, Rd,
    Reply, Rights, spliced,
};
use reovim_sdk::ops;
use reovim_syntax_api::{CAPTURES, EDIT_BYTES, syntax, view};

struct View {
    source: Handle,
    baseline: String,
    text: String,
    generation: u64,
    stale: bool,
}

impl View {
    fn refresh(&mut self, source: String) -> Result<(), Error> {
        if self.stale {
            return Err(Error::Stale);
        }
        if source == self.text {
            self.baseline = source;
            return Ok(());
        }
        if source == self.baseline {
            return Ok(());
        }
        if self.text != self.baseline {
            self.stale = true;
            return Err(Error::Stale);
        }
        self.install(source.clone())?;
        self.baseline = source;
        Ok(())
    }

    fn install(&mut self, text: String) -> Result<(), Error> {
        if self.text != text {
            let next = self.generation.checked_add(1).ok_or(Error::NoSpace)?;
            self.text = text;
            self.generation = next;
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    open: Option<Rd>,
    next: u64,
    views: BTreeMap<Rd, View>,
}

#[derive(Default)]
struct Syntax(RefCell<State>);

/// The fixture deliberately snapshots at most one bounded edit's bytes.
fn source(ctx: &dyn Calls, h: Handle) -> Result<String, Error> {
    let bytes = ops::read(ctx, h, 0, EDIT_BYTES + 1)?;
    if bytes.len() > EDIT_BYTES as usize {
        return Err(Error::NoSpace);
    }
    String::from_utf8(bytes).map_err(|_| Error::Invalid)
}

impl Syntax {
    fn refresh(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let h = self.0.borrow().views.get(&rd).ok_or(Error::Gone)?.source;
        let bytes = source(ctx, h)?;
        self.0
            .borrow_mut()
            .views
            .get_mut(&rd)
            .ok_or(Error::Gone)?
            .refresh(bytes)
    }

    fn opened(&self, ctx: &dyn Calls, h: Handle) -> Result<Rd, Error> {
        let text = source(ctx, h)?;
        let (home, name) = {
            let mut s = self.0.borrow_mut();
            let home = s.home.ok_or(Error::Invalid)?;
            let name = s.next.to_string();
            s.next += 1;
            (home, name)
        };
        let rd = ctx.register(DriverId(0), home, Some(&name))?;
        let flags = Flags::READ.union(Flags::WRITE);
        if let Err(error) = ctx.report(rd, flags, &[view::decl()]) {
            let _ = ctx.unregister(rd);
            return Err(error);
        }
        let view = View {
            source: h,
            baseline: text.clone(),
            text,
            generation: 1,
            stale: false,
        };
        self.0.borrow_mut().views.insert(rd, view);
        Ok(rd)
    }

    fn close_view(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let Some(view) = self.0.borrow_mut().views.remove(&rd) else {
            return Ok(());
        };
        let closed = ops::close(ctx, view.source);
        let gone = ctx.unregister(rd);
        closed.and(gone)
    }
}

impl syntax::Api for Syntax {
    fn open(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: syntax::Open,
    ) -> Result<Rd, Error> {
        let mut name = args.language.bytes();
        if Some(rd) != self.0.borrow().open
            || !name.next().is_some_and(|c| c.is_ascii_lowercase())
            || !name.all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'
            })
        {
            return Err(Error::Invalid);
        }
        if args.language != "rust" {
            return Err(Error::Unsupported);
        }
        let h = ctx.open(args.source, Rights::READ)?;
        self.opened(ctx, h).inspect_err(|_| {
            let _ = ops::close(ctx, h);
        })
    }
}

impl view::Api for Syntax {
    fn decorations(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: view::Range,
    ) -> Result<view::Decorations, Error> {
        Err(Error::Unsupported)
    }

    fn folds(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Folds, Error> {
        let tokens = self.tokens(ctx, rd, range)?;
        Ok(view::Folds {
            generation: tokens.generation,
            items: tokens
                .items
                .into_iter()
                .map(|capture| view::Fold { at: capture.at, len: capture.len })
                .collect(),
        })
    }

    fn indent(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: view::IndentAt,
    ) -> Result<view::Indent, Error> {
        if args.width == 0 || args.tabstop == 0 {
            return Err(Error::Invalid);
        }
        self.refresh(ctx, rd)?;
        let state = self.0.borrow();
        let v = state.views.get(&rd).ok_or(Error::Gone)?;
        let row = usize::try_from(args.line).map_err(|_| Error::Invalid)?;
        let line = if v.text.is_empty() && row == 0 {
            ""
        } else {
            v.text.lines().nth(row).ok_or(Error::Invalid)?
        };
        Ok(view::Indent {
            generation: v.generation,
            columns: indentation(line, args.tabstop)?,
        })
    }

    fn language(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: u64,
    ) -> Result<view::Language, Error> {
        Err(Error::Unsupported)
    }

    fn objects(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: view::Range,
    ) -> Result<view::Objects, Error> {
        Err(Error::Unsupported)
    }

    fn tokens(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Tokens, Error> {
        self.refresh(ctx, rd)?;
        let s = self.0.borrow();
        let v = s.views.get(&rd).ok_or(Error::Gone)?;
        if range.from > range.to || range.to > v.text.len() as u64 {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        for (at, len) in words(&v.text) {
            capture(&mut items, &range, at, len)?;
        }
        Ok(view::Tokens { generation: v.generation, items, settled: true })
    }

    fn node(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
    ) -> Result<view::Nodes, Error> {
        self.refresh(ctx, rd)?;
        let s = self.0.borrow();
        let v = s.views.get(&rd).ok_or(Error::Gone)?;
        if at > v.text.len() as u64 {
            return Err(Error::Invalid);
        }
        let eof = v.text.len() as u64;
        let word = words(&v.text).into_iter().find(|(start, len)| {
            *start <= at && (at < start + len || at == eof && at == start + len)
        });
        let mut items = Vec::new();
        if let Some((at, len)) = word {
            items.push(view::Node {
                at,
                len,
                kind: "word".into(),
                missing: false,
                children: Vec::new(),
                before: view::Expected {
                    available: false,
                    symbols: Vec::new(),
                },
                after: view::Expected { available: false, symbols: Vec::new() },
            });
        }
        items.push(view::Node {
            at: 0,
            len: v.text.len() as u64,
            kind: "document".into(),
            missing: false,
            children: Vec::new(),
            before: view::Expected { available: false, symbols: Vec::new() },
            after: view::Expected { available: false, symbols: Vec::new() },
        });
        Ok(view::Nodes { generation: v.generation, items })
    }

    fn edit(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edit: view::Edit,
    ) -> Result<u64, Error> {
        self.refresh(ctx, rd)?;
        let mut s = self.0.borrow_mut();
        let v = s.views.get_mut(&rd).ok_or(Error::Gone)?;
        if edit.base != v.generation {
            return Err(Error::Stale);
        }
        let end = edit.at.checked_add(edit.len).ok_or(Error::Invalid)?;
        let at = usize::try_from(edit.at).map_err(|_| Error::Invalid)?;
        let end = usize::try_from(end).map_err(|_| Error::Invalid)?;
        if !v.text.is_char_boundary(at) || !v.text.is_char_boundary(end) {
            return Err(Error::Invalid);
        }
        let next = spliced(
            v.text.as_bytes(),
            edit.at,
            edit.len,
            edit.text.as_bytes(),
        )?;
        if next.len() > EDIT_BYTES as usize {
            return Err(Error::NoSpace);
        }
        v.install(String::from_utf8(next).map_err(|_| Error::Invalid)?)?;
        Ok(v.generation)
    }
}

fn indentation(line: &str, tabstop: u32) -> Result<i64, Error> {
    let mut columns = 0i64;
    for c in line.bytes() {
        let extra = match c {
            b' ' => 1,
            b'\t' => i64::from(tabstop) - columns % i64::from(tabstop),
            _ => break,
        };
        columns = columns.checked_add(extra).ok_or(Error::NoSpace)?;
    }
    Ok(columns)
}

fn words(text: &str) -> Vec<(u64, u64)> {
    let mut at = 0;
    text.split_whitespace()
        .map(|word| {
            at += text[at..].find(word).unwrap();
            let start = at;
            at += word.len();
            (start as u64, word.len() as u64)
        })
        .collect()
}

fn capture(
    items: &mut Vec<view::Capture>,
    range: &view::Range,
    at: u64,
    len: u64,
) -> Result<(), Error> {
    if range.from == range.to || at >= range.to || at + len <= range.from {
        return Ok(());
    }
    if items.len() == CAPTURES as usize {
        return Err(Error::NoSpace);
    }
    items.push(view::Capture { at, len, kind: "word".into(), priority: 101 });
    Ok(())
}

impl Module for Syntax {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        let flags = Flags::READ.union(Flags::WRITE);
        ctx.report(rd, flags, &[syntax::decl()])?;
        let mut s = self.0.borrow_mut();
        s.home = Some(home);
        s.open = Some(rd);
        Ok(())
    }
}

impl Driver for Syntax {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == syntax::hash() {
            return syntax::dispatch(self, ctx, Rd(h), method, input).into();
        }
        if api == view::hash() {
            return view::dispatch(self, ctx, Rd(h), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.close_view(ctx, Rd(h)).into()
    }
}

/// Assemble the server-side word-parser fixture, supporting `rust`.
///
/// ```
/// let rig = reovim_rig::Rig::new("syntax-fixture");
/// rig.load("syntax", reovim_rig::syntax::boot()).unwrap();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let syntax = Rc::new(Syntax::default());
    Booted { module: syntax.clone(), drivers: vec![syntax] }
}
