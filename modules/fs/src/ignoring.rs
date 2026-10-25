//! Scoped ignore files with bounded, metadata-validated cached patterns.

use super::ignore_glob::Glob;
use super::{Fs, join, map};
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_host::fs as host;
use reovim_kernel_interface::Error;

pub const RULE_BYTES: usize = 1024 * 1024;
pub const RULES: usize = 4096;
pub const MATCH_WORK: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub struct Cache {
    files: BTreeMap<String, Cached>,
    bytes: usize,
    rules: usize,
}

struct Cached {
    stamp: reovim_host::Stat,
    parsed: Rc<Parsed>,
}

pub struct Scope {
    prefix: String,
    git: Option<Rc<Parsed>>,
    ignore: Option<Rc<Parsed>>,
}

struct Parsed {
    rules: Vec<Rule>,
    bytes: usize,
}

struct Rule {
    glob: Option<Glob>,
    negated: bool,
    directory: bool,
    anchored: bool,
}

impl Cache {
    pub fn clear(&mut self) {
        self.files.clear();
        self.bytes = 0;
        self.rules = 0;
    }

    fn forget(&mut self, path: &str) -> Result<(), Error> {
        if self
            .files
            .get(path)
            .is_some_and(|old| Rc::strong_count(&old.parsed) > 1)
        {
            return Err(Error::Stale);
        }
        if let Some(old) = self.files.remove(path) {
            self.bytes -= old.parsed.bytes;
            self.rules -= old.parsed.rules.len();
        }
        Ok(())
    }

    fn admit(
        &mut self,
        path: &str,
        stamp: reovim_host::Stat,
        parsed: Parsed,
    ) -> Result<Rc<Parsed>, Error> {
        self.forget(path)?;
        if !self.fits(&parsed) {
            self.files.retain(|_, old| Rc::strong_count(&old.parsed) > 1);
            self.bytes = self.files.values().map(|v| v.parsed.bytes).sum();
            self.rules =
                self.files.values().map(|v| v.parsed.rules.len()).sum();
        }
        if !self.fits(&parsed) {
            return Err(Error::NoSpace);
        }
        self.bytes += parsed.bytes;
        self.rules += parsed.rules.len();
        let parsed = Rc::new(parsed);
        self.files
            .insert(path.into(), Cached { stamp, parsed: parsed.clone() });
        Ok(parsed)
    }

    fn fits(&self, parsed: &Parsed) -> bool {
        self.files.len() < RULES
            && self.bytes + parsed.bytes <= RULE_BYTES
            && self.rules + parsed.rules.len() <= RULES
    }
}

impl Fs {
    pub(super) fn ignore_scope(&self, directory: &str) -> Result<Scope, Error> {
        Ok(Scope {
            prefix: join(directory, ""),
            git: self.ignore_file(&join(directory, ".gitignore"))?,
            ignore: self.ignore_file(&join(directory, ".ignore"))?,
        })
    }

    fn ignore_file(&self, path: &str) -> Result<Option<Rc<Parsed>>, Error> {
        let Some(stamp) = host::regular(path).map_err(map)? else {
            self.ignores.borrow_mut().forget(path)?;
            return Ok(None);
        };
        if stamp.len > RULE_BYTES as u64 {
            return Err(Error::NoSpace);
        }
        let cache = self.ignores.borrow();
        if let Some(cached) =
            cache.files.get(path).filter(|old| old.stamp == stamp)
        {
            return Ok(Some(cached.parsed.clone()));
        }
        drop(cache);
        let bytes = host::read(path, 0, RULE_BYTES + 1).map_err(map)?;
        let parsed = parse(&bytes)?;
        if host::regular(path).map_err(map)? != Some(stamp) {
            return Err(Error::Stale);
        }
        self.ignores.borrow_mut().admit(path, stamp, parsed).map(Some)
    }
}

impl Scope {
    pub fn weight(&self) -> (usize, usize) {
        [self.git.as_ref(), self.ignore.as_ref()]
            .into_iter()
            .flatten()
            .fold((0, 0), |(rules, bytes), p| {
                (rules + p.rules.len(), bytes + p.bytes)
            })
    }

    pub fn matched(
        &self,
        path: &str,
        directory: bool,
        ignore: bool,
        work: &mut usize,
    ) -> Result<Option<bool>, Error> {
        let data = if ignore { &self.ignore } else { &self.git };
        let Some(data) = data else { return Ok(None) };
        let Some(relative) = path.strip_prefix(&self.prefix) else {
            return Ok(None);
        };
        file_match(&data.rules, relative.as_bytes(), directory, work)
    }
}

impl Rule {
    fn matches(
        &self,
        path: &[u8],
        directory: bool,
        work: &mut usize,
    ) -> Result<bool, Error> {
        if self.directory && !directory {
            return Ok(false);
        }
        let Some(glob) = &self.glob else { return Ok(false) };
        let path = if self.anchored {
            path
        } else {
            path.rsplit(|&b| b == b'/').next().unwrap_or_default()
        };
        glob.matches(path, work)
    }
}

fn parse(bytes: &[u8]) -> Result<Parsed, Error> {
    if bytes.len() > RULE_BYTES {
        return Err(Error::NoSpace);
    }
    let mut rules = Vec::new();
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    for line in text.split(|&b| b == b'\n') {
        if let Some(rule) = rule(line) {
            rules.push(rule);
        }
        if rules.len() > RULES {
            return Err(Error::NoSpace);
        }
    }
    Ok(Parsed { rules, bytes: bytes.len() })
}

fn rule(line: &[u8]) -> Option<Rule> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let line = line.split(|&byte| byte == 0).next().unwrap_or_default();
    let mut line = trailing_spaces(line);
    if line.is_empty() || line[0] == b'#' {
        return None;
    }
    let negated = line[0] == b'!';
    if negated {
        line = &line[1..];
    }
    let directory = line.ends_with(b"/");
    if directory {
        line = &line[..line.len() - 1];
    }
    let anchored = line.contains(&b'/');
    let line = line.strip_prefix(b"/").unwrap_or(line);
    Some(Rule { glob: Glob::parse(line), negated, directory, anchored })
}

fn trailing_spaces(mut line: &[u8]) -> &[u8] {
    while line.ends_with(b" ") {
        let escaped = line[..line.len() - 1]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count()
            % 2
            == 1;
        if escaped {
            break;
        }
        line = &line[..line.len() - 1];
    }
    line
}

fn file_match(
    rules: &[Rule],
    path: &[u8],
    directory: bool,
    work: &mut usize,
) -> Result<Option<bool>, Error> {
    let mut result = None;
    for rule in rules {
        if rule.matches(path, directory, work)? {
            result = Some(!rule.negated);
        }
    }
    Ok(result)
}
