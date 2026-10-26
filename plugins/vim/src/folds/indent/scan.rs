//! Bounded byte classification; unchanged source lines are never scanned.

use super::index::Line;
use alloc::{string::String, vec::Vec};

#[derive(Clone, Debug)]
pub(super) struct Settings {
    pub tabstop: usize,
    pub shiftwidth: usize,
    pub ignore: String,
}

#[derive(Clone, Debug, Default)]
struct Head {
    len: usize,
    indent: usize,
    columns: usize,
    raw: Option<u8>,
    body: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Scan {
    pub at: usize,
    pub end: usize,
    pub lines: Vec<Line>,
    head: Head,
}

impl Scan {
    pub fn new(from: usize, to: usize) -> Self {
        Self { at: from, end: to, lines: Vec::new(), head: Head::default() }
    }

    pub fn step(&mut self, text: &str, settings: &Settings, limit: usize) {
        scan(self, text, settings, limit);
    }

    pub fn finish(&mut self, empty: bool) {
        if self.head.len > 0 || empty && self.lines.is_empty() {
            self.push();
        }
    }

    fn push(&mut self) {
        let head = core::mem::take(&mut self.head);
        self.lines.push(Line {
            len: head.len,
            indent: head.indent,
            raw: head.raw,
            level: head.raw.unwrap_or(0),
        });
    }
}

fn scan(scan: &mut Scan, text: &str, settings: &Settings, limit: usize) {
    let end = scan.at.saturating_add(limit).min(scan.end);
    while scan.at < end {
        let at = scan.at;
        scan.at += 1;
        if consume(&mut scan.head, text, at, settings) {
            scan.push();
            break;
        }
    }
}

fn consume(
    head: &mut Head,
    text: &str,
    at: usize,
    settings: &Settings,
) -> bool {
    let byte = text.as_bytes()[at];
    head.len += 1;
    if byte == b'\n' {
        return true;
    }
    if head.body {
        return false;
    }
    match byte {
        b' ' => {
            head.columns = (head.columns + 1).min(20 * settings.shiftwidth);
            head.indent += 1;
        }
        b'\t' => {
            head.columns = (head.columns + settings.tabstop
                - head.columns % settings.tabstop)
                .min(20 * settings.shiftwidth);
            head.indent += 1;
        }
        b'\r' if text.as_bytes().get(at + 1) == Some(&b'\n') => (),
        _ => {
            head.body = true;
            let first = text[at..].chars().next().expect("source byte");
            head.raw = (!settings.ignore.contains(first)).then_some(
                u8::try_from((head.columns / settings.shiftwidth).min(20))
                    .expect("bounded indentation depth"),
            );
        }
    }
    false
}
