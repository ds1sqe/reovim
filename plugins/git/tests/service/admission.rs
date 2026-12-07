use super::*;

#[test]
fn hidden_files_keep_their_text_and_recover_their_git_signs() {
    let mut scene = plans("git-many-files", 64);
    typed(&mut scene.tui, "iDRAFT <Esc>");
    assert_signed(&mut scene, "DRAFT plan 0");
    for index in 1..64 {
        scene.command(&format!("edit p{index}"));
        scene.tick();
    }
    assert_signed(&mut scene, "plan 63");
    scene.command("edit p0");
    assert_signed(&mut scene, "DRAFT plan 0");
    assert_eq!(scene.rig.disk("p0"), b"plan 0\n");
    typed(&mut scene.tui, ":w<CR>");
    reovim_rig::finish_write(&scene.host, &mut scene.tui);
    assert_eq!(scene.rig.disk("p0"), b"DRAFT plan 0\n");
    assert!(matches!(
        typed(&mut scene.tui, ":qa<CR>"),
        reovim_client_tui::Step::Quit(0)
    ));
}

#[test]
fn ordinary_switches_leave_repository_admission_to_idle() {
    let mut scene = plans("git-idle-open", 2);
    let host = scene.host.clone();
    let ctx = host.own();
    let root = cell::resolve(&ctx, ROOT, "/module/git").unwrap();
    let open = ops::lookup(&ctx, root, "open").unwrap();
    for (keys, content) in
        [(":e p1<CR>", "plan 1"), (":bn<CR>", "plan 0"), ("<C-^>", "plan 1")]
    {
        typed(&mut scene.tui, keys);
        let drawn = frame(&mut scene.tui);
        assert!(drawn.lines.iter().any(|line| line.trim() == content));
        assert_eq!(ops::children(&ctx, root).unwrap(), [open]);
    }
    assert_signed(&mut scene, "plan 1");
}

#[test]
fn hiding_a_file_keeps_its_marks_and_releases_the_automatic_query() {
    let mut scene = plans("git-hidden-comparison", 2);
    assert_signed(&mut scene, "plan 0");
    let host = scene.host.clone();
    let ctx = host.own();
    let git = cell::resolve(&ctx, ROOT, "/module/git").unwrap();
    let repo = offering(&ctx, git, reovim_git_api::repository::hash()).unwrap();
    let results = || ops::children(&ctx, repo).unwrap();
    let installed =
        offering(&ctx, repo, reovim_git_api::result::hash()).unwrap();
    scene.now += 2_000_000_000;
    scene.tick();
    let pending = results().into_iter().find(|&rd| rd != installed).unwrap();
    scene.command("edit p1");
    scene.tick();
    assert!(ops::info(&ctx, pending).is_err());
    assert_eq!(results(), [installed]);
    scene.command("edit p0");
    assert_eq!(scene.signs(), [(0, String::from("~"))]);
    assert_eq!(results(), [installed]);
    scene.tick();
    assert_eq!(results(), [installed]);
    scene.now += 1_000_000_000;
    scene.tick();
    let next = results().into_iter().find(|&rd| rd != installed).unwrap();
    assert_ne!(next, pending);
}

fn offering(
    ctx: &dyn Calls,
    parent: reovim_kernel_interface::Rd,
    api: reovim_kernel_interface::Hash,
) -> Option<reovim_kernel_interface::Rd> {
    ops::children(ctx, parent)
        .unwrap()
        .into_iter()
        .find(|&rd| ops::info(ctx, rd).unwrap().apis.contains(&api))
}

fn assert_signed(scene: &mut Scene, text: &str) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        scene.tick();
        let drawn = frame(&mut scene.tui);
        if drawn.lines.iter().any(|line| {
            line.trim_start()
                .strip_prefix('~')
                .is_some_and(|rest| rest.trim() == text)
        }) {
            return;
        }
        assert!(Instant::now() < until, "missing sign for {text}: {drawn:?}");
        std::thread::yield_now();
    }
}

fn plans(name: &str, count: usize) -> Scene {
    Scene::over(plan_files(name, count), "p0")
}

fn plan_files(name: &str, count: usize) -> Rig {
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

fn current_git(scene: &Scene) -> reovim_kernel_interface::Rd {
    let ctx = scene.host.own();
    let name =
        ops::info(&ctx, scene.tui.over().unwrap()).unwrap().name.unwrap();
    cell::resolve(&ctx, ROOT, &format!("/self/git/{name}")).unwrap()
}

#[test]
fn recently_shown_files_keep_their_git_presentations() {
    let mut scene = plans("git-alternate", 9);
    scene.tick();
    let first = current_git(&scene);
    scene.command("edit p1");
    scene.tick();
    let second = current_git(&scene);
    scene.command("edit p2");
    scene.tick();
    let oldest = current_git(&scene);
    for file in ["p3", "p4", "p5", "p6", "p7"] {
        scene.command(&format!("edit {file}"));
        scene.tick();
    }
    for command in ["new", "ls"] {
        typed(&mut scene.tui, &format!(":{command}<CR>"));
        scene.tick();
        assert!(ops::info(&scene.host.own(), oldest).is_ok());
        typed(&mut scene.tui, ":q<CR>");
        assert_eq!(scene.editor.text(), "plan 7\n");
    }
    // Already-admitted views can alternate between two idle turns.
    for file in ["p0", "p1", "p0", "p1", "p8"] {
        scene.command(&format!("edit {file}"));
        frame(&mut scene.tui);
    }
    scene.tick();
    assert!(ops::info(&scene.host.own(), oldest).is_err());
    scene.command("edit p0");
    assert_eq!(current_git(&scene), first);
    scene.command("edit p1");
    assert_eq!(current_git(&scene), second);
}

#[test]
fn a_waiting_shown_file_gets_signs_after_a_hidden_blame_finishes() {
    let mut scene = plans("git-busy-slot", 9);
    scene.tui.frame(200, 100).unwrap();
    scene.tick();
    for i in 1..=8 {
        scene.command(&format!("vsplit p{i}"));
        typed(&mut scene.tui, "<C-w>=");
        scene.tick();
        assert_eq!(scene.editor.text(), format!("plan {i}\n"));
    }
    typed(&mut scene.tui, ":GitBlameLine<CR>");
    assert_eq!(scene.editor.message(), "GitBlameLine: NoSpace");
    scene.command("quit");
    assert_eq!(scene.editor.text(), "plan 7\n");
    scene.command("GitBlameLine");
    scene.command("edit p8");
    typed(&mut scene.tui, ":GitBlameLine<CR>");
    assert_eq!(scene.editor.message(), "GitBlameLine: NoSpace");
    let until = Instant::now() + Duration::from_secs(10);
    while scene.signs().is_empty() {
        scene.tick();
        assert!(Instant::now() < until, "waiting for p8");
        std::thread::yield_now();
    }
    assert_eq!(scene.signs(), [(0, String::from("~"))]);
    assert!(
        scene
            .notices()
            .iter()
            .any(|message| message == "p7:1: Not committed yet")
    );
}

#[test]
fn provider_pressure_is_reported_and_the_waiting_file_recovers() {
    use reovim_git_api::git_open;
    use reovim_kernel_interface::Error;
    let mut scene = plans("git-provider-pressure", 2);
    let host = scene.host.clone();
    let ctx = host.own();
    let directory = cell::resolve(&ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(&ctx, ROOT, "/module/git/open").unwrap();
    let factory = ctx.open(opener, Rights::WRITE).unwrap();
    let mut held = Vec::new();
    loop {
        match git_open::Call(&mut (&ctx as &dyn Calls), factory).open(directory)
        {
            Ok(repo) => held.push(ctx.open(repo, Rights::READ).unwrap()),
            Err(Error::NoSpace) => break,
            Err(error) => panic!("unexpected repository refusal: {error:?}"),
        }
    }
    scene.command("edit p1");
    scene.tick();
    assert!(
        scene.notices().iter().any(|text| text == "discover Git p1: NoSpace")
    );
    assert_eq!(scene.signs(), []);
    typed(&mut scene.tui, ":GitBranches<CR>");
    assert_eq!(scene.editor.message(), "GitBranches: NoSpace");
    ops::shut(&ctx, &held);
    ops::close(&ctx, factory).unwrap();
    assert_signed(&mut scene, "plan 1");
}

#[test]
fn overdue_return_starts_alongside_the_other_split() {
    check_return("git-overdue-return", true);
}

#[test]
fn quick_return_gets_priority_when_its_comparison_becomes_due() {
    check_return("git-quick-return", false);
}

fn check_return(name: &str, overdue: bool) {
    let mut scene = plans(name, 3);
    assert_signed(&mut scene, "plan 0");
    let host = scene.host.clone();
    let ctx = host.own();
    let root = cell::resolve(&ctx, ROOT, "/module/git").unwrap();
    let other =
        offering(&ctx, root, reovim_git_api::repository::hash()).unwrap();
    let repos = ops::children(&ctx, root).unwrap();
    scene.command("split p1");
    assert_signed(&mut scene, "plan 1");
    let returning = new_child(&ctx, root, &repos);
    scene.command("edit p2");
    scene.tick();
    git(&scene.rig, &["add", "p1"]);
    if overdue {
        scene.now += 2_000_000_000;
    }
    scene.command("edit p1");
    if !overdue {
        scene.tick();
        assert!(scene.settled());
        scene.now += 2_000_000_000;
    }
    assert_eq!(scene.signs(), [(0, String::from("~"))]);
    let kept = ops::children(&ctx, other).unwrap();
    let installed = ops::children(&ctx, returning).unwrap();
    scene.tick();
    assert!(!scene.settled());
    assert_ne!(ops::children(&ctx, other).unwrap(), kept);
    finish_comparison(&ctx, new_child(&ctx, returning, &installed));
    // The ready result needs one turn to read its page and one to publish.
    scene.tick();
    scene.tick();
    assert_eq!(scene.signs(), [], "p1 still shows its stale sign");
    assert!(scene.settled());
}

fn new_child(ctx: &dyn Calls, parent: Rd, previous: &[Rd]) -> Rd {
    ops::children(ctx, parent)
        .unwrap()
        .into_iter()
        .find(|rd| !previous.contains(rd))
        .unwrap()
}

fn finish_comparison(mut ctx: &dyn Calls, rd: Rd) {
    // Drive native Git to completion without spending a Plugin turn.
    let h = ctx.open(rd, Rights::READ).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let state = reovim_git_api::result::Call(&mut ctx, h).state().unwrap();
        if state.ready {
            assert!(state.error.is_empty(), "{}", state.error);
            break;
        }
        assert!(Instant::now() < until, "Git comparison did not finish");
        std::thread::yield_now();
    }
    ops::close(ctx, h).unwrap();
}

#[test]
fn a_file_in_another_tab_yields_its_slot_and_recovers_its_signs() {
    let mut scene = plans("git-tab-hidden", 9);
    assert_signed(&mut scene, "plan 0");
    let first = current_git(&scene);
    scene.command("tabnew p1");
    scene.tick();
    for index in 2..=8 {
        scene.command(&format!("edit p{index}"));
        scene.tick();
    }
    assert_signed(&mut scene, "plan 8");
    assert!(ops::info(&scene.host.own(), first).is_err());
    scene.command("tabprevious");
    assert_eq!(scene.editor.text(), "plan 0\n");
    assert_eq!(scene.signs(), []);
    assert_signed(&mut scene, "plan 0");
}

#[test]
fn retired_files_free_their_slots_before_shown_files_are_admitted() {
    let mut scene = plans("git-reap-first", 9);
    assert_signed(&mut scene, "plan 0");
    let kept = current_git(&scene);
    for index in 1..=7 {
        scene.command(&format!("edit p{index}"));
        scene.tick();
    }
    let retired = current_git(&scene);
    let draft = scene.tui.over().unwrap();
    let host = scene.host.clone();
    let ctx = host.own();
    let name = ops::info(&ctx, draft).unwrap().name.unwrap();
    scene.command("edit p8");
    scene.command(&format!("bd {name}"));
    assert!(ops::info(&ctx, draft).is_err());
    scene.tick();
    assert!(ops::info(&ctx, retired).is_err());
    assert!(ops::info(&ctx, kept).is_ok());
    assert_signed(&mut scene, "plan 8");
}

#[test]
fn repeated_returns_allow_another_shown_file_to_refresh() {
    let mut scene = plans("git-return-rotation", 4);
    scene.tick();
    scene.command("split p1");
    assert_signed(&mut scene, "plan 1");
    let other = scene.tui.over().unwrap();
    scene.command("split p2");
    assert_signed(&mut scene, "plan 2");
    scene.command("edit p3");
    assert_signed(&mut scene, "plan 3");
    git(&scene.rig, &["add", "p1"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    for file in ["p2", "p3"].into_iter().cycle() {
        scene.command(&format!("edit {file}"));
        scene.now += 2_000_000_000;
        scene.tick();
        if scene.signs_for(other).is_empty() {
            return;
        }
        assert!(Instant::now() < deadline, "p1 kept its stale sign");
    }
}

struct HoldFile {
    native: Service,
    hold: Rc<Cell<bool>>,
    entered: Rc<Cell<bool>>,
}

impl process::Processes for HoldFile {
    fn spawn(
        &self,
        request: process::Request,
    ) -> Result<Box<dyn process::Process>, process::Error> {
        if self.hold.get() && request.args.iter().any(|arg| arg == b"p1") {
            self.entered.set(true);
            return Ok(Box::new(Pending));
        }
        self.native.spawn(request)
    }
}

struct Pending;

impl process::Process for Pending {
    fn wait(&mut self) -> process::Status {
        process::Status::Running
    }

    fn read(
        &mut self,
        _: process::Stream,
        _: u32,
    ) -> Result<process::Read, process::Error> {
        Ok(process::Read::Pending)
    }

    fn write(&mut self, _: &[u8]) -> Result<bool, process::Error> {
        Ok(true)
    }

    fn close_stdin(&mut self) -> Result<bool, process::Error> {
        Ok(true)
    }

    fn cancel(&mut self) {}
}

#[test]
fn a_pending_return_allows_another_shown_file_to_refresh() {
    let rig = plan_files("git-pending-return", 3);
    let hold = Rc::new(Cell::new(false));
    let entered = Rc::new(Cell::new(false));
    let mut scene = Scene::with_process(rig, "p0", |native| {
        Rc::new(HoldFile {
            native,
            hold: hold.clone(),
            entered: entered.clone(),
        })
    });
    assert_signed(&mut scene, "plan 0");
    let other = scene.tui.over().unwrap();
    scene.command("split p1");
    assert_signed(&mut scene, "plan 1");
    scene.command("edit p2");
    scene.tick();
    hold.set(true);
    scene.now += 2_000_000_000;
    scene.command("edit p1");
    scene.until("p1 comparison waiting on Git", |_| entered.get());
    git(&scene.rig, &["add", "p0"]);
    scene.now += 2_000_000_000;
    scene.until("p0 clears its stale sign", |s| s.signs_for(other).is_empty());
    assert!(!scene.settled());
}
