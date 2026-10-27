use super::*;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

static MADE: AtomicUsize = AtomicUsize::new(0);

static TEST: Mutex<()> = Mutex::new(());

struct Fixture {
    root: PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Fixture {
    fn new() -> Self {
        let guard =
            TEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("reovim-index-{}-{made}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let fixture = Self { root: dir, _guard: guard };
        git(&fixture.root, &["init", "--initial-branch=main"]);
        std::fs::write(fixture.root.join("file"), b"old\n").unwrap();
        std::fs::write(fixture.root.join("other"), b"keep\n").unwrap();
        git(&fixture.root, &["add", "."]);
        fixture
    }

    fn index(&self) -> Index {
        index(&self.root)
    }

    fn request(&self) -> Request {
        request(&self.root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn git(root: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new("/usr/bin/git")
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    out.stdout
}

fn index(root: &Path) -> Index {
    let root = root.as_os_str().as_bytes().to_vec();
    Index {
        root: root.clone(),
        program: Program {
            name: "git".into(),
            executable: b"/usr/bin/git".to_vec(),
            directories: vec![root],
            environment: vec![
                (b"GIT_CONFIG_NOSYSTEM".to_vec(), b"1".to_vec()),
                (b"GIT_CONFIG_GLOBAL".to_vec(), b"/dev/null".to_vec()),
            ],
            override_keys: Vec::new(),
            capture_stdout: true,
            capture_stderr: true,
            deadline_ms: 30000,
        },
        wake: None,
    }
}

fn request(root: &Path) -> Request {
    let oid = git(root, &["rev-parse", ":file"]);
    Request {
        cwd: root.as_os_str().as_bytes().to_vec(),
        path: b"file".to_vec(),
        expected: Some(index::Entry {
            mode: 0o100_644,
            oid: oid.strip_suffix(b"\n").unwrap().to_vec(),
        }),
        bytes: b"staged\n".to_vec(),
    }
}

fn settled(transaction: &mut dyn Transaction) -> Status {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = transaction.poll();
        if status != Status::Pending {
            return status;
        }
        assert!(Instant::now() < deadline, "index preparation hung");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn committed(transaction: &mut dyn Transaction) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = transaction.poll();
        if status == Status::Committed {
            return;
        }
        assert!(!matches!(status, Status::Failed(_)), "{status:?}");
        assert!(Instant::now() < deadline, "index publication hung");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn stage_is_atomic_preserves_other_entries_and_is_visible_to_git() {
    let fixture = Fixture::new();
    let mut transaction = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Prepared);
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    transaction.commit().unwrap();
    committed(&mut *transaction);
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"staged\n");
    assert_eq!(git(&fixture.root, &["show", ":other"]), b"keep\n");
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"old\n");
}

#[test]
fn stale_index_and_held_lock_refuse_without_overwriting() {
    let fixture = Fixture::new();
    let request = fixture.request();
    std::fs::write(fixture.root.join("file"), b"competing\n").unwrap();
    git(&fixture.root, &["add", "file"]);
    let mut transaction = fixture.index().begin(request).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Failed(failed("Stale")));
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"competing\n");
    let lock = fixture.root.join(".git/index.lock");
    std::fs::write(&lock, b"other writer").unwrap();
    let mut transaction = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Failed(failed("Busy")));
    assert_eq!(std::fs::read(lock).unwrap(), b"other writer");
    drop(fixture);
}

#[test]
fn closing_prepared_work_aborts_and_closing_committed_work_keeps_it() {
    let fixture = Fixture::new();
    let mut transaction = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Prepared);
    drop(transaction);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.root.join(".git/index.lock").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    let mut transaction = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Prepared);
    transaction.commit().unwrap();
    drop(transaction);
    while git(&fixture.root, &["show", ":file"]) != b"staged\n" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn linked_worktree_binds_back_references_and_rejects_hostile_redirection() {
    let fixture = Fixture::new();
    git(
        &fixture.root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-m",
            "base",
        ],
    );
    let linked = fixture.root.join("linked");
    git(
        &fixture.root,
        &["worktree", "add", linked.to_str().unwrap(), "-b", "linked"],
    );
    let mut transaction = index(&linked).begin(request(&linked)).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Prepared);
    transaction.commit().unwrap();
    committed(&mut *transaction);
    assert_eq!(git(&linked, &["show", ":file"]), b"staged\n");
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    let hostile = fixture.root.join("hostile");
    std::fs::create_dir(&hostile).unwrap();
    std::fs::write(
        hostile.join(".git"),
        format!("gitdir: {}\n", fixture.root.join(".git").display()),
    )
    .unwrap();
    let mut transaction = index(&hostile).begin(request(&hostile)).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Failed(failed("Denied")));
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
}

#[test]
fn child_killed_mid_candidate_write_cleans_only_its_locks_and_can_retry() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let script = fixture.root.join("slow-git");
    std::fs::write(
        &script,
        concat!(
            "#!/bin/sh\n",
            "for arg in \"$@\"; do\n",
            "  if [ \"$arg\" = update-index ]; then\n",
            "    printf partial > \"$GIT_INDEX_FILE.lock\"\n",
            "    printf '%s' \"$$\" > child-pid\n",
            "    while :; do /bin/sleep 1; done\n",
            "  fi\n",
            "done\nexec /usr/bin/git \"$@\"\n",
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
        .unwrap();
    let mut index = fixture.index();
    index.program.executable = script.as_os_str().as_bytes().to_vec();
    let transaction = index.begin(fixture.request()).unwrap();
    let marker = fixture.root.join("child-pid");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() || std::fs::read(&marker).unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let pid = std::fs::read_to_string(marker).unwrap();
    assert_eq!(
        std::fs::read(fixture.root.join(".git/index.lock.lock")).unwrap(),
        b"partial"
    );
    drop(transaction);
    while fixture.root.join(".git/index.lock").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert!(!fixture.root.join(".git/index.lock.lock").exists());
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    let mut transaction = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(settled(&mut *transaction), Status::Prepared);
    transaction.commit().unwrap();
    committed(&mut *transaction);
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"staged\n");
}

#[test]
fn process_exit_before_publication_preserves_the_real_index() {
    const KEY: &str = "REOVIM_INDEX_CRASH_FIXTURE";
    if let Some(path) = std::env::var_os(KEY) {
        let root = PathBuf::from(path);
        let mut transaction = index(&root).begin(request(&root)).unwrap();
        assert_eq!(settled(&mut *transaction), Status::Prepared);
        std::process::exit(99);
    }
    let fixture = Fixture::new();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            concat!(
                "git::transaction::tests::",
                "process_exit_before_publication_preserves_the_real_index",
            ),
        ])
        .env(KEY, &fixture.root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(99));
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    assert!(fixture.root.join(".git/index.lock").exists());
    drop(fixture);
}

mod checkout;
