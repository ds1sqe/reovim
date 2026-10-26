//! Stateless pages over bounded, metadata-validated sorted name snapshots.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_fs_api::scan::Page;
use reovim_host::fs as host;
use reovim_kernel_interface::Error;

use super::ignoring::{self, Scope};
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

#[derive(Clone)]
struct Position {
    visited: u64,
    files: u64,
    bytes: u64,
    rules: usize,
    rule_bytes: usize,
    after: String,
    entered: bool,
}

struct Directory {
    prefix: String,
    names: Rc<Vec<String>>,
    next: usize,
    scope: Scope,
}

struct Walk<'a> {
    root: &'a str,
    position: Position,
    inherited: Vec<Scope>,
    stack: Vec<Directory>,
    paths: Vec<String>,
    inspected: usize,
    work: usize,
    work_exhausted: bool,
}

impl Fs {
    pub(super) fn scan_page(
        &self,
        root: &str,
        from: &str,
    ) -> Result<Page, Error> {
        page(self, Walk::new(self, root, position(from)?)?)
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
}

impl<'a> Walk<'a> {
    fn new(fs: &Fs, root: &'a str, position: Position) -> Result<Self, Error> {
        let first = position.after.is_empty();
        let mut walk = Self {
            root,
            position,
            inherited: Vec::new(),
            stack: Vec::new(),
            paths: Vec::new(),
            inspected: 0,
            work: ignoring::MATCH_WORK,
            work_exhausted: false,
        };
        if root.split('/').any(|part| part == ".git") {
            return Ok(walk);
        }
        walk.anchor()?;
        walk.inherit(fs, first)?;
        walk.resume(fs, first)?;
        Ok(walk)
    }

    fn absolute(&self, relative: &str) -> String {
        if relative.is_empty() {
            self.root.into()
        } else {
            join(self.root, relative.trim_end_matches('/'))
        }
    }

    fn anchor(&self) -> Result<(), Error> {
        if self.position.after.is_empty() {
            return Ok(());
        }
        let absolute = self.absolute(&self.position.after);
        let stamp = host::metadata(&absolute).map_err(anchor_error)?;
        if self.position.entered
            && !stamp.is_some_and(|s| s.kind == reovim_host::Kind::Dir)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn inherit(&mut self, fs: &Fs, first: bool) -> Result<(), Error> {
        let base = fs.root.trim_end_matches('/');
        let target = self.root.trim_end_matches('/');
        if base == target {
            return Ok(());
        }
        let prefix = format!("{base}/");
        let relative = target.strip_prefix(&prefix).ok_or(Error::Invalid)?;
        let mut directory = fs.root.clone();
        for part in relative.split('/') {
            let scope = fs.ignore_scope(&directory)?;
            self.scope_weight(&scope, first)?;
            self.inherited.push(scope);
            directory = join(&directory, part);
        }
        Ok(())
    }

    fn scope_weight(
        &mut self,
        scope: &Scope,
        charge: bool,
    ) -> Result<(), Error> {
        let (rules, bytes) = scope.weight();
        if charge {
            self.position.rules += rules;
            self.position.rule_bytes += bytes;
        }
        if self.position.rules > ignoring::RULES
            || self.position.rule_bytes > ignoring::RULE_BYTES
        {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn directory(
        &mut self,
        fs: &Fs,
        prefix: String,
        charge: bool,
    ) -> Result<Directory, Error> {
        let absolute = self.absolute(&prefix);
        let names = fs.names(&absolute)?;
        let scope = fs.ignore_scope(&absolute)?;
        self.scope_weight(&scope, charge)?;
        Ok(Directory { prefix, names, next: 0, scope })
    }

    fn resume(&mut self, fs: &Fs, first: bool) -> Result<(), Error> {
        let mut directory = self.directory(fs, String::new(), first)?;
        if first {
            self.stack.push(directory);
            return Ok(());
        }
        let after = self.position.after.clone();
        let mut parts = after.split('/').peekable();
        let mut rebuilding = true;
        while let Some(part) = parts.next().filter(|_| rebuilding) {
            directory.next = directory
                .names
                .binary_search_by(|name| name.as_str().cmp(part))
                .map_err(|_| Error::Stale)?
                + 1;
            let descend = parts.peek().is_some() || self.position.entered;
            (directory, rebuilding) =
                self.resumed_directory(fs, directory, part, descend)?;
        }
        self.stack.push(directory);
        Ok(())
    }

    fn resumed_directory(
        &mut self,
        fs: &Fs,
        directory: Directory,
        part: &str,
        descend: bool,
    ) -> Result<(Directory, bool), Error> {
        if !descend {
            return Ok((directory, true));
        }
        let prefix = format!("{}{part}/", directory.prefix);
        self.stack.push(directory);
        if self.ignored(&self.absolute(&prefix), true)? {
            let parent = self.stack.pop().ok_or(Error::Invalid)?;
            return Ok((parent, false));
        }
        Ok((self.directory(fs, prefix, false)?, true))
    }

    fn scanned(
        &mut self,
        fs: &Fs,
        prefix: &str,
        name: &str,
    ) -> Result<(), Error> {
        self.inspected += 1;
        self.position.visited += 1;
        if self.position.visited > VISITED {
            return Err(Error::NoSpace);
        }
        let path = format!("{prefix}{name}");
        if path.len() > 1024 {
            return Err(Error::NoSpace);
        }
        self.position.after.clone_from(&path);
        self.position.entered = false;
        if name == ".git" {
            return Ok(());
        }
        let absolute = self.absolute(&path);
        let Some(stamp) = host::metadata(&absolute).map_err(map)? else {
            return Ok(());
        };
        let directory = stamp.kind == reovim_host::Kind::Dir;
        if self.ignored(&absolute, directory)? {
            return Ok(());
        }
        if directory {
            let directory = self.directory(fs, format!("{path}/"), true)?;
            self.stack.push(directory);
            self.position.entered = true;
            return Ok(());
        }
        account(&mut self.position, &path)?;
        self.paths.push(path);
        Ok(())
    }

    fn ignored(
        &mut self,
        absolute: &str,
        directory: bool,
    ) -> Result<bool, Error> {
        let scopes =
            self.inherited.iter().chain(self.stack.iter().map(|d| &d.scope));
        let mut git = None;
        let mut ignore = None;
        for scope in scopes {
            let matched =
                scope.matched(absolute, directory, false, &mut self.work);
            self.work_exhausted |= matched == Err(Error::NoSpace);
            git = matched?.or(git);
            let matched =
                scope.matched(absolute, directory, true, &mut self.work);
            self.work_exhausted |= matched == Err(Error::NoSpace);
            ignore = matched?.or(ignore);
        }
        Ok(ignore.or(git).unwrap_or(false))
    }
}

fn position(from: &str) -> Result<Position, Error> {
    if from.is_empty() {
        return Ok(Position {
            visited: 1,
            files: 0,
            bytes: 4,
            rules: 0,
            rule_bytes: 0,
            after: String::new(),
            entered: false,
        });
    }
    if from.len() > 4096 {
        return Err(Error::Invalid);
    }
    let mut parts = from.splitn(8, '\0');
    if parts.next() != Some("v2") {
        return Err(Error::Invalid);
    }
    let mut number = || {
        parts
            .next()
            .ok_or(Error::Invalid)?
            .parse::<u64>()
            .map_err(|_| Error::Invalid)
    };
    let (visited, files, bytes) = (number()?, number()?, number()?);
    let rules = usize::try_from(number()?).map_err(|_| Error::Invalid)?;
    let rule_bytes = usize::try_from(number()?).map_err(|_| Error::Invalid)?;
    let entered = match number()? {
        0 => false,
        1 => true,
        _ => return Err(Error::Invalid),
    };
    let after = parts.next().ok_or(Error::Invalid)?;
    if visited > VISITED
        || files > FILES
        || !(4..=BYTES).contains(&bytes)
        || files > visited
        || after.len() > 1024
        || !relative(after)
        || rules > ignoring::RULES
        || rule_bytes > ignoring::RULE_BYTES
    {
        return Err(Error::Invalid);
    }
    Ok(Position {
        visited,
        files,
        bytes,
        rules,
        rule_bytes,
        after: after.into(),
        entered,
    })
}

fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..") && !part.contains('\0')
        })
}

fn next(stack: &mut Vec<Directory>) -> Option<(String, String)> {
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

const fn account(position: &mut Position, path: &str) -> Result<(), Error> {
    position.files += 1;
    position.bytes += 16 + path.len() as u64;
    if position.files > FILES || position.bytes > BYTES {
        return Err(Error::NoSpace);
    }
    Ok(())
}

const fn anchor_error(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::NotFound => Error::Stale,
        error => map(error),
    }
}

fn page(fs: &Fs, mut walk: Walk<'_>) -> Result<Page, Error> {
    while walk.paths.len() < PAGE && walk.inspected < PAGE {
        let Some((prefix, name)) = next(&mut walk.stack) else {
            return Ok(Page { paths: walk.paths, next: String::new() });
        };
        let previous = walk.position.clone();
        if let Err(error) = walk.scanned(fs, &prefix, &name) {
            // This entry has not been admitted. A continuation retries it
            // with a fresh page budget; hard capacity errors stay terminal.
            page_failure(&walk, error)?;
            walk.position = previous;
            break;
        }
    }
    let p = walk.position;
    let next = format!(
        "v2\0{}\0{}\0{}\0{}\0{}\0{}\0{}",
        p.visited,
        p.files,
        p.bytes,
        p.rules,
        p.rule_bytes,
        u8::from(p.entered),
        p.after
    );
    Ok(Page { paths: walk.paths, next })
}

const fn page_failure(walk: &Walk<'_>, error: Error) -> Result<(), Error> {
    if walk.work_exhausted && walk.inspected > 1 { Ok(()) } else { Err(error) }
}

#[cfg(test)]
mod tests;
