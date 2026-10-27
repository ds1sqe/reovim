//! Native reference order and pinned history over bounded process observers.

use super::{Answer, Failure, Held, Job, Phase, STEP, Vec, file, parse};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::Error;

const BRANCH_FORMAT: &[u8] = concat!(
    "--format=%(refname)%00%(upstream)%00%(objectname)%00",
    "%(HEAD)%00%(symref)%00",
)
.as_bytes();

mod commits;
use commits::Reading;

#[derive(Clone)]
pub enum Request {
    Branches,
    Log(repository::Log),
    Show(result::Oid),
    Checkout(Vec<u8>),
}

impl Request {
    pub const fn kind(&self) -> u8 {
        match self {
            Self::Branches => 5,
            Self::Log(_) => 6,
            Self::Show(_) => 10,
            Self::Checkout(_) => 9,
        }
    }

    pub fn log(request: repository::Log) -> Result<Self, Error> {
        if !(1..=4096).contains(&request.limit) {
            return Err(Error::Invalid);
        }
        if !request.reference.is_empty() {
            reference(&request.reference)?;
        }
        if !request.path.is_empty() {
            parse::path(&request.path)?;
        }
        Ok(Self::Log(request))
    }

    pub fn checkout(branch: Vec<u8>) -> Result<Self, Error> {
        reference(&branch)?;
        Ok(Self::Checkout(branch))
    }

    pub fn show(commit: result::Oid) -> Result<Self, Error> {
        let length = match commit.algorithm {
            1 => 20,
            2 => 32,
            _ => return Err(Error::Invalid),
        };
        if commit.bytes.len() != length {
            return Err(Error::Invalid);
        }
        Ok(Self::Show(commit))
    }
}

enum Step {
    Begin,
    HeadRef,
    HeadOid,
    Branches,
    ParseBranches,
    VerifyRef,
    VerifyOid,
    Resolve,
    History,
    Ids,
    Objects,
    Commits,
    ShowType,
    Show,
    Done,
}

pub(super) struct Catalog {
    pub request: Option<Request>,
    step: Step,
    head: result::Head,
    branches: Vec<result::Branch>,
    ids: Vec<result::Oid>,
    input: Vec<u8>,
    commits: Vec<result::Commit>,
    reading: Option<Reading>,
    fields: usize,
    show: Vec<u8>,
}

impl Catalog {
    pub const fn new() -> Self {
        Self {
            request: None,
            step: Step::Begin,
            head: result::Head {
                reference: Vec::new(),
                commit: parse::absent(),
            },
            branches: Vec::new(),
            ids: Vec::new(),
            input: Vec::new(),
            commits: Vec::new(),
            reading: None,
            fields: 0,
            show: Vec::new(),
        }
    }

    pub fn prefix(&mut self, prefix: &[u8]) -> Result<(), Error> {
        let Some(Request::Log(request)) = &mut self.request else {
            return Ok(());
        };
        if request.path.is_empty() {
            return Ok(());
        }
        request.path = [prefix, &request.path].concat();
        parse::path(&request.path)
    }

    pub fn finish(self) -> Answer {
        match self.request.expect("catalog work has a request") {
            Request::Branches => Answer::Branches {
                retained: self.fields
                    + self.branches.capacity()
                        * core::mem::size_of::<result::Branch>()
                    + self.head.reference.capacity()
                    + self.head.commit.bytes.capacity(),
                head: self.head,
                items: self.branches,
            },
            Request::Log(_) => Answer::Commits {
                retained: self.fields
                    + self.commits.capacity()
                        * core::mem::size_of::<result::Commit>(),
                items: self.commits,
            },
            Request::Show(_) => Answer::Show { bytes: self.show },
            Request::Checkout(reference) => {
                Answer::Target { reference, commit: self.head.commit }
            }
        }
    }
}

impl Job {
    pub(super) fn catalog(&mut self, held: &mut Held) -> Result<(), Failure> {
        match self.catalog.step {
            Step::Begin => self.catalog_begin(),
            Step::HeadRef => self.catalog_reference(held, false)?,
            Step::HeadOid => self.catalog_identity(held, false)?,
            Step::Branches => self.catalog_branches(held)?,
            Step::ParseBranches => self.catalog_branch_rows(held)?,
            Step::VerifyRef => self.catalog_reference(held, true)?,
            Step::VerifyOid => self.catalog_identity(held, true)?,
            Step::Resolve => self.catalog_resolve(held)?,
            Step::History => self.catalog_history(held)?,
            Step::Ids => self.catalog_ids(held)?,
            Step::Objects => self.catalog_objects(held)?,
            Step::Commits => self.catalog_commits(held)?,
            Step::ShowType => self.catalog_show_type(held)?,
            Step::Show => self.catalog_show(held)?,
            Step::Done => self.phase = Phase::Done,
        }
        Ok(())
    }

    fn catalog_begin(&mut self) {
        self.catalog.step = match self.catalog.request {
            Some(Request::Branches) => Step::HeadRef,
            Some(Request::Log(_) | Request::Checkout(_)) => Step::Resolve,
            Some(Request::Show(_)) => Step::ShowType,
            None => unreachable!("catalog work has a request"),
        };
    }

    fn catalog_reference(
        &mut self,
        held: &mut Held,
        verify: bool,
    ) -> Result<(), Failure> {
        let Some(out) = self.command(
            &[b"symbolic-ref", b"-q", b"HEAD"],
            1025,
            held,
            &[0, 1],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        let reference = terminated(&out)?;
        if !verify {
            self.catalog.head.reference = reference.to_vec();
            self.catalog.step = Step::HeadOid;
            return Ok(());
        }
        if reference != self.catalog.head.reference {
            return Err(Error::Busy.into());
        }
        self.catalog.step = Step::VerifyOid;
        Ok(())
    }

    fn catalog_identity(
        &mut self,
        held: &mut Held,
        verify: bool,
    ) -> Result<(), Failure> {
        let Some(out) = self.command(
            &[b"rev-parse", b"--verify", b"-q", b"HEAD"],
            65,
            held,
            &[0, 1],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        let identity = identity(&out)?;
        if !verify {
            self.catalog.head.commit = identity;
            self.catalog.step = Step::Branches;
            return Ok(());
        }
        if identity != self.catalog.head.commit {
            return Err(Error::Busy.into());
        }
        self.catalog.step = Step::Done;
        Ok(())
    }

    fn catalog_branches(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(out) = self.command(
            &[
                b"for-each-ref",
                b"--sort=refname",
                BRANCH_FORMAT,
                b"refs/heads/",
                b"refs/remotes/",
            ],
            16 << 20,
            held,
            &[0],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        self.raw = out;
        self.cursor = 0;
        self.catalog.step = Step::ParseBranches;
        Ok(())
    }

    fn catalog_branch_rows(&mut self, held: &mut Held) -> Result<(), Failure> {
        let mut budget = STEP;
        while self.cursor < self.raw.len() && budget > 0 {
            budget = budget.saturating_sub(self.catalog_branch(held)?);
        }
        if self.cursor == self.raw.len() {
            self.raw = Vec::new();
            self.catalog.step = Step::VerifyRef;
        }
        Ok(())
    }

    fn catalog_branch(&mut self, held: &mut Held) -> Result<usize, Failure> {
        let rest = &self.raw[self.cursor..];
        let end = rest
            .iter()
            .take(4096)
            .position(|&b| b == b'\n')
            .ok_or(Error::NoSpace)?;
        let branch = branch(&rest[..end], &self.catalog.head.reference)?;
        self.cursor += end + 1;
        let Some(branch) = branch else {
            return Ok(end + 1);
        };
        if self.catalog.branches.len() == 65536 {
            return Err(Error::NoSpace.into());
        }
        let fields = branch.reference.capacity()
            + branch.upstream.capacity()
            + branch.commit.bytes.capacity();
        held.claim(fields)?;
        held.vector(&mut self.catalog.branches, 1)?;
        self.catalog.fields += fields;
        let retained = self.catalog.fields
            + self.catalog.branches.capacity()
                * core::mem::size_of::<result::Branch>();
        if retained > 16 << 20 {
            return Err(Error::NoSpace.into());
        }
        self.catalog.branches.push(branch);
        Ok(end + 1)
    }

    fn catalog_resolve(&mut self, held: &mut Held) -> Result<(), Failure> {
        let reference = match &self.catalog.request {
            Some(Request::Log(request)) => request.reference.clone(),
            Some(Request::Checkout(branch)) => branch.clone(),
            _ => return Err(Error::Invalid.into()),
        };
        let selected =
            if reference.is_empty() { b"HEAD".as_slice() } else { &reference };
        let args = [selected, b"^{commit}"].concat();
        let Some(out) = self.command(
            &[b"rev-parse", b"--verify", b"-q", &args],
            65,
            held,
            &[0, 1],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        if out.is_empty() && !reference.is_empty() {
            return Err(Error::Stale.into());
        }
        self.catalog.head.commit = identity(&out)?;
        self.catalog.step = if out.is_empty()
            || matches!(self.catalog.request, Some(Request::Checkout(_)))
        {
            Step::Done
        } else {
            Step::History
        };
        Ok(())
    }

    fn catalog_history(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(Request::Log(request)) = self.catalog.request.clone() else {
            return Err(Error::Invalid.into());
        };
        let limit = alloc::format!("--max-count={}", request.limit);
        let id = file::hex(&self.catalog.head.commit.bytes);
        let mut args: Vec<&[u8]> = alloc::vec![
            b"rev-list",
            b"--topo-order",
            limit.as_bytes(),
            &id,
            b"--"
        ];
        if !request.path.is_empty() {
            args.push(&request.path);
        }
        let Some(out) =
            self.command(&args, 4096 * 65, held, &[0], "GitFailed")?
        else {
            return Ok(());
        };
        self.catalog.input = out;
        self.cursor = 0;
        self.catalog.step = Step::Ids;
        Ok(())
    }

    fn catalog_ids(&mut self, held: &mut Held) -> Result<(), Failure> {
        let end = (self.cursor + STEP).min(self.catalog.input.len());
        while self.cursor < end {
            self.catalog_id(held)?;
        }
        if self.cursor != self.catalog.input.len() {
            return Ok(());
        }
        self.cursor = 0;
        self.catalog.step = if self.catalog.ids.is_empty() {
            Step::Done
        } else {
            Step::Objects
        };
        Ok(())
    }

    fn catalog_id(&mut self, held: &mut Held) -> Result<(), Failure> {
        let rest = &self.catalog.input[self.cursor..];
        let end = rest
            .iter()
            .take(65)
            .position(|&b| b == b'\n')
            .ok_or(Error::Invalid)?;
        let oid = parse::oid(&rest[..end])?;
        if self.catalog.ids.len() == 4096 {
            return Err(Error::NoSpace.into());
        }
        held.claim(oid.bytes.capacity())?;
        held.vector(&mut self.catalog.ids, 1)?;
        self.catalog.ids.push(oid);
        self.cursor += end + 1;
        Ok(())
    }

    fn catalog_objects(&mut self, held: &mut Held) -> Result<(), Failure> {
        let starting = self.run.is_none();
        let out = self.command(
            &[b"cat-file", b"--batch"],
            16 << 20,
            held,
            &[0],
            "GitFailed",
        )?;
        if starting {
            self.run
                .as_mut()
                .ok_or(Error::Invalid)?
                .input(core::mem::take(&mut self.catalog.input));
        }
        if let Some(out) = out {
            self.raw = out;
            self.catalog.step = Step::Commits;
        }
        Ok(())
    }

    fn catalog_show_type(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(Request::Show(commit)) = &self.catalog.request else {
            return Err(Error::Invalid.into());
        };
        if commit.algorithm != self.algorithm {
            return Err(Error::Invalid.into());
        }
        let oid = file::hex(&commit.bytes);
        let Some(out) = self.command(
            &[b"cat-file", b"-t", &oid],
            32,
            held,
            &[0],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        if out != b"commit\n" {
            return Err(Error::Invalid.into());
        }
        self.catalog.step = Step::Show;
        Ok(())
    }

    fn catalog_show(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(Request::Show(commit)) = &self.catalog.request else {
            return Err(Error::Invalid.into());
        };
        if commit.algorithm != self.algorithm {
            return Err(Error::Invalid.into());
        }
        let oid = file::hex(&commit.bytes);
        let Some(out) = self.command(
            &[
                b"show",
                b"--stat",
                b"--patch",
                b"--no-ext-diff",
                b"--no-textconv",
                b"--no-show-signature",
                b"--no-color",
                b"--format=fuller",
                &oid,
                b"--",
            ],
            16 << 20,
            held,
            &[0],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        self.catalog.show = out;
        self.catalog.step = Step::Done;
        Ok(())
    }
}

pub(super) fn reference(value: &[u8]) -> Result<(), Error> {
    let prefix = value.starts_with(b"refs/heads/")
        || value.starts_with(b"refs/remotes/");
    if !prefix {
        return Err(Error::Invalid);
    }
    refname(value)
}

fn refname(value: &[u8]) -> Result<(), Error> {
    if value.len() > 1024 {
        return Err(Error::NoSpace);
    }
    if !value.starts_with(b"refs/")
        || value.ends_with(b".")
        || value.windows(2).any(|p| p == b".." || p == b"@{")
        || value
            .iter()
            .any(|b| *b <= 32 || *b == 127 || b"~^:?*[\\".contains(b))
    {
        return Err(Error::Invalid);
    }
    if value
        .split(|&b| b == b'/')
        .any(|p| p.is_empty() || p.starts_with(b".") || p.ends_with(b".lock"))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn terminated(out: &[u8]) -> Result<&[u8], Error> {
    if out.is_empty() {
        return Ok(out);
    }
    out.strip_suffix(b"\n").ok_or(Error::Invalid)
}

fn identity(out: &[u8]) -> Result<result::Oid, Error> {
    if out.is_empty() {
        return Ok(parse::absent());
    }
    parse::oid(terminated(out)?)
}

fn branch(row: &[u8], current: &[u8]) -> Result<Option<result::Branch>, Error> {
    let fields: Vec<_> = row.split(|&b| b == 0).collect();
    if fields.len() != 6 || !fields[5].is_empty() {
        return Err(Error::Invalid);
    }
    reference(fields[0])?;
    let remote = fields[0].starts_with(b"refs/remotes/");
    if remote && fields[0].ends_with(b"/HEAD") && !fields[4].is_empty() {
        return Ok(None);
    }
    if !fields[1].is_empty() {
        refname(fields[1])?;
    }
    if ![b"*".as_slice(), b" "].contains(&fields[3]) {
        return Err(Error::Invalid);
    }
    Ok(Some(result::Branch {
        reference: fields[0].to_vec(),
        upstream: fields[1].to_vec(),
        commit: parse::oid(fields[2])?,
        current: !remote && fields[0] == current,
        remote,
    }))
}
