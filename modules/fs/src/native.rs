//! Native pathname translation stays with the filesystem grant owner.
use super::{Fs, fs_native, join, map};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_fs_api::above;
use reovim_host::fs as host;
use reovim_kernel_interface::{Calls, Error, Rd};

impl fs_native::Api for Fs {
    fn lookup(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: String,
    ) -> Result<Rd, Error> {
        let (base, directory) = self.path(rd)?;
        if base != self.root || !directory {
            return Err(Error::Denied);
        }
        self.below(ctx, &normalized(&path)?)?.ok_or(Error::Denied)
    }
}

impl above::Api for Fs {
    fn above(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        let (path, _) = self.path(rd)?;
        self.below(ctx, &climbed(&path)?)?.ok_or(Error::Invalid)
    }
}

impl Fs {
    /// What `path`, which has no `..`, names below the root, or `None`
    /// where it is outside.
    fn below(&self, ctx: &dyn Calls, path: &str) -> Result<Option<Rd>, Error> {
        let (root, path) = (parts(&self.root), parts(path));
        let suffix = path
            .strip_prefix(root.as_slice())
            .or_else(|| after(&self.root, &path));
        let Some(suffix) = suffix else { return Ok(None) };
        let mut at = self.known(&self.root).ok_or(Error::Gone)?;
        for name in suffix {
            at = self.child(ctx, at, name)?;
        }
        Ok(Some(at))
    }
}

/// The names of `path` after the first directory that is the root under
/// another spelling: either of them may lead through a link.
fn after<'a, 'b>(root: &str, path: &'a [&'b str]) -> Option<&'a [&'b str]> {
    let root = host::stat(root).ok()?.identity;
    let is_root = |n: &usize| {
        let above = format!("/{}", path[..*n].join("/"));
        host::stat(&above).is_ok_and(|stat| stat.identity == root)
    };
    (0..=path.len()).find(is_root).map(|n| &path[n..])
}

fn parts(path: &str) -> Vec<&str> {
    path.split('/').filter(|name| !name.is_empty()).collect()
}

/// `path` without `.` and `..`, each of these as the system finds it.
fn normalized(path: &str) -> Result<String, Error> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err(Error::Invalid);
    }
    let mut at = String::from("/");
    for name in path.split('/') {
        at = match name {
            "" | "." => at,
            ".." => climbed(&at)?,
            name => join(&at, name),
        };
    }
    Ok(at)
}

/// The directory the system finds at the `..` of `path`. Above a link it
/// goes by its resolved name; any other keeps the name it was reached by.
fn climbed(path: &str) -> Result<String, Error> {
    let dots = join(path, "..");
    // `Io` is a file in the directory's place, or a loop of links.
    let above = host::stat(&dots).map_err(|error| match error {
        reovim_host::Error::NotFound | reovim_host::Error::Io => Error::Gone,
        error => map(error),
    })?;
    let cut = path.trim_end_matches('/').rfind('/').unwrap_or_default();
    let named = if cut == 0 { "/" } else { &path[..cut] };
    if host::stat(named).is_ok_and(|stat| stat.identity == above.identity) {
        return Ok(named.into());
    }
    host::resolved(&dots).map_err(map)
}
