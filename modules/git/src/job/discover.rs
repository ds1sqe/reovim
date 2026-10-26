//! Enclosing worktree discovery is bounded by composition's FS grant.

use super::{Failure, Held, Job, Phase};
use alloc::{rc::Rc, vec::Vec};
use reovim_kernel_interface::Error;

impl Job {
    pub(super) fn discover(&mut self, held: &mut Held) -> Result<(), Failure> {
        if self.ceiling.contains(&b':') {
            return Err(Error::Unsupported.into());
        }
        match self.phase {
            Phase::Discover => self.kind(held),
            Phase::Prefix => self.prefix(held),
            Phase::Top => self.top(held),
            Phase::Gitdir => self.gitdir(held),
            _ => Err(Error::Invalid.into()),
        }
    }

    fn kind(&mut self, held: &mut Held) -> Result<(), Failure> {
        let args: &[&[u8]] = &[
            b"rev-parse",
            b"--is-inside-work-tree",
            b"--is-bare-repository",
            b"--show-object-format=storage",
        ];
        let Some(out) =
            self.command(args, 4096, held, &[0], "NotRepository")?
        else {
            return Ok(());
        };
        if out != b"true\nfalse\nsha1\n" && out != b"true\nfalse\nsha256\n" {
            return Err(Failure {
                name: "NotRepository".into(),
                detail: Vec::new(),
            });
        }
        self.algorithm = if out.ends_with(b"sha256\n") { 2 } else { 1 };
        self.phase = Phase::Prefix;
        Ok(())
    }

    fn prefix(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(out) = self.command(
            &[b"rev-parse", b"--show-prefix"],
            4097,
            held,
            &[0],
            "NotRepository",
        )?
        else {
            return Ok(());
        };
        let prefix = terminated(&out)?;
        if !prefix.is_empty() {
            let path = prefix.strip_suffix(b"/").ok_or(Error::Invalid)?;
            crate::parse::path(path)?;
        }
        self.prefix = prefix.to_vec();
        self.phase = Phase::Top;
        Ok(())
    }

    fn top(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(out) = self.command(
            &[b"rev-parse", b"--show-toplevel"],
            4097,
            held,
            &[0],
            "NotRepository",
        )?
        else {
            return Ok(());
        };
        self.cwd = absolute(&out)?;
        self.phase = Phase::Gitdir;
        Ok(())
    }

    fn gitdir(&mut self, held: &mut Held) -> Result<(), Failure> {
        // Process canonicalizes this cwd against the FS grant before spawn.
        let out = self
            .command(
                &[b"rev-parse", b"--absolute-git-dir"],
                4097,
                held,
                &[0],
                "NotRepository",
            )
            .map_err(contained)?;
        let Some(out) = out else { return Ok(()) };
        let gitdir = absolute(&out)?;
        self.bind_scope(gitdir);
        if let Some((file, _)) = &mut self.file {
            let mut path = self.prefix.clone();
            path.extend_from_slice(&file.path);
            crate::parse::path(&path)?;
            file.path = path;
        }
        self.catalog.prefix(&self.prefix)?;
        self.phase = if self.catalog.request.is_some() {
            Phase::Catalog
        } else if self.file.is_some() {
            Phase::Index
        } else {
            Phase::Status
        };
        Ok(())
    }

    fn bind_scope(&mut self, gitdir: Vec<u8>) {
        let mut cache = self.scopes.borrow_mut();
        cache.retain(|_, lease| lease.strong_count() > 0);
        let existing = cache
            .get(&self.cwd)
            .and_then(alloc::rc::Weak::upgrade)
            .filter(|scope| scope.gitdir == gitdir);
        let scope = existing.unwrap_or_else(|| {
            Rc::new(crate::Scope { root: self.cwd.clone(), gitdir })
        });
        cache.insert(self.cwd.clone(), Rc::downgrade(&scope));
        self.scope = Some(scope);
    }
}

fn terminated(out: &[u8]) -> Result<&[u8], Error> {
    out.strip_suffix(b"\n").ok_or(Error::Invalid)
}

fn absolute(out: &[u8]) -> Result<Vec<u8>, Error> {
    let path = terminated(out)?;
    if !path.starts_with(b"/") || path.contains(&0) || path.len() > 4096 {
        return Err(Error::Invalid);
    }
    Ok(path.to_vec())
}

fn contained(mut failure: Failure) -> Failure {
    if failure.name == "Denied" {
        failure.name = "NotRepository".into();
    }
    failure
}
