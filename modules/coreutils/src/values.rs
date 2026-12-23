//! Semantic command values; rendering reads the running surface anew.

use alloc::vec::Vec;

use reovim_fs_api::climb::{climbed, parent_in_tree};
use reovim_kernel_interface::{Calls, Error, Flags, Hash, Info, Rd};
use reovim_sdk::{cell, env, ops, walk::ROOT};

reovim_sdk::declare! {
    api values ver 2 {}
    record Entry {
        rd: u64, name: utf8(256), readable: bool, writable: bool,
        container: bool,
        ctime: u64, mtime: u64, atime: u64, apis: [u64; 256],
        group: u64
    }
    record Listing {
        entries: [Entry; 4096], targets: [utf8(256); 64],
        long: bool, all: bool
    }
    record Info { entry: Entry }
    record Node { entry: Entry, parent: u64, refused: utf8(16) }
    record Tree { head: utf8(256), nodes: [Node; 4096], stopped: u64 }
}

pub use values::{Entry, Listing};

pub fn surface(ctx: &dyn Calls, path: &str) -> Result<Rd, Error> {
    cell::resolve(ctx, ROOT, path)
}

pub fn cwd(ctx: &dyn Calls, surface: Rd) -> Result<Rd, Error> {
    let path = env::get(ctx, surface, "cwd")?.unwrap_or_else(|| "/".into());
    cell::resolve(ctx, ROOT, &path)
}

/// What a typed `path` names; its `..` as in a shell.
pub fn target(ctx: &dyn Calls, cwd: Rd, path: &str) -> Result<Rd, Error> {
    let (from, rest) = climbed(ctx, cwd, path, parent_in_tree)?;
    cell::resolve(ctx, from, rest)
}

pub fn color(ctx: &dyn Calls, surface: Rd) -> Result<bool, Error> {
    Ok(env::get(ctx, surface, "color")?
        .is_some_and(|value| matches!(value.as_str(), "true" | "1")))
}

pub fn entry(entry: crate::format::Entry, group: u64) -> Entry {
    let info = entry.info;
    Entry {
        rd: entry.rd.0,
        name: entry.name,
        readable: info.flags.contains(Flags::READ),
        writable: info.flags.contains(Flags::WRITE),
        container: info.flags.contains(Flags::CONTAINER),
        ctime: info.ctime,
        mtime: info.mtime,
        atime: info.atime,
        apis: info.apis.into_iter().map(|hash| hash.0).collect(),
        group,
    }
}

pub fn restored(entry: &Entry) -> crate::format::Entry {
    crate::format::Entry {
        rd: Rd(entry.rd),
        name: entry.name.clone(),
        info: Info {
            name: Some(entry.name.clone()),
            flags: shape(entry),
            ctime: entry.ctime,
            mtime: entry.mtime,
            atime: entry.atime,
            apis: entry.apis.iter().map(|hash| Hash(*hash)).collect(),
        },
    }
}

pub fn entries(
    ctx: &dyn Calls,
    rd: Rd,
    group: u64,
) -> Result<Vec<Entry>, Error> {
    let info = ops::info(ctx, rd)?;
    let entries = if info.flags.contains(Flags::CONTAINER) {
        crate::format::entries(ctx, rd)?
    } else {
        alloc::vec![crate::format::Entry {
            name: crate::format::named(rd, &info),
            rd,
            info,
        }]
    };
    Ok(entries.into_iter().map(|item| entry(item, group)).collect())
}

pub fn screen(ctx: &dyn Calls, surface: Rd) -> Result<u64, Error> {
    let value = env::get(ctx, surface, "screen")?.unwrap_or_default();
    if value.is_empty() {
        return Ok(0);
    }
    value.parse().map_err(|_| Error::Invalid)
}

const fn shape(entry: &Entry) -> Flags {
    let mut flags = Flags::empty();
    if entry.readable {
        flags = flags.union(Flags::READ);
    }
    if entry.writable {
        flags = flags.union(Flags::WRITE);
    }
    if entry.container {
        flags = flags.union(Flags::CONTAINER);
    }
    flags
}

/// A text command's success or its own refusal message.
///
/// ```
/// use reovim_module_coreutils::bins::grep::grep::TextResult;
/// let answer = TextResult::Err("invalid UTF-8".into());
/// assert!(matches!(answer, TextResult::Err(text) if text == "invalid UTF-8"));
/// ```
#[derive(Debug)]
pub enum TextResult {
    /// Successful text.
    Ok(alloc::string::String),
    /// The command's refusal, kept separate from a host Fault.
    Err(alloc::string::String),
}

impl reovim_sdk::Typed for TextResult {
    fn ty() -> reovim_kernel_interface::Ty {
        use reovim_kernel_interface::{Field, Ty};
        Ty::Choice(
            "Result".into(),
            alloc::vec![
                Field { name: "Ok".into(), ty: Ty::Utf8(1_048_576) },
                Field { name: "Err".into(), ty: Ty::Utf8(4096) },
            ],
        )
    }
}

impl reovim_sdk::Encode for TextResult {
    fn encode(&self, out: &mut Vec<u8>) {
        let (tag, text) = match self {
            Self::Ok(text) => (0, text),
            Self::Err(text) => (1, text),
        };
        out.push(tag);
        reovim_sdk::Encode::encode(text, out);
    }
}

impl reovim_sdk::Decode for TextResult {
    fn decode(reader: &mut reovim_sdk::Reader<'_>) -> Option<Self> {
        let tag = reader.u8()?;
        let text = reovim_sdk::Decode::decode(reader)?;
        match tag {
            0 => Some(Self::Ok(text)),
            1 => Some(Self::Err(text)),
            _ => None,
        }
    }
}
