use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use reovim_client_api::pairs::{PairDecision, PairKey};
use reovim_kernel_interface::{Error, Rd};
use reovim_syntax_api::view::{Node, Nodes};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Angle(bool),
    Tag,
}

#[derive(Clone)]
struct Owned {
    open: usize,
    at: usize,
    text: String,
    kind: Kind,
}

#[derive(Clone, Default)]
pub struct State {
    draft: Option<Rd>,
    text: Vec<u8>,
    cursor: usize,
    owned: Vec<Owned>,
    promoted: Option<usize>,
}

pub const fn unchanged() -> PairDecision {
    PairDecision {
        generation: 0,
        active: true,
        handled: false,
        edit: false,
        at: 0,
        len: 0,
        text: String::new(),
        cursor: 0,
    }
}

pub const fn inactive() -> PairDecision {
    let mut reply = unchanged();
    reply.active = false;
    reply
}

const fn decision(
    at: usize,
    len: usize,
    text: String,
    cursor: usize,
) -> PairDecision {
    PairDecision {
        generation: 0,
        active: true,
        handled: true,
        edit: len != 0 || !text.is_empty(),
        at: at as u64,
        len: len as u64,
        text,
        cursor: cursor as u64,
    }
}

fn scalar(key: &PairKey) -> Result<char, Error> {
    u32::try_from(key.scalar)
        .ok()
        .and_then(char::from_u32)
        .ok_or(Error::Invalid)
}

fn source(bytes: &[u8], at: u64) -> Result<(&str, usize), Error> {
    let text = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
    if !text.is_char_boundary(at) {
        return Err(Error::Invalid);
    }
    Ok((text, at))
}

impl State {
    pub const fn owned(&self) -> usize {
        self.owned.len()
    }

    pub fn accept(&mut self, key: &PairKey, bytes: &[u8]) -> Result<(), Error> {
        let (_, at) = source(bytes, key.at)?;
        let (_, cursor) = source(bytes, key.cursor)?;
        if self.draft == Some(key.draft)
            && self.text == bytes
            && self.cursor == cursor
        {
            return Ok(());
        }
        let c = scalar(key)?;
        let mut expected = self.text.clone();
        if self.draft != Some(key.draft)
            || at != self.cursor
            || at > expected.len()
        {
            return Err(Error::Stale);
        }
        expected.splice(at..at, c.to_string().bytes());
        if expected != bytes || cursor != at + c.len_utf8() {
            return Err(Error::Stale);
        }
        self.promoted.take();
        self.shift(at, c.len_utf8().cast_signed());
        self.text = bytes.into();
        self.cursor = cursor;
        Ok(())
    }

    pub fn replay(
        &mut self,
        key: &PairKey,
        nodes: Option<&Nodes>,
    ) -> Result<(), Error> {
        let mut bytes = self.text.clone();
        let reply = self.before(key, &bytes)?;
        let c = scalar(key)?;
        let mut accepted = key.clone();
        if reply.handled {
            accepted.cursor = reply.cursor;
        } else {
            let at = usize::try_from(key.at).map_err(|_| Error::Invalid)?;
            bytes.splice(at..at, c.to_string().bytes());
            accepted.cursor = key.at + c.len_utf8() as u64;
        }
        self.after(&accepted, &bytes, nodes)?;
        Ok(())
    }

    pub fn difference(&self, bytes: &[u8]) -> Result<PairDecision, Error> {
        if bytes == self.text {
            return Ok(unchanged());
        }
        let old = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        let next =
            core::str::from_utf8(&self.text).map_err(|_| Error::Invalid)?;
        let mut from = bytes
            .iter()
            .zip(&self.text)
            .take_while(|(left, right)| left == right)
            .count();
        while !old.is_char_boundary(from) || !next.is_char_boundary(from) {
            from -= 1;
        }
        let mut suffix = bytes[from..]
            .iter()
            .rev()
            .zip(self.text[from..].iter().rev())
            .take_while(|(left, right)| left == right)
            .count();
        while !old.is_char_boundary(bytes.len() - suffix)
            || !next.is_char_boundary(self.text.len() - suffix)
        {
            suffix -= 1;
        }
        let end = self.text.len() - suffix;
        let text = &next[from..end];
        if text.len() > 65_536 {
            return Err(Error::NoSpace);
        }
        Ok(decision(
            from,
            bytes.len() - suffix - from,
            text.into(),
            self.cursor,
        ))
    }

    pub fn before(
        &mut self,
        key: &PairKey,
        bytes: &[u8],
    ) -> Result<PairDecision, Error> {
        let (text, at) = source(bytes, key.cursor)?;
        let c = scalar(key)?;
        if self.draft != Some(key.draft)
            || self.text != bytes
            || self.cursor != at
        {
            *self = Self::default();
        }
        self.draft = Some(key.draft);
        self.text = bytes.into();
        self.cursor = at;
        let index = self
            .owned
            .iter()
            .rposition(|p| p.at == at && p.text.starts_with(c));
        let Some(index) = index else { return Ok(unchanged()) };
        let pair = &mut self.owned[index];
        if !text[at..].starts_with(&pair.text) {
            self.owned.clear();
            return Ok(unchanged());
        }
        let width = c.len_utf8();
        if c == '\'' && pair.text == "'" && at == pair.open + 1 {
            self.promoted = Some(at + 1);
        } else {
            self.promoted = None;
        }
        pair.at += width;
        pair.text.drain(..width);
        if pair.text.is_empty() {
            self.owned.remove(index);
        }
        self.cursor = at + width;
        Ok(decision(at, 0, String::new(), self.cursor))
    }

    pub fn after(
        &mut self,
        key: &PairKey,
        bytes: &[u8],
        nodes: Option<&Nodes>,
    ) -> Result<PairDecision, Error> {
        let (text, at) = source(bytes, key.at)?;
        let (_, cursor) = source(bytes, key.cursor)?;
        let c = scalar(key)?;
        if self.draft == Some(key.draft)
            && self.text == bytes
            && self.cursor == cursor
        {
            let end = self.suffix_end(cursor);
            self.update_owned(text, at, cursor, nodes);
            return self.finish(bytes, cursor, end);
        }
        let mut expected = self.text.clone();
        if self.draft != Some(key.draft)
            || at != self.cursor
            || at > expected.len()
        {
            return Err(Error::Stale);
        }
        expected.splice(at..at, c.to_string().bytes());
        if expected != bytes || cursor != at + c.len_utf8() {
            self.owned.clear();
            return Err(Error::Stale);
        }
        let promote = self.promoted.take() == Some(at);
        self.shift(at, c.len_utf8().cast_signed());
        self.text = bytes.into();
        self.cursor = cursor;
        let end = self.suffix_end(cursor);
        self.update_owned(text, at, cursor, nodes);
        if let Some((suffix, kind)) = owed(text, at, c, nodes, promote) {
            self.add_suffix(at, cursor, suffix, kind)?;
        }
        self.finish(bytes, cursor, end)
    }

    fn finish(
        &self,
        bytes: &[u8],
        cursor: usize,
        end: usize,
    ) -> Result<PairDecision, Error> {
        let next_end = self.suffix_end(cursor);
        let next = &self.text[cursor..next_end];
        if &bytes[cursor..end] == next {
            return Ok(unchanged());
        }
        let suffix = core::str::from_utf8(next).map_err(|_| Error::Invalid)?;
        Ok(decision(cursor, end - cursor, suffix.into(), cursor))
    }

    fn suffix_end(&self, cursor: usize) -> usize {
        self.owned
            .iter()
            .map(|p| p.at + p.text.len())
            .max()
            .unwrap_or(cursor)
            .max(cursor)
    }

    fn add_suffix(
        &mut self,
        open: usize,
        cursor: usize,
        suffix: String,
        kind: Kind,
    ) -> Result<(), Error> {
        if self.owned.len() >= 64 {
            return Err(Error::NoSpace);
        }
        self.shift(cursor, suffix.len().cast_signed());
        self.text.splice(cursor..cursor, suffix.bytes());
        self.owned.push(Owned { open, at: cursor, text: suffix, kind });
        Ok(())
    }

    fn shift(&mut self, from: usize, delta: isize) {
        for pair in &mut self.owned {
            pair.at = shifted(pair.at, from, delta);
            pair.open = shifted(pair.open, from, delta);
        }
    }

    fn update_owned(
        &mut self,
        text: &str,
        at: usize,
        cursor: usize,
        nodes: Option<&Nodes>,
    ) {
        let Some(nodes) = nodes else { return };
        if comparison(nodes) {
            self.withdraw_angles(nodes, at, cursor);
        }
        let index = self.owned.iter().rposition(|p| p.at == cursor);
        let Some(index) = index else { return };
        let pair = &self.owned[index];
        if pair.kind != Kind::Tag || !pair.text.starts_with('>') {
            return;
        }
        let Some(name) = tag_name(nodes, text, pair.open) else { return };
        let suffix = format!("></{name}>");
        if suffix == pair.text || at <= pair.open {
            return;
        }
        let len = pair.text.len();
        self.text.splice(cursor..cursor + len, suffix.bytes());
        let delta = suffix.len().cast_signed() - len.cast_signed();
        self.shift(cursor + len, delta);
        self.owned[index].text = suffix;
    }

    fn withdraw_angles(&mut self, nodes: &Nodes, at: usize, cursor: usize) {
        while let Some(index) = self.owned.iter().rposition(|p| {
            p.kind == Kind::Angle(false)
                && p.open < at
                && p.at >= cursor
                && binary_contains(nodes, p.open)
        }) {
            let pair = self.owned.remove(index);
            let end = pair.at + pair.text.len();
            self.text.drain(pair.at..end);
            self.shift(end, -pair.text.len().cast_signed());
        }
    }
}

fn comparison(nodes: &Nodes) -> bool {
    nodes.items.iter().any(|n| n.kind == "binary_expression")
        && nodes.items.iter().any(|n| {
            matches!(
                n.kind.as_str(),
                "integer_literal"
                    | "float_literal"
                    | "boolean_literal"
                    | "string_literal"
                    | "char_literal"
                    | "call_expression"
                    | "field_expression"
            )
        })
}

fn tag_name<'a>(nodes: &Nodes, text: &'a str, open: usize) -> Option<&'a str> {
    let tag = nodes.items.iter().find(|n| {
        matches!(n.kind.as_str(), "start_tag" | "self_closing_tag")
            && n.at == open as u64
    })?;
    let name = tag.children.iter().find(|n| n.kind == "tag_name")?;
    let at = usize::try_from(name.at).ok()?;
    let len = usize::try_from(name.len).ok()?;
    text.get(at..at.checked_add(len)?)
}

fn has(symbols: &[String], name: &str) -> bool {
    symbols.iter().any(|symbol| symbol == name)
}

fn owed(
    text: &str,
    at: usize,
    c: char,
    nodes: Option<&Nodes>,
    promote: bool,
) -> Option<(String, Kind)> {
    let first = nodes.and_then(|n| n.items.first());
    if c == '<' {
        return angle(text, at, first, nodes);
    }
    if let Some(suffix) = markup_owed(text, first, nodes) {
        return Some((suffix, Kind::Tag));
    }
    if c == '\''
        && promote
        && first.is_some_and(|n| n.kind == "string_start" && n.len == 3)
    {
        return Some(("'''".into(), Kind::Plain));
    }
    let suffix = match c {
        '(' => ")",
        '[' => "]",
        '{' => "}",
        '"' => "\"",
        '\'' => "'",
        _ => return None,
    };
    if first.is_some_and(|n| {
        matches!(
            n.kind.as_str(),
            "string_content" | "string_end" | "comment" | "line_comment"
        )
    }) {
        return None;
    }
    Some((suffix.into(), Kind::Plain))
}

fn angle(
    text: &str,
    at: usize,
    first: Option<&Node>,
    nodes: Option<&Nodes>,
) -> Option<(String, Kind)> {
    let n = first?;
    if n.kind != "<" {
        return None;
    }
    if n.after.available && has(&n.after.symbols, "tag_name") {
        // shortcut: void closes persist until unmasked facts prove closure.
        return Some(("></>".into(), Kind::Tag));
    }
    let proven = n.before.available && has(&n.before.symbols, "type_arguments");
    let path = text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':');
    let rust_shape = nodes?.items.iter().any(|n| n.kind == "source_file");
    (proven || path && rust_shape).then(|| (">".into(), Kind::Angle(proven)))
}

const fn shifted(at: usize, from: usize, delta: isize) -> usize {
    if at >= from { at.saturating_add_signed(delta) } else { at }
}

fn markup_owed(
    text: &str,
    first: Option<&Node>,
    nodes: Option<&Nodes>,
) -> Option<String> {
    let first = first?;
    let nodes = nodes?;
    let tag = nodes.items.iter().find(|n| {
        matches!(n.kind.as_str(), "start_tag" | "self_closing_tag")
    })?;
    let name = tag_name(nodes, text, usize::try_from(tag.at).ok()?)?;
    let missing = tag
        .children
        .iter()
        .any(|n| n.missing && matches!(n.kind.as_str(), ">" | "/>"));
    if first.kind == "tag_name" && missing {
        return Some(format!("></{name}>"));
    }
    let closed = nodes.items.iter().any(|n| {
        matches!(
            n.kind.as_str(),
            "element" | "script_element" | "style_element"
        )
    });
    (first.kind == ">" && tag.kind == "start_tag" && !closed)
        .then(|| format!("</{name}>"))
}

fn binary_contains(nodes: &Nodes, at: usize) -> bool {
    nodes.items.iter().any(|n| {
        n.kind == "binary_expression"
            && n.at <= at as u64
            && (at as u64 - n.at) < n.len
    })
}
