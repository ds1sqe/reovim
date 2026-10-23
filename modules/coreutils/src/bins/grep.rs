//! Select matching lines from a byte value with the Vim pattern dialect.
//!
//! Invalid UTF-8, invalid patterns and exhausted budgets are typed errors.
//! `cat` supplies file bytes; the language supplies pipeline application.

use alloc::string::String;
use core::fmt::Write as _;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_pattern::Pattern;

use crate::Coreutils;

reovim_sdk::declare! {
    pub use crate::values::TextResult;
    api grep ver 1 {
        1 value(request: Request) -> TextResult: READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { pattern: utf8(1024), input: [u8; 1_048_576] }
}

pub(crate) use grep::{decl, dispatch};

impl grep::Api for Coreutils {
    fn value(
        &self,
        _: &dyn Calls,
        _: Rd,
        request: grep::Request,
    ) -> Result<grep::TextResult, Error> {
        use grep::TextResult;
        let Ok(text) = core::str::from_utf8(&request.args.input) else {
            return Ok(TextResult::Err("grep: invalid UTF-8 input".into()));
        };
        let Some(pattern) = Pattern::parse(&request.args.pattern, false, false)
        else {
            return Ok(TextResult::Err("grep: invalid pattern".into()));
        };
        Ok(matched_text(&pattern, text, "").map_or_else(
            |_| TextResult::Err("grep: pattern budget exhausted".into()),
            TextResult::Ok,
        ))
    }
}

fn matched_text(
    pattern: &Pattern,
    text: &str,
    prefix: &str,
) -> Result<String, Error> {
    let mut out = String::new();
    for line in text.split_terminator('\n') {
        // A line the matcher will not spend what the pattern costs on
        // is no answer, so the run says so rather than passing the
        // line by as one with nothing in it.
        let found = pattern.find(line, 0).map_err(|_| Error::Invalid)?;
        if found.is_some() {
            let _ = writeln!(out, "{prefix}{line}");
        }
    }
    Ok(out)
}
