use alloc::{format, string::String};
use core::fmt::Write as _;

use reovim_client_api::diagnostics::Snapshot;

pub fn escaped(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        append(&mut out, ch);
    }
    out
}

fn append(out: &mut String, ch: char) {
    match ch {
        '\\' => out.push_str("\\\\"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        ch if ch.is_control() => {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(ch));
        }
        _ => out.push(ch),
    }
}

pub fn rendered(path: &str, text: &str, snapshot: &Snapshot) -> String {
    let mut out = format!("version: {}\n", snapshot.version);
    for record in &snapshot.records {
        let at = usize::try_from(record.from).unwrap_or(text.len());
        let before = &text[..at];
        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
        let col = before.rfind('\n').map_or(at + 1, |i| at - i);
        let code = record
            .code
            .first()
            .map_or_else(String::new, |code| format!("[{}]", escaped(code)));
        let _ = writeln!(
            out,
            "{}:{line}:{col}: {}{code}: {}",
            escaped(path),
            severity(record.severity),
            escaped(&record.message),
        );
    }
    out
}

const fn severity(value: u8) -> &'static str {
    match value {
        1 => "error",
        2 => "warning",
        3 => "information",
        _ => "hint",
    }
}
