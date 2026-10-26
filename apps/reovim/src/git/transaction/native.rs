//! Index lock ownership and the single irreversible rename, on a worker.

use super::{Control, Failure, command, failed};
use reovim_git_api::index::{Request, Status};
use reovim_host::process::{Program, Service};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

struct Lock {
    path: PathBuf,
    identity: (u64, u64),
    candidate: bool,
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !same(&self.path, self.identity) {
            return;
        }
        if self.candidate {
            let _ = fs::remove_file(self.path.with_extension("lock.lock"));
        }
        let _ = fs::remove_file(&self.path);
    }
}

pub fn stage(
    request: &Request,
    grant: &[u8],
    mut program: Program,
    control: &Control,
) -> Result<(), Failure> {
    program.override_keys.push(b"GIT_INDEX_FILE".to_vec());
    let service = Service::new("module.git.index", vec![program], None);
    let dir = directory(&request.cwd, grant, &service, &control.decision)?;
    let (mut lock, mut file) = acquire(&dir)?;
    let mut current = fs::File::open(dir.join("index"));
    match &mut current {
        Ok(current) => {
            file.set_permissions(current.metadata().map_err(io)?.permissions())
                .map_err(io)?;
            std::io::copy(current, &mut file).map_err(io)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(io(std::io::Error::from(error.kind()))),
    }
    file.flush().map_err(io)?;
    let nested = lock.path.with_extension("lock.lock");
    match fs::symlink_metadata(nested) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        _ => return Err(failed("Busy")),
    }
    lock.candidate = true;
    let expected = expected(request);
    let actual = command::run(
        &service,
        &request.cwd,
        &[b"ls-files", b"--stage", b"-z", b"--", &request.path],
        Vec::new(),
        &[],
        &control.decision,
    )?;
    if actual != expected {
        return Err(failed("Stale"));
    }
    let env = vec![(
        b"GIT_INDEX_FILE".to_vec(),
        lock.path.as_os_str().as_bytes().to_vec(),
    )];
    if file.metadata().map_err(io)?.len() == 0 {
        command::run(
            &service,
            &request.cwd,
            &[b"read-tree", b"--empty"],
            env.clone(),
            &[],
            &control.decision,
        )?;
        refresh(&mut lock)?;
    }
    drop(file);
    prepare(request, &service, &env, control)?;
    // Git atomically replaces the candidate using its own nested lock.
    refresh(&mut lock)?;
    fs::File::open(&lock.path).and_then(|file| file.sync_all()).map_err(io)?;
    control.publish(Status::Prepared);
    decision(&control.decision)?;
    if !same(&lock.path, lock.identity) {
        return Err(failed("Stale"));
    }
    fs::rename(&lock.path, dir.join("index"))
        .map_err(|_| failed("Indeterminate"))?;
    // Publication already happened; a failed durability fence is ambiguous.
    File::open(&dir)
        .and_then(|file| file.sync_all())
        .map_err(|_| failed("Indeterminate"))?;
    Ok(())
}

fn prepare(
    request: &Request,
    service: &Service,
    env: &[(Vec<u8>, Vec<u8>)],
    control: &Control,
) -> Result<(), Failure> {
    let oid = command::run(
        service,
        &request.cwd,
        &[b"hash-object", b"-w", b"--stdin"],
        Vec::new(),
        &request.bytes,
        &control.decision,
    )?;
    let oid = oid.strip_suffix(b"\n").ok_or_else(|| failed("Invalid"))?;
    if !matches!(oid.len(), 40 | 64) || !oid.iter().all(u8::is_ascii_hexdigit) {
        return Err(failed("Invalid"));
    }
    let mode = request.expected.as_ref().map_or(0o100_644, |entry| entry.mode);
    let mut record = format!("{mode:06o} ").into_bytes();
    record.extend_from_slice(oid);
    record.extend_from_slice(b"\t");
    record.extend_from_slice(&request.path);
    record.push(0);
    command::run(
        service,
        &request.cwd,
        &[b"update-index", b"--add", b"-z", b"--index-info"],
        env.to_vec(),
        &record,
        &control.decision,
    )?;
    Ok(())
}

pub(super) fn directory(
    cwd: &[u8],
    grant: &[u8],
    service: &Service,
    decision: &AtomicU8,
) -> Result<PathBuf, Failure> {
    let raw = command::run(
        service,
        cwd,
        &[b"rev-parse", b"--absolute-git-dir"],
        Vec::new(),
        &[],
        decision,
    )?;
    let raw = raw.strip_suffix(b"\n").ok_or_else(|| failed("Invalid"))?;
    let dir = PathBuf::from(std::ffi::OsString::from_vec(raw.to_vec()));
    let dir = dir.canonicalize().map_err(io)?;
    let root = Path::new(std::ffi::OsStr::from_bytes(cwd))
        .canonicalize()
        .map_err(io)?;
    let grant = Path::new(std::ffi::OsStr::from_bytes(grant))
        .canonicalize()
        .map_err(io)?;
    if !root.starts_with(grant) {
        return Err(failed("Denied"));
    }
    let dot = root.join(".git");
    let metadata = fs::symlink_metadata(&dot).map_err(io)?;
    if metadata.is_dir() && dot.canonicalize().map_err(io)? == dir {
        return Ok(dir);
    }
    if !metadata.is_file() {
        return Err(failed("Denied"));
    }
    let back = path_file(&dir.join("gitdir"))?;
    let common = path_file(&dir.join("commondir"))?;
    let back = dir.join(back).canonicalize().map_err(io)?;
    let common = dir.join(common).canonicalize().map_err(io)?;
    let worktrees = common.join("worktrees").canonicalize().map_err(io)?;
    if back != dot.canonicalize().map_err(io)?
        || dir.parent() != Some(&worktrees)
    {
        return Err(failed("Denied"));
    }
    Ok(dir)
}

fn path_file(path: &Path) -> Result<PathBuf, Failure> {
    let file = File::open(path).map_err(|_| failed("Denied"))?;
    let mut bytes = Vec::new();
    file.take(4098).read_to_end(&mut bytes).map_err(io)?;
    let bytes = bytes.strip_suffix(b"\n").ok_or_else(|| failed("Denied"))?;
    if bytes.len() > 4096 || bytes.contains(&0) {
        return Err(failed("Denied"));
    }
    Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec())))
}

fn acquire(dir: &Path) -> Result<(Lock, File), Failure> {
    let path = dir.join("index.lock");
    let file =
        OpenOptions::new().write(true).create_new(true).open(&path).map_err(
            |error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    failed("Busy")
                } else {
                    io(error)
                }
            },
        )?;
    let metadata = file.metadata().map_err(io)?;
    let identity = (metadata.dev(), metadata.ino());
    Ok((Lock { path, identity, candidate: false }, file))
}

fn refresh(lock: &mut Lock) -> Result<(), Failure> {
    let metadata = fs::metadata(&lock.path).map_err(io)?;
    lock.identity = (metadata.dev(), metadata.ino());
    Ok(())
}

fn expected(request: &Request) -> Vec<u8> {
    let Some(entry) = &request.expected else { return Vec::new() };
    let mut record = format!("{:06o} ", entry.mode).into_bytes();
    record.extend_from_slice(&entry.oid);
    record.extend_from_slice(b" 0\t");
    record.extend_from_slice(&request.path);
    record.push(0);
    record
}

fn same(path: &Path, identity: (u64, u64)) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| (meta.dev(), meta.ino()) == identity)
}

pub(super) fn decision(choice: &AtomicU8) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match choice.load(Ordering::Acquire) {
            1 => return Ok(()),
            2 => return Err(failed("Busy")),
            _ if Instant::now() >= deadline => return Err(failed("Busy")),
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn io(_: std::io::Error) -> Failure {
    failed("Io")
}
