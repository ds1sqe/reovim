//! Real public Git declarations, Client drafts, Vim commands and drawer.

use reovim_client::{
    Host,
    dev::{Clip, Table},
};
use reovim_client_api::{git, looks};
use reovim_git_api::index;
use reovim_host::process::{Program, Service};
use reovim_kernel_interface::{Calls, ModuleId, Rd, Rights, process};
use reovim_plugin_git::Git;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

struct Requests(Rc<RefCell<Vec<index::Request>>>);
struct Transaction(Cell<bool>);

impl index::Transactions for Requests {
    fn begin(
        &self,
        request: index::Request,
    ) -> Result<Box<dyn index::Transaction>, index::Failure> {
        self.0.borrow_mut().push(request);
        Ok(Box::new(Transaction(Cell::new(false))))
    }
}

impl index::Transaction for Transaction {
    fn poll(&mut self) -> index::Status {
        if self.0.get() {
            index::Status::Committed
        } else {
            index::Status::Prepared
        }
    }
    fn commit(&mut self) -> Result<(), index::Failure> {
        self.0.set(true);
        Ok(())
    }
}

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: reovim_client_tui::Tui,
    service: Rc<Git>,
    module: ModuleId,
    requests: Rc<RefCell<Vec<index::Request>>>,
    now: u64,
}

impl Scene {
    fn new(name: &str, old: &[u8], new: &[u8]) -> Self {
        let rig = Rig::new(name);
        git(&rig, &["init", "--initial-branch=main"]);
        rig.file("file", old);
        git(&rig, &["add", "file"]);
        rig.file("file", new);
        Self::over(rig, "file")
    }

    fn over(rig: Rig, file: &str) -> Self {
        Self::with_process(rig, file, |native| Rc::new(native))
    }

    fn with_process(
        rig: Rig,
        file: &str,
        bind: impl FnOnce(Service) -> Rc<dyn process::Processes>,
    ) -> Self {
        rig.unload("fs").unwrap();
        let root = rig.dir().to_str().unwrap();
        let (fs, directory) = reovim_module_fs::bound(root);
        rig.load("fs", fs).unwrap();
        let process = bind(Service::new(
            "git",
            vec![Program {
                name: "git".into(),
                executable: b"/usr/bin/git".to_vec(),
                directories: vec![root.as_bytes().to_vec()],
                environment: vec![(
                    b"GIT_CONFIG_GLOBAL".to_vec(),
                    b"/dev/null".to_vec(),
                )],
                override_keys: vec![b"GIT_CEILING_DIRECTORIES".to_vec()],
                capture_stdout: true,
                capture_stderr: true,
                deadline_ms: 10000,
            }],
            None,
        ));
        let requests = Rc::new(RefCell::new(Vec::new()));
        rig.load(
            "git",
            reovim_module_git::within(
                process,
                directory,
                Rc::new(Requests(requests.clone())),
                Rc::new(reovim_git_api::checkout::Unsupported),
                root.as_bytes().to_vec(),
            ),
        )
        .unwrap();
        let host = rig.utilities();
        let service = Git::new();
        let booted = service.booted();
        let module = host.load("git", booted.module, booted.drivers).unwrap();
        let editor = Editor::new();
        let vim = editor.clone();
        let table: Table =
            Box::new(move |_| Some(("vim".into(), vim.booted())));
        let mut tui =
            opened(&host, table, Clip::none(), "", Some(file), None).unwrap();
        let picker = reovim_plugin_picker::boot();
        host.load("picker", picker.module, picker.drivers).unwrap();
        frame(&mut tui);
        Self { rig, host, editor, tui, service, module, requests, now: 0 }
    }

    fn tick(&mut self) {
        self.now += 1_000_000;
        self.service.tick(&self.host.calls(self.module), self.now).unwrap();
        self.tui.tick().unwrap();
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        self.tick();
        while !self.settled() {
            assert!(
                Instant::now() < deadline,
                "Git presentation never settled"
            );
            std::thread::sleep(Duration::from_millis(1));
            self.tick();
        }
    }

    fn settled(&self) -> bool {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let name =
            ops::info(ctx, self.tui.over().unwrap()).unwrap().name.unwrap();
        let rd = cell::resolve(ctx, ROOT, &format!("/self/git/{name}/looks"))
            .unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let reply = looks::Call(&mut ctx, h)
            .runs(looks::Range {
                from: 0,
                to: 10000,
                window: reovim_client_api::NONE,
            })
            .unwrap();
        ops::close(ctx, h).unwrap();
        reply.settled
    }

    fn wait_request(&mut self, path: &[u8], repository: &str) {
        let root = if repository.is_empty() {
            self.rig.dir().to_path_buf()
        } else {
            self.rig.dir().join(repository)
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        self.tick();
        while !self.requested(path, &root) {
            assert!(Instant::now() < deadline, "{:?}", frame(&mut self.tui));
            std::thread::sleep(Duration::from_millis(1));
            self.tick();
        }
    }

    fn requested(&self, path: &[u8], root: &std::path::Path) -> bool {
        self.requests.borrow().iter().any(|request| {
            request.path == path
                && request.cwd == root.as_os_str().as_encoded_bytes()
        })
    }

    fn signs(&self) -> Vec<(u64, String)> {
        self.signs_for(self.tui.over().unwrap())
    }

    fn signs_for(&self, draft: Rd) -> Vec<(u64, String)> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let name = ops::info(ctx, draft).unwrap().name.unwrap();
        let rd = cell::resolve(ctx, ROOT, &format!("/self/git/{name}/looks"))
            .unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let reply = looks::Call(&mut ctx, h)
            .signs(looks::Range {
                from: 0,
                to: 10000,
                window: reovim_client_api::NONE,
            })
            .unwrap();
        ops::close(ctx, h).unwrap();
        reply.into_iter().map(|sign| (sign.line, sign.glyph)).collect()
    }
}

#[path = "service/admission.rs"]
mod admission;

fn git(rig: &Rig, args: &[&str]) -> Vec<u8> {
    let out = std::process::Command::new("/usr/bin/git")
        .current_dir(rig.dir())
        .args(["-c", "maintenance.auto=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    out.stdout
}

type MarkCase<'a> = (&'a str, &'a [u8], &'a [u8], &'a [(u64, &'a str)]);

#[test]
fn actual_git_boundaries_cover_edges_crlf_and_missing_newline() {
    let cases: &[MarkCase<'_>] = &[
        (
            "edges",
            b"a\nb\nc\n",
            b"x\na\nb\nC\nlast\n",
            &[(0, "+"), (3, "~"), (4, "~")],
        ),
        ("top", b"gone\nkeep\nlast\n", b"keep\nlast\n", &[(0, "_")]),
        ("last", b"keep\ngone\n", b"keep\n", &[(0, "_")]),
        ("empty", b"gone\n", b"", &[(0, "_")]),
        ("crlf", b"a\r\nb\r\n", b"A\r\nb\r\n", &[(0, "~")]),
        ("no-lf", b"a\nb", b"a\nB", &[(1, "~")]),
        ("add", b"", b"x", &[(0, "+")]),
    ];
    for &(name, old, new, expected) in cases {
        let mut scene = Scene::new(&format!("git-marks-{name}"), old, new);
        scene.settle();
        let expected: Vec<_> = expected
            .iter()
            .map(|(line, glyph)| (*line, String::from(*glyph)))
            .collect();
        assert_eq!(scene.signs(), expected, "{name}");
        let patch = git(&scene.rig, &["diff", "--no-ext-diff", "-U0"]);
        assert_eq!(oracle_marks(&patch), expected, "Git oracle: {name}");
        assert_eq!(scene.rig.disk("file"), new);
    }
}

#[test]
fn marks_follow_esc_and_navigation_counts_wrap_without_writing_disk() {
    let mut scene =
        Scene::new("git-vim", b"one\nkeep\nthree\n", b"ONE\nkeep\nTHREE\n");
    scene.settle();
    typed(&mut scene.tui, "]h");
    assert_eq!(
        scene.editor.position(),
        (2, 0),
        "{}",
        frame(&mut scene.tui).status
    );
    typed(&mut scene.tui, "]h");
    assert_eq!(scene.editor.position(), (0, 0));
    assert!(frame(&mut scene.tui).status.contains("wrapped"));
    typed(&mut scene.tui, "2]h");
    assert_eq!(scene.editor.position(), (0, 0));
    typed(&mut scene.tui, "[h");
    assert_eq!(
        scene.editor.position(),
        (2, 0),
        "{}",
        frame(&mut scene.tui).status
    );
    typed(&mut scene.tui, "gg0iX");
    for _ in 0..10 {
        scene.tick();
    }
    let own = scene.host.own();
    let mut ctx: &dyn Calls = &own;
    let node = cell::resolve(ctx, ROOT, "/self/git/0").unwrap();
    let h = ctx.open(node, Rights::WRITE).unwrap();
    assert_eq!(
        git::Call(&mut ctx, h).stage(git::Selected { revision: 1, line: 0 }),
        Err(reovim_kernel_interface::Error::Stale)
    );
    ops::close(ctx, h).unwrap();
    typed(&mut scene.tui, "<Esc>");
    scene.settle();
    typed(&mut scene.tui, "<Space>ghs");
    scene.wait_request(b"file", "");
    assert_eq!(scene.requests.borrow()[0].bytes, b"XONE\nkeep\nthree\n");
    assert_eq!(scene.rig.disk("file"), b"ONE\nkeep\nTHREE\n");
}

#[test]
fn index_changes_refresh_marks_and_an_empty_comparison_has_no_motion() {
    let mut scene = Scene::new("git-index-refresh", b"old\n", b"new\n");
    scene.settle();
    assert_eq!(scene.signs(), [(0, String::from("~"))]);
    git(&scene.rig, &["add", "file"]);
    scene.now += 2_000_000_000;
    scene.settle();
    assert_eq!(scene.signs(), []);
    typed(&mut scene.tui, "]h");
    assert!(frame(&mut scene.tui).status.contains("no hunk"));
    let mut empty = Scene::new("git-empty-comparison", b"", b"");
    empty.settle();
    typed(&mut empty.tui, "3]h2[h");
    assert_eq!(empty.editor.position(), (0, 0));
    assert!(frame(&mut empty.tui).status.contains("no hunk"));
}

#[test]
fn reset_updates_the_clean_draft_and_one_undo_restores_the_hunk() {
    let mut scene =
        Scene::new("git-reset-draft", b"one\nkeep\nthree", b"ONE\nkeep\nTHREE");
    scene.settle();
    typed(&mut scene.tui, "]h<Space>ghr");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        scene.tick();
        if frame(&mut scene.tui)
            .lines
            .iter()
            .any(|line| line.trim_start() == "three")
        {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", frame(&mut scene.tui));
        std::thread::sleep(Duration::from_millis(1));
    }
    typed(&mut scene.tui, "u");
    assert!(
        frame(&mut scene.tui)
            .lines
            .iter()
            .any(|line| line.trim_start() == "THREE")
    );
    assert_eq!(scene.rig.disk("file"), b"ONE\nkeep\nTHREE");
}

#[test]
fn preview_reads_only_the_selected_hunk_and_unload_retires_results() {
    let mut scene =
        Scene::new("git-preview", b"one\nkeep\nthree\n", b"ONE\nkeep\nTHREE\n");
    scene.settle();
    typed(&mut scene.tui, "]h<Space>ghp");
    let host = scene.host.clone();
    let own = host.own();
    let messages = cell::resolve(&own, ROOT, "/self/git/messages").unwrap();
    let h = own.open(messages, Rights::READ).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        scene.tick();
        let own = scene.host.own();
        let bytes = ops::read(&own, h, 1, 65536).unwrap();
        let notices: Vec<reovim_client_api::chrome::messages::Message> =
            reovim_client_region::messages::parse(&bytes).unwrap();
        if let Some(notice) =
            notices.iter().find(|notice| notice.text.contains("@@"))
        {
            assert!(notice.text.contains("-three\n+THREE"), "{}", notice.text);
            assert!(!notice.text.contains("-one"));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    ops::close(&scene.host.own(), h).unwrap();
    let root = cell::resolve(&scene.host.own(), ROOT, "/module/git").unwrap();
    let repositories = ops::children(&scene.host.own(), root).unwrap();
    scene.host.unload("git").unwrap();
    for rd in repositories {
        if ops::info(&scene.host.own(), rd)
            .is_ok_and(|info| info.name.as_deref() != Some("open"))
        {
            panic!("repository survived Plugin unload");
        }
    }
}

fn oracle_marks(patch: &[u8]) -> Vec<(u64, String)> {
    let patch = core::str::from_utf8(patch).unwrap();
    let mut marks = Vec::new();
    for line in patch.lines().filter(|line| line.starts_with("@@ ")) {
        let mut words = line.split_whitespace().skip(1);
        let old = oracle_range(words.next().unwrap());
        let new = oracle_range(words.next().unwrap());
        let (first, count, glyph) = if new.1 == 0 {
            (new.0.saturating_sub(1), 1, "_")
        } else if old.1 == 0 {
            (new.0 - 1, new.1, "+")
        } else {
            (new.0 - 1, new.1, "~")
        };
        marks.extend((first..first + count).map(|line| (line, glyph.into())));
    }
    marks
}

fn oracle_range(word: &str) -> (u64, u64) {
    let word = &word[1..];
    match word.split_once(',') {
        Some((at, count)) => (at.parse().unwrap(), count.parse().unwrap()),
        None => (word.parse().unwrap(), 1),
    }
}

#[test]
fn each_file_selects_its_enclosing_repository_and_nonrepositories_are_quiet() {
    let rig = Rig::new("git-file-repositories");
    git(&rig, &["init", "one"]);
    git(&rig, &["init", "two"]);
    std::fs::create_dir(rig.dir().join("one/nested")).unwrap();
    rig.file("one/nested/file", b"old-one\n");
    rig.file("two/file", b"old-two\n");
    rig.file("outside", b"plain\n");
    git(&rig, &["-C", "one", "add", "nested/file"]);
    git(&rig, &["-C", "two", "add", "file"]);
    rig.file("one/nested/file", b"new-one\n");
    rig.file("two/file", b"new-two\n");
    let mut scene = Scene::over(rig, "one/nested/file");
    scene.settle();
    typed(&mut scene.tui, "<Space>ghs");
    scene.wait_request(b"nested/file", "one");
    assert_eq!(scene.requests.borrow()[0].path, b"nested/file");
    assert_eq!(
        scene.requests.borrow()[0].cwd,
        scene.rig.dir().join("one").as_os_str().as_encoded_bytes()
    );
    typed(&mut scene.tui, ":e two/file<CR>");
    scene.settle();
    typed(&mut scene.tui, "<Space>ghs");
    scene.wait_request(b"file", "two");
    assert_eq!(scene.requests.borrow()[1].path, b"file");
    assert_eq!(
        scene.requests.borrow()[1].cwd,
        scene.rig.dir().join("two").as_os_str().as_encoded_bytes()
    );
    typed(&mut scene.tui, ":e outside<CR>");
    scene.settle();
    let own = scene.host.own();
    let messages = cell::resolve(&own, ROOT, "/self/git/messages").unwrap();
    let h = own.open(messages, Rights::READ).unwrap();
    let notices = reovim_client_region::messages::parse(
        &ops::read(&own, h, 1, 65536).unwrap(),
    )
    .unwrap();
    assert!(
        !notices.iter().any(|notice| notice.text.contains("NotRepository"))
    );
    ops::close(&own, h).unwrap();
    assert!(!frame(&mut scene.tui).status.contains("NotRepository"));
}

impl Scene {
    fn picker(&self) -> String {
        use reovim_client_api::{NONE, window};
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/picker/view").unwrap();
        let view: window::View =
            reovim_sdk::decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        if view.over == NONE {
            return String::new();
        }
        String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap()
    }

    fn notices(&self) -> Vec<String> {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/git/messages").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let bytes = ops::read(&ctx, h, 1, 65536).unwrap();
        ops::close(&ctx, h).unwrap();
        let notices: Vec<reovim_client_api::chrome::messages::Message> =
            reovim_client_region::messages::parse(&bytes).unwrap();
        notices.into_iter().map(|notice| notice.text).collect()
    }

    fn until(&mut self, description: &str, condition: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition(self) {
            assert!(
                Instant::now() < deadline,
                "{description}: {:?}",
                self.notices()
            );
            self.tick();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn command(&mut self, command: &str) {
        self.editor.line(&self.host.own(), command).unwrap();
        self.tui.tick().unwrap();
    }
}

fn commit(rig: &Rig, message: &str) {
    git(rig, &["add", "file"]);
    git(
        rig,
        &[
            "-c",
            "user.name=Native Author",
            "-c",
            "user.email=native@example.test",
            "commit",
            "--quiet",
            "-m",
            message,
        ],
    );
}

#[test]
fn blame_binding_reports_native_metadata_and_uncommitted_lines() {
    let rig = Rig::new("git-blame-message");
    git(&rig, &["init", "--initial-branch=main"]);
    rig.file("file", b"first\nlast\n");
    commit(&rig, "native summary");
    let id = String::from_utf8(git(&rig, &["rev-parse", "HEAD"])).unwrap();
    rig.file("file", b"first\nchanged\n");
    let mut scene = Scene::over(rig, "file");
    typed(&mut scene.tui, "<Space>ghb");
    scene.until("blame first", |s| {
        s.notices().iter().any(|text| {
            text.contains("Native Author") && text.contains("native summary")
        })
    });
    let notices = scene.notices();
    let first =
        notices.iter().find(|text| text.contains("Native Author")).unwrap();
    assert!(first.contains(&id[..8]), "{first}");
    assert!(first.contains("ago"), "{first}");
    assert!(first.starts_with("file:1:"), "{first}");
    typed(&mut scene.tui, "G<Space>ghb");
    scene.until("blame uncommitted", |s| {
        s.notices().iter().any(|text| text == "file:2: Not committed yet")
    });
    assert_eq!(scene.rig.disk("file"), b"first\nchanged\n");
}

#[test]
fn log_pages_filter_and_open_a_readonly_commit_through_public_chrome() {
    let rig = Rig::new("git-log-picker");
    git(&rig, &["init", "--initial-branch=main"]);
    for n in 0..70 {
        rig.file("file", format!("entry {n}\n").as_bytes());
        commit(&rig, &format!("entry-{n:03}"));
    }
    let mut scene = Scene::over(rig, "file");
    typed(&mut scene.tui, "<Space>gl");
    assert!(
        scene.picker().contains("[loading "),
        "{} {:?}",
        scene.editor.message(),
        scene.notices()
    );
    typed(&mut scene.tui, "entry-000");
    scene.until("log late page", |s| !s.picker().contains("[loading "));
    assert!(scene.picker().contains("entry-000"), "{}", scene.picker());
    assert!(!scene.picker().contains("entry-069"));
    typed(&mut scene.tui, "<CR>");
    scene.until("read-only commit view", |s| {
        s.editor.text().contains("diff --git")
    });
    let text = scene.editor.text();
    assert!(text.contains("entry-000"), "{text}");
    assert!(text.contains("file | 1 +"), "{text}");
    assert!(text.contains("+entry 0"), "{text}");
    typed(&mut scene.tui, "x");
    assert_eq!(scene.editor.text(), text);
    assert_eq!(scene.rig.disk("file"), b"entry 69\n");
    scene.command("write");
    assert_eq!(scene.rig.disk("file"), b"entry 69\n");
}

#[test]
fn branch_picker_marks_current_and_cancel_preserves_the_draft() {
    let rig = Rig::new("git-branch-picker");
    git(&rig, &["init", "--initial-branch=main"]);
    rig.file("file", b"original\n");
    commit(&rig, "initial");
    git(&rig, &["branch", "other"]);
    let mut scene = Scene::over(rig, "file");
    typed(&mut scene.tui, "iKept <Esc><Space>gb");
    scene.until("branches", |s| !s.picker().contains("[loading "));
    assert!(
        scene.picker().contains("* heads/main"),
        "{} {} {:?}",
        scene.picker(),
        scene.editor.message(),
        scene.notices()
    );
    assert!(scene.picker().contains("heads/other"));
    typed(&mut scene.tui, "<Esc>");
    scene.tick();
    assert_eq!(scene.picker(), "");
    assert_eq!(scene.editor.text(), "Kept original\n");
    assert_eq!(scene.rig.disk("file"), b"original\n");
    assert_eq!(
        git(&scene.rig, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
}

#[test]
fn moved_draft_discards_pending_blame_and_owner_unload_closes_menu() {
    let rig = Rig::new("git-blame-stale");
    git(&rig, &["init", "--initial-branch=main"]);
    rig.file("file", b"first\n");
    commit(&rig, "must not be attributed to later text");
    let mut scene = Scene::over(rig, "file");
    scene.command("GitBlameLine");
    let own = scene.host.own();
    let root = cell::resolve(&own, ROOT, "/module/git").unwrap();
    let repo = ops::children(&own, root)
        .unwrap()
        .into_iter()
        .find(|rd| {
            ops::info(&own, *rd).unwrap().name.as_deref() != Some("open")
        })
        .unwrap();
    let pending = ops::children(&own, repo)
        .unwrap()
        .into_iter()
        .find(|rd| {
            ops::info(&own, *rd)
                .unwrap()
                .apis
                .contains(&reovim_git_api::result::hash())
        })
        .unwrap();
    typed(&mut scene.tui, "ityped ");
    scene.until("stale blame retired", |s| {
        ops::info(&s.host.own(), pending).is_err()
    });
    assert!(!scene.notices().iter().any(|text| text.contains("Native Author")));
    assert_eq!(scene.editor.text(), "typed first\n");
    typed(&mut scene.tui, "<Esc><Space>gl");
    assert!(scene.picker().contains("[loading "));
    scene.host.unload("git").unwrap();
    scene.tui.tick().unwrap();
    frame(&mut scene.tui);
    assert_eq!(scene.picker(), "");
    assert_eq!(scene.rig.disk("file"), b"first\n");
}
