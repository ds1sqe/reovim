//! Stateless pages over bounded, metadata-validated sorted name snapshots.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_fs_api::scan::Page;
use reovim_host::fs as host;
use reovim_kernel_interface::Error;

use super::{Fs, join, map};

const PAGE: usize = 256;
const VISITED: u64 = 65_536;
const FILES: u64 = 16_384;
const BYTES: u64 = 16 * 1024 * 1024;
const CACHE_ENTRIES: usize = 65_536;
const CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct Cache {
    dirs: BTreeMap<String, Listing>,
    entries: usize,
    bytes: usize,
}

struct Listing {
    stamp: reovim_host::Stat,
    names: Rc<Vec<String>>,
    bytes: usize,
}

impl Cache {
    pub fn clear(&mut self) {
        self.dirs.clear();
        self.entries = 0;
        self.bytes = 0;
    }

    fn evict_unborrowed(&mut self) {
        self.dirs.retain(|_, entry| Rc::strong_count(&entry.names) > 1);
        self.entries = self.dirs.values().map(|entry| entry.names.len()).sum();
        self.bytes = self.dirs.values().map(|entry| entry.bytes).sum();
    }

    fn forget(&mut self, path: &str) {
        if let Some(old) = self.dirs.remove(path) {
            self.entries -= old.names.len();
            self.bytes -= old.bytes;
        }
    }
}

struct Position {
    visited: u64,
    files: u64,
    bytes: u64,
    after: String,
}

struct Directory {
    prefix: String,
    names: Rc<Vec<String>>,
    next: usize,
}

type Stack = Vec<Directory>;

impl Fs {
    pub(super) fn scan_page(
        &self,
        root: &str,
        from: &str,
    ) -> Result<Page, Error> {
        page(self, root, position(from)?)
    }

    fn names(&self, path: &str) -> Result<Rc<Vec<String>>, Error> {
        let stamp = host::stat(path).map_err(map)?;
        self.listing(path, stamp)
    }

    fn listing(
        &self,
        path: &str,
        stamp: reovim_host::Stat,
    ) -> Result<Rc<Vec<String>>, Error> {
        if stamp.kind != reovim_host::Kind::Dir {
            return Err(Error::Invalid);
        }
        let cache = self.listings.borrow();
        if let Some(old) = cache.dirs.get(path).filter(|old| old.stamp == stamp)
        {
            return Ok(old.names.clone());
        }
        drop(cache);
        let mut names =
            host::names(path, CACHE_ENTRIES, CACHE_BYTES).map_err(|error| {
                match error {
                    host::NamesError::Host(error) => map(error),
                    host::NamesError::NoSpace => Error::NoSpace,
                }
            })?;
        names.sort_unstable();
        self.cache_names(path, stamp, names)
    }

    fn cache_names(
        &self,
        path: &str,
        stamp: reovim_host::Stat,
        names: Vec<String>,
    ) -> Result<Rc<Vec<String>>, Error> {
        let bytes = path.len()
            + core::mem::size_of::<Listing>()
            + names.capacity() * core::mem::size_of::<String>()
            + names.iter().map(String::capacity).sum::<usize>();
        if bytes > CACHE_BYTES {
            return Err(Error::NoSpace);
        }
        let mut cache = self.listings.borrow_mut();
        if cache
            .dirs
            .get(path)
            .is_some_and(|old| Rc::strong_count(&old.names) > 1)
        {
            return Err(Error::Stale);
        }
        cache.forget(path);
        if cache.entries + names.len() > CACHE_ENTRIES
            || cache.bytes + bytes > CACHE_BYTES
        {
            cache.evict_unborrowed();
        }
        if cache.entries + names.len() > CACHE_ENTRIES
            || cache.bytes + bytes > CACHE_BYTES
        {
            return Err(Error::NoSpace);
        }
        cache.entries += names.len();
        cache.bytes += bytes;
        let names = Rc::new(names);
        cache.dirs.insert(
            path.into(),
            Listing { stamp, names: names.clone(), bytes },
        );
        Ok(names)
    }

    fn resumed(&self, root: &str, after: &str) -> Result<Stack, Error> {
        let mut stack = Vec::new();
        let mut directory = Directory {
            prefix: String::new(),
            names: self.names(root)?,
            next: 0,
        };
        if after.is_empty() {
            return Ok(alloc::vec![directory]);
        }
        let _ = host::stat(&join(root, after)).map_err(anchor_error)?;
        let mut parts = after.split('/').peekable();
        while let Some(part) = parts.next() {
            directory.next = directory
                .names
                .binary_search_by(|name| name.as_str().cmp(part))
                .map_err(|_| Error::Stale)?
                + 1;
            directory = self.descended(
                root,
                directory,
                part,
                parts.peek().is_some(),
                &mut stack,
            )?;
        }
        stack.push(directory);
        Ok(stack)
    }

    fn descended(
        &self,
        root: &str,
        directory: Directory,
        part: &str,
        descend: bool,
        stack: &mut Stack,
    ) -> Result<Directory, Error> {
        if !descend {
            return Ok(directory);
        }
        let prefix = format!("{}{part}/", directory.prefix);
        stack.push(directory);
        let names = self.names(&join(root, prefix.trim_end_matches('/')))?;
        Ok(Directory { prefix, names, next: 0 })
    }

    fn scanned(
        &self,
        root: &str,
        prefix: &str,
        name: &str,
        position: &mut Position,
        stack: &mut Stack,
        paths: &mut Vec<String>,
    ) -> Result<(), Error> {
        position.visited += 1;
        if position.visited > VISITED {
            return Err(Error::NoSpace);
        }
        let path = format!("{prefix}{name}");
        if path.len() > 1024 {
            return Err(Error::NoSpace);
        }
        let absolute = join(root, &path);
        let Some(stamp) = host::metadata(&absolute).map_err(map)? else {
            return Ok(());
        };
        if stamp.kind == reovim_host::Kind::Dir {
            let names = self.listing(&absolute, stamp)?;
            stack.push(Directory {
                prefix: format!("{path}/"),
                names,
                next: 0,
            });
            return Ok(());
        }
        account(position, &path)?;
        paths.push(path);
        Ok(())
    }
}

fn page(fs: &Fs, root: &str, mut position: Position) -> Result<Page, Error> {
    let mut stack = fs.resumed(root, &position.after)?;
    let mut paths = Vec::new();
    while paths.len() < PAGE {
        let Some((prefix, name)) = next(&mut stack) else {
            return Ok(Page { paths, next: String::new() });
        };
        fs.scanned(
            root,
            &prefix,
            &name,
            &mut position,
            &mut stack,
            &mut paths,
        )?;
    }
    let next = format!(
        "{}\0{}\0{}\0{}",
        position.visited, position.files, position.bytes, position.after
    );
    Ok(Page { paths, next })
}

fn position(from: &str) -> Result<Position, Error> {
    if from.is_empty() {
        return Ok(Position {
            visited: 1,
            files: 0,
            bytes: 4,
            after: String::new(),
        });
    }
    if from.len() > 4096 {
        return Err(Error::Invalid);
    }
    let mut parts = from.splitn(4, '\0');
    let mut number = || {
        parts
            .next()
            .ok_or(Error::Invalid)?
            .parse::<u64>()
            .map_err(|_| Error::Invalid)
    };
    let (visited, files, bytes) = (number()?, number()?, number()?);
    let after = parts.next().ok_or(Error::Invalid)?;
    if visited > VISITED
        || files > FILES
        || !(4..=BYTES).contains(&bytes)
        || files > visited
        || after.len() > 1024
        || !relative(after)
    {
        return Err(Error::Invalid);
    }
    Ok(Position { visited, files, bytes, after: after.into() })
}

fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..") && !part.contains('\0')
        })
}

fn next(stack: &mut Stack) -> Option<(String, String)> {
    loop {
        let directory = stack.last_mut()?;
        let Some(name) = directory.names.get(directory.next) else {
            stack.pop();
            continue;
        };
        directory.next += 1;
        return Some((directory.prefix.clone(), name.clone()));
    }
}

fn account(position: &mut Position, path: &str) -> Result<(), Error> {
    position.files += 1;
    position.bytes += 16 + path.len() as u64;
    if position.files > FILES || position.bytes > BYTES {
        return Err(Error::NoSpace);
    }
    position.after = path.into();
    Ok(())
}

const fn anchor_error(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::NotFound => Error::Stale,
        error => map(error),
    }
}
