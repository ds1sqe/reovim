//! `:w >> NAME`: the lines behind what the file has already.

use alloc::{format, string::String, vec::Vec};

use reovim_kernel_interface::wire::MAX_FRAME_BYTES;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{
    ops,
    store::{admission, version},
};
use reovim_text_api::{SOURCE_READ_ONLY, text};

use super::{
    Content, Destination, E32, E212, Editor, file_error, rooted, starting,
};
use crate::source_names::Named;

/// The file is read and written whole, so a larger one is refused.
const LARGEST: usize = 64 << 20;
/// What one message to the server has room for, with its own few words.
/// More goes in parts.
const MESSAGE: usize = MAX_FRAME_BYTES - 4096;
const CHUNK: u32 = 65_536;

/// What `rd` has, and nothing where no file is there.
fn held(ctx: &dyn Calls, rd: Rd) -> Result<Option<Vec<u8>>, Error> {
    let h = match ctx.open(rd, Rights::READ) {
        Err(Error::Gone) => return Ok(None),
        opened => opened?,
    };
    let mut bytes = Vec::new();
    let end = loop {
        match ops::read(ctx, h, bytes.len() as u64, CHUNK) {
            Ok(chunk) if chunk.is_empty() => break Ok(()),
            Ok(chunk) => bytes.extend(chunk),
            Err(error) => break Err(error),
        }
        if bytes.len() > LARGEST {
            break Err(Error::NoSpace);
        }
    };
    let _ = ops::close(ctx, h);
    match end {
        Err(Error::Gone) => Ok(None),
        end => end.map(|()| Some(bytes)),
    }
}

/// The version of the file, and whether only a `!` may change it.
fn captured(mut ctx: &dyn Calls, rd: Rd) -> Result<(u64, bool), Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let found = version::Call(&mut ctx, h).capture().and_then(|version| {
        let state = admission::Call(&mut ctx, h).check(version)?;
        Ok((version, state.read_only))
    });
    let _ = ops::close(ctx, h);
    found
}

/// A file that changed after it was read keeps its bytes.
pub(super) fn changed(named: &Named) -> String {
    let name = named.relative.as_deref().unwrap_or("The file");
    format!("{E212}: {name} changed meanwhile, give the command again")
}

impl Editor {
    /// Put `lines`, or the whole text, behind what the file `typed` has,
    /// or the draft's own file. This is no save of the draft: its name
    /// and its changes stay as they are. Only `bang` makes a new file.
    pub(crate) fn append(
        &self,
        ctx: &dyn Calls,
        lines: Option<(usize, usize)>,
        typed: &str,
        bang: bool,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        let shows_text =
            ops::info(ctx, stay.draft)?.apis.contains(&text::hash());
        if self.mounted_file(stay.draft).is_some() || !shows_text {
            self.fails(&format!("{E212}: >> takes lines of text only"));
            return Ok(());
        }
        if self.save_unfinished() || self.tells_torn(ctx)? {
            return Ok(());
        }
        let Some((name, dest)) = self.appended_to(ctx, typed)? else {
            return Ok(());
        };
        let text = self.lines_or_all(lines);
        let started = match dest {
            Destination::Existing(rd) => {
                self.start_behind(ctx, (rd, &name), bang, text)
            }
            Destination::Missing(_) if !bang => {
                self.no_such_file(ctx, &name);
                return Ok(());
            }
            Destination::Missing(_) => self.copy_bytes(ctx, &name, dest, text),
        };
        if started? && let Some(write) = self.writing.borrow_mut().as_mut() {
            write.appends = true;
            // What the file had stays in it, an edit elsewhere too.
            write.others = super::Others::None;
        }
        Ok(())
    }

    fn lines_or_all(&self, lines: Option<(usize, usize)>) -> Vec<u8> {
        let vim = self.vim.borrow();
        if lines.is_none() && vim.text().is_empty() {
            return Vec::new();
        }
        vim.text_of(lines.unwrap_or_else(|| (0, vim.line_count() - 1)))
    }

    /// The name to show and the file there. An empty `typed` is the
    /// draft's own.
    fn appended_to(
        &self,
        ctx: &dyn Calls,
        typed: &str,
    ) -> Result<Option<(String, Destination)>, Error> {
        let stay = self.stay()?;
        let source = self.vim.borrow().source();
        let name = match (typed, source) {
            ("", Some(rd)) => {
                let name = self.path_name(ctx, rd);
                return Ok(Some((name, Destination::Existing(rd))));
            }
            ("", None) => stay.name.as_deref().map(rooted),
            _ => match self.written_here(ctx, typed) {
                Some(name) => Some(name),
                None => return Ok(None),
            },
        };
        let Some(name) = name else {
            self.fails(E32);
            return Ok(None);
        };
        // Its own file is the same one when it is not there any more.
        if let Some(rd) = source
            && self.at(ctx, &name) == source
        {
            return Ok(Some((name, Destination::Existing(rd))));
        }
        let dest = self.admitted(ctx, stay.draft, &name, true);
        Ok(dest.map(|dest| (name, dest)))
    }

    /// A server that says nothing has not looked for the file.
    fn no_such_file(&self, ctx: &dyn Calls, name: &str) {
        if self.unanswered(ctx) {
            self.fails(&format!("{E212}: {:?}", Error::Busy));
            return;
        }
        self.fails(&format!("{E212}: no file \"{name}\" (add ! to make it)"));
    }

    fn start_behind(
        &self,
        ctx: &dyn Calls,
        (rd, name): (Rd, &str),
        bang: bool,
        text: Vec<u8>,
    ) -> Result<bool, Error> {
        let own = Some(rd) == self.vim.borrow().source();
        // Asked first: a change that comes later is another version.
        let read = match captured(ctx, rd) {
            // The Buffer guards its own file, whatever that is.
            Err(Error::Unsupported) if own => Ok((0, false)),
            found => found,
        };
        let read = read
            .and_then(|(version, kept)| Ok((version, kept, held(ctx, rd)?)));
        let (version, kept, bytes) = match read {
            Ok(read) => read,
            Err(Error::NoSpace) => {
                self.fails(&format!("{E212}: {name} is over 64 MiB"));
                return Ok(false);
            }
            Err(error) => {
                self.fails(&format!("{E212}: {error:?}"));
                return Ok(false);
            }
        };
        if bytes.is_none() && !bang {
            self.no_such_file(ctx, name);
            return Ok(false);
        }
        if kept && !bang {
            let named = self.named(ctx, Some(rd), Content::Bytes(rd));
            self.fails(&file_error(&named, SOURCE_READ_ONLY));
            return Ok(false);
        }
        let mut bytes = bytes.unwrap_or_default();
        bytes.extend(text);
        let large = bytes.len() > MESSAGE;
        if large && own {
            self.fails(&format!(
                "{E212}: {name} would be over 16 MiB, \
                 and :w >> to the own file ends there"
            ));
            return Ok(false);
        }
        if large {
            let over = (Destination::Existing(rd), Some(version));
            return self.copy_over(ctx, name, over, bytes);
        }
        if own {
            return self.start_bytes(ctx, rd, bytes);
        }
        let start = starting::whole(rd, Some(version), bytes);
        self.begin(ctx, start, Content::Bytes(rd), None, None)
    }
}
