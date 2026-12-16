//! A real editor and repository for the Git service and refresh tests.

pub mod progress;

use progress::Comparison;
use reovim_client::{
    Host,
    dev::{Clip, Table},
};
use reovim_client_api::looks;
use reovim_git_api::index;
use reovim_host::process::{Program, Service};
use reovim_kernel_interface::{Calls, ModuleId, Rd, Rights, process};
use reovim_plugin_git::Git;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened};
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

pub struct Scene {
    pub rig: Rig,
    pub host: Rc<Host>,
    pub editor: Rc<Editor>,
    pub tui: reovim_client_tui::Tui,
    pub service: Rc<Git>,
    pub module: ModuleId,
    pub requests: Rc<RefCell<Vec<index::Request>>>,
    pub now: u64,
}

impl Scene {
    pub fn new(name: &str, old: &[u8], new: &[u8]) -> Self {
        let rig = Rig::new(name);
        git(&rig, &["init", "--initial-branch=main"]);
        rig.file("file", old);
        git(&rig, &["add", "file"]);
        rig.file("file", new);
        Self::over(rig, "file")
    }

    pub fn over(rig: Rig, file: &str) -> Self {
        Self::with_process(rig, file, |native| Rc::new(native))
    }

    pub fn with_process(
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

    pub fn tick(&mut self) {
        self.now += 1_000_000;
        self.service.tick(&self.host.calls(self.module), self.now).unwrap();
        self.tui.tick().unwrap();
    }

    pub fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        self.tick();
        let work = Comparison::started(self, self.tui.over().unwrap());
        while !work.published() && !work.closed() {
            assert!(
                Instant::now() < deadline,
                "Git presentation never settled"
            );
            std::thread::sleep(Duration::from_millis(1));
            self.tick();
        }
    }

    pub fn signs(&self) -> Vec<(u64, String)> {
        self.signs_for(self.tui.over().unwrap())
    }

    pub fn signs_for(&self, draft: Rd) -> Vec<(u64, String)> {
        self.signs_through(draft, 10000)
    }

    pub fn signs_through(&self, draft: Rd, to: u64) -> Vec<(u64, String)> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let name = ops::info(ctx, draft).unwrap().name.unwrap();
        let rd = cell::resolve(ctx, ROOT, &format!("/self/git/{name}/looks"))
            .unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let reply = looks::Call(&mut ctx, h)
            .signs(looks::Range {
                from: 0,
                to,
                window: reovim_client_api::NONE,
            })
            .unwrap();
        ops::close(ctx, h).unwrap();
        reply.into_iter().map(|sign| (sign.line, sign.glyph)).collect()
    }

    pub fn notices(&self) -> Vec<String> {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/git/messages").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let bytes = ops::read(&ctx, h, 1, 65536).unwrap();
        ops::close(&ctx, h).unwrap();
        let notices: Vec<reovim_client_api::chrome::messages::Message> =
            reovim_client_region::messages::parse(&bytes).unwrap();
        notices.into_iter().map(|notice| notice.text).collect()
    }

    pub fn command(&mut self, command: &str) {
        self.editor.line(&self.host.own(), command).unwrap();
        self.tui.tick().unwrap();
    }
}

pub fn git(rig: &Rig, args: &[&str]) -> Vec<u8> {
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

pub fn commit(rig: &Rig, message: &str) {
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

pub fn plans(name: &str, count: usize) -> Scene {
    Scene::over(plan_files(name, count), "p0")
}

pub fn plan_files(name: &str, count: usize) -> Rig {
    let rig = Rig::new(name);
    git(&rig, &["init", "--initial-branch=main"]);
    for index in 0..count {
        rig.file(&format!("p{index}"), b"original\n");
    }
    git(&rig, &["add", "."]);
    git(
        &rig,
        &[
            "-c",
            "user.name=Editor",
            "-c",
            "user.email=editor@example.test",
            "commit",
            "-qm",
            "plans",
        ],
    );
    for index in 0..count {
        rig.file(&format!("p{index}"), format!("plan {index}\n").as_bytes());
    }
    rig
}

pub fn pin_repositories(
    mut ctx: &dyn Calls,
) -> Vec<reovim_kernel_interface::Handle> {
    use reovim_git_api::git_open;
    use reovim_kernel_interface::Error;
    let directory = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let factory = ctx.open(opener, Rights::WRITE).unwrap();
    let mut held = Vec::new();
    loop {
        match git_open::Call(&mut ctx, factory).open(directory) {
            Ok(repo) => held.push(ctx.open(repo, Rights::READ).unwrap()),
            Err(Error::NoSpace) => break,
            Err(error) => panic!("unexpected repository refusal: {error:?}"),
        }
    }
    ops::close(ctx, factory).unwrap();
    held
}
