//! A bounded stream scan of an immutable result, outside frame queries.

use alloc::{string::String, vec::Vec};
use reovim_kernel_interface::{Calls, Error, Handle};
use reovim_sdk::ops;

pub struct Preview {
    pub handle: Handle,
    offset: u64,
    target: usize,
    hunk: usize,
    prefix: Vec<u8>,
    text: Vec<u8>,
    taking: bool,
    started: bool,
}

impl Preview {
    pub const fn new(handle: Handle, target: usize) -> Self {
        Self {
            handle,
            target,
            offset: 0,
            hunk: 0,
            prefix: Vec::new(),
            text: Vec::new(),
            taking: false,
            started: false,
        }
    }

    pub fn step(&mut self, ctx: &dyn Calls) -> Result<Option<String>, Error> {
        let bytes = ops::read(ctx, self.handle, self.offset, 16384)?;
        self.offset += bytes.len() as u64;
        let done = self.consume(&bytes)? || bytes.is_empty();
        if done {
            return display(&self.text, 4096).map(Some);
        }
        Ok(None)
    }

    fn consume(&mut self, bytes: &[u8]) -> Result<bool, Error> {
        consume(self, bytes)
    }

    fn byte(&mut self, byte: u8) -> Result<bool, Error> {
        if self.prefix.len() < 3 {
            return self.prefix_byte(byte);
        }
        if self.taking {
            self.text.push(byte);
        }
        if byte == b'\n' {
            self.prefix.clear();
        }
        self.bounded()?;
        Ok(false)
    }

    fn prefix_byte(&mut self, byte: u8) -> Result<bool, Error> {
        self.prefix.push(byte);
        if self.prefix == b"@@ " {
            return Ok(self.heading());
        }
        if self.taking && (self.prefix.len() == 3 || byte == b'\n') {
            self.text.extend_from_slice(&self.prefix);
        }
        if byte == b'\n' {
            self.prefix.clear();
        }
        self.bounded()?;
        Ok(false)
    }

    const fn bounded(&self) -> Result<(), Error> {
        if self.text.len() > 4096 {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn heading(&mut self) -> bool {
        if self.taking {
            return true;
        }
        if self.started {
            self.hunk += 1;
        }
        self.started = true;
        self.taking = self.hunk == self.target;
        if self.taking {
            self.text.extend_from_slice(&self.prefix);
        }
        false
    }
}

fn consume(preview: &mut Preview, bytes: &[u8]) -> Result<bool, Error> {
    for &byte in bytes {
        if preview.byte(byte)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn display(mut bytes: &[u8], limit: usize) -> Result<String, Error> {
    let mut out = String::new();
    while !bytes.is_empty() {
        match core::str::from_utf8(bytes) {
            Ok(text) => {
                shown(&mut out, text, limit)?;
                break;
            }
            Err(error) => bytes = invalid(&mut out, bytes, error, limit)?,
        }
    }
    Ok(out)
}

fn invalid<'a>(
    out: &mut String,
    bytes: &'a [u8],
    error: core::str::Utf8Error,
    limit: usize,
) -> Result<&'a [u8], Error> {
    use core::fmt::Write as _;
    let at = error.valid_up_to();
    let text =
        core::str::from_utf8(&bytes[..at]).map_err(|_| Error::Invalid)?;
    shown(out, text, limit)?;
    let end = at + error.error_len().unwrap_or(bytes.len() - at);
    for byte in &bytes[at..end] {
        write!(out, "\\x{byte:02x}").map_err(|_| Error::NoSpace)?;
    }
    if out.len() > limit {
        return Err(Error::NoSpace);
    }
    Ok(&bytes[end..])
}

fn shown(out: &mut String, text: &str, limit: usize) -> Result<(), Error> {
    use core::fmt::Write as _;
    for ch in text.chars() {
        if ch == '\r' {
            out.push_str("\\r");
        } else if ch.is_control() && !matches!(ch, '\n' | '\t') {
            write!(out, "\\u{{{:x}}}", u32::from(ch))
                .map_err(|_| Error::NoSpace)?;
        } else {
            out.push(ch);
        }
        if out.len() > limit {
            return Err(Error::NoSpace);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_escapes_controls_and_invalid_bytes_without_losing_unicode() {
        assert_eq!(
            display("é\r\n\x1b".as_bytes(), 4096).unwrap(),
            "é\\r\n\\u{1b}"
        );
        assert_eq!(display(b"bad\xff", 4096).unwrap(), "bad\\xff");
        assert_eq!(display(&[b'\r'; 4096], 4096), Err(Error::NoSpace));
    }

    #[test]
    fn split_headers_and_payload_that_contains_at_signs_keep_the_selected_hunk()
    {
        let bytes = concat!(
            "hunks ready\ndiff --git a/f b/f\n@@ -1 +1 @@\n-a\n+b\n",
            "@@ -3 +3 @@\n-@@ payload\n+c\n",
        )
        .as_bytes();
        let mut preview = Preview::new(Handle(0), 1);
        for byte in bytes {
            assert!(!preview.consume(&[*byte]).unwrap());
        }
        assert_eq!(preview.text, b"@@ -3 +3 @@\n-@@ payload\n+c\n");
    }
}
