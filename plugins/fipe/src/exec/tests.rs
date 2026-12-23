use super::*;
use core::cell::RefCell;
use reovim_kernel_interface::{
    Decl, DriverId, Flags, Handle, Kind, Op, Out, Outcome as Finished, Rd,
    Rights, Token,
};

fn presented(output: reovim_client_api::exec::LineResult) -> String {
    let mut bytes = output.output;
    bytes.extend(output.diagnostics.as_bytes());
    bytes.extend(output.fault.as_bytes());
    String::from_utf8(bytes).unwrap()
}

struct Tracked<'a> {
    ctx: &'a dyn Calls,
    open: RefCell<Vec<Handle>>,
}

impl Calls for Tracked<'_> {
    fn register(
        &self,
        driver: DriverId,
        parent: Rd,
        name: Option<&str>,
    ) -> Result<Rd, Error> {
        self.ctx.register(driver, parent, name)
    }
    fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error> {
        self.ctx.name(rd, name)
    }
    fn report(&self, rd: Rd, flags: Flags, apis: &[Decl]) -> Result<(), Error> {
        self.ctx.report(rd, flags, apis)
    }
    fn unregister(&self, rd: Rd) -> Result<(), Error> {
        self.ctx.unregister(rd)
    }
    fn changed(&self, rd: Rd, kind: Kind) -> Result<(), Error> {
        self.ctx.changed(rd, kind)
    }
    fn done(&self, token: Token, result: Finished) -> Result<(), Error> {
        self.ctx.done(token, result)
    }
    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
        let h = self.ctx.open(rd, rights)?;
        self.open.borrow_mut().push(h);
        Ok(h)
    }
    fn submit(&self, op: Op) -> reovim_kernel_interface::Reply<Out> {
        let closing = match &op {
            Op::Close { h } => Some(*h),
            _ => None,
        };
        let reply = self.ctx.submit(op);
        if let Some(h) = closing {
            assert!(matches!(
                reply,
                reovim_kernel_interface::Reply::Ready(Ok(_))
            ));
            self.open.borrow_mut().retain(|open| *open != h);
        }
        reply
    }
}

#[test]
fn declarations_load() {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../../../../sdk/rust/resources.fipe"))
        .unwrap();
    for api in apis() {
        let name = format!("{}.{}", api.home, api.decl.api);
        declarations
            .module(&name, &api.text)
            .unwrap_or_else(|errors| panic!("{name}: {errors:?}"));
    }
    for (name, text) in [
        (
            "client.picker",
            include_str!("../../../../clients/core/api/client.picker.fipe"),
        ),
        (
            "client.pick_owner",
            include_str!("../../../../clients/core/api/client.pick_owner.fipe"),
        ),
        (
            "client.keymap",
            include_str!("../../../../clients/core/api/client.keymap.fipe"),
        ),
        (
            "client.whichkey",
            include_str!("../../../../clients/core/api/client.whichkey.fipe"),
        ),
        (
            "client.view_options",
            include_str!(
                "../../../../clients/core/api/client.view_options.fipe"
            ),
        ),
        (
            "client.rows",
            include_str!("../../../../clients/core/api/client.rows.fipe"),
        ),
        (
            "client.theme",
            include_str!("../../../../clients/core/api/client.theme.fipe"),
        ),
    ] {
        declarations.module(name, text).unwrap();
    }
    let mut session = fipe::session::Session::new(declarations);
    let source = concat!(
        "use git.git_memory\n",
        "use client.picker\nuse client.pick_owner\n",
        "use client.keymap\nuse client.whichkey\n",
        "use client.view_options\nuse client.rows\nuse client.theme\n1",
    );
    let fipe::embed::Outcome::Done(report) = session.line(source) else {
        panic!("imports need no resource calls");
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert!(report.unit.is_some());
}

#[test]
fn git_memory_keeps_the_providers_record_type() {
    use reovim_sdk::Typed;
    let memory = reovim_git_api::git_memory::Memory::ty();
    assert_eq!(declared_type("git.git_memory", "Memory"), Ok(memory));
}

#[test]
fn done_host_fault_and_budget_close_every_handle() {
    let rig = reovim_rig::Rig::new("fipe-handles");
    let host = rig.host();
    let ctx = host.own();
    let tracked = Tracked { ctx: &ctx, open: RefCell::new(Vec::new()) };
    let cases = [
        (
            concat!(
                "use text.open\n",
                "text.open.new (text.open.at \"/module/text/open\")\n",
                "\"done\""
            ),
            "done",
            1000,
        ),
        (
            "use text.open\ntext.open.at \"/module/text/missing\"",
            "text.open.at: Invalid",
            1000,
        ),
        (
            concat!(
                "use text.open\n",
                "h = text.open.at \"/module/text/open\"\n",
                "loop: I64 -> I64 = n => loop (n + 1)\nloop 0"
            ),
            "budget is exhausted",
            1000,
        ),
    ];
    for (text, expected, budget) in cases {
        let mut executor = Executor::new(
            "/self/test",
            alloc::rc::Rc::default(),
            crate::exec::declarations().unwrap(),
        )
        .unwrap();
        let (_, output) =
            executor.run(&tracked, "/test.fipe", text, budget).unwrap();
        let output = presented(output);
        assert!(output.contains(expected), "{output}");
        assert!(tracked.open.borrow().is_empty(), "{output}");
        let (_, output) =
            executor.run(&tracked, "/next.fipe", "42", 1000).unwrap();
        let output = presented(output);
        assert_eq!(output, "42\n");
    }
}

#[test]
fn imports_resolve_beside_the_file_and_errors_use_that_source() {
    let rig = reovim_rig::Rig::new("fipe-import");
    rig.file("helper.fipe", b"pub greet: String -> String = name => name\n");
    let host = rig.host();
    let ctx = host.own();
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (_, output) = executor
        .run(
            &ctx,
            "/module/fs/root/main.fipe",
            "use helper\nhelper.greet \"neighbor\"",
            1000,
        )
        .unwrap();
    let output = presented(output);
    assert_eq!(output, "neighbor\n");
    rig.file("bad.fipe", b"pub bad: I64 = True\n");
    let (_, output) = executor
        .run(&ctx, "/module/fs/root/main.fipe", "use bad", 1000)
        .unwrap();
    let output = presented(output);
    assert!(output.contains("bad.fipe:1:"), "{output}");
    assert!(output.contains("expected I64, found Bool"), "{output}");
    let (_, output) = executor
        .run(
            &ctx,
            "/module/fs/root/main.fipe",
            "use helper\nhelper.hidden",
            1000,
        )
        .unwrap();
    let output = presented(output);
    assert!(output.contains("no such member"), "{output}");
    let diagnostic = Diagnostic::Compile {
        span: fipe::token::Span::default(),
        what: fipe::check::Evaluated::Demand,
        reason: fipe::value::Reason::Message("first\nsecond".into()),
    };
    assert_eq!(
        diagnostic_line(&ctx, "/compile.fipe", "", &diagnostic),
        "/compile.fipe:1:1: first\\nsecond\n"
    );
}

#[derive(Default)]
struct Counting {
    opens: core::cell::Cell<usize>,
    calls: core::cell::Cell<usize>,
    closes: core::cell::Cell<usize>,
}

impl reovim_kernel_interface::Module for Counting {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(
            rd,
            Flags::READ.union(Flags::WRITE),
            &[reovim_text_api::open::decl()],
        )
    }
}

impl reovim_kernel_interface::Driver for Counting {
    fn open(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        self.opens.set(self.opens.get() + 1);
        reovim_kernel_interface::Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        h: u64,
        _: reovim_kernel_interface::Hash,
        _: u16,
        _: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        self.calls.set(self.calls.get() + 1);
        reovim_kernel_interface::Reply::ok(reovim_sdk::encode(&Rd(h)))
    }

    fn close(
        &self,
        _: &dyn Calls,
        _: u64,
    ) -> reovim_kernel_interface::Reply<()> {
        self.closes.set(self.closes.get() + 1);
        reovim_kernel_interface::Reply::ok(())
    }
}

#[test]
fn calls_reuse_the_handle_at_opened() {
    let rig = reovim_rig::Rig::new("fipe-handle-reuse");
    let host = rig.host();
    let driver = alloc::rc::Rc::new(Counting::default());
    host.load("counted", driver.clone(), alloc::vec![driver.clone()]).unwrap();
    let ctx = host.own();
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (report, output) = executor
        .run(
            &ctx,
            "/reuse.fipe",
            concat!(
                "use text.open\n",
                "h = text.open.at \"/self/counted/open\"\n",
                "text.open.new h\ntext.open.new h",
            ),
            1000,
        )
        .unwrap();
    let output = presented(output);
    assert!(report.unit.is_some(), "{output}");
    assert_eq!(driver.opens.get(), 1, "one at, no opens at calls");
    assert_eq!(driver.calls.get(), 2);
    assert_eq!(driver.closes.get(), 1);
}

#[test]
fn a_typed_resolver_fault_closes_run_handles_and_can_run_again() {
    let rig = reovim_rig::Rig::new("fipe-resolver-handles");
    let host = rig.host();
    let ctx = host.own();
    let tracked = Tracked { ctx: &ctx, open: RefCell::new(Vec::new()) };
    let source = concat!(
        "use client.resolver\n",
        "use text.open\n",
        "loop: U64 -> resolver.Outcome = n => loop (n + 1)\n",
        "pub resolve: resolver.Input -> resolver.Outcome = input => {\n",
        "    if input.press.key == 120 {\n",
        "        _ = text.open.at \"/module/text/open\"\n",
        "        loop 0\n",
        "    } else { resolver.Insert input.press.key }\n",
        "}\n",
    );
    let path = "/module/fs/root/insert.fipe";
    rig.file("insert.fipe", source.as_bytes());
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (report, output) = executor.load(&tracked, path, source, 1000).unwrap();
    let output = presented(output);
    assert!(report.unit.is_some(), "{output}");
    let exports =
        crate::export::exports(&executor.session, path, "insert", source)
            .unwrap();
    let source = cell::resolve(&tracked, ROOT, "/module/text/open").unwrap();
    let input = |key| reovim_client_api::resolver::Input {
        press: reovim_client_api::keyboard::Press { key, when: 1, source },
        origin: reovim_client_api::origin::TYPED,
        released: false,
    };
    let failed = executor.invoke(
        &tracked,
        &exports[0],
        &reovim_sdk::encode(&input(120)),
        1000,
    );
    assert_eq!(failed, Err(Error::Invalid));
    assert!(tracked.open.borrow().is_empty());
    let next = executor
        .invoke(&tracked, &exports[0], &reovim_sdk::encode(&input(122)), 1000)
        .unwrap();
    let next: reovim_client_api::resolver::Outcome =
        reovim_sdk::decode(&next).unwrap();
    assert_eq!(next, reovim_client_api::resolver::Outcome::Insert(122));
    assert!(tracked.open.borrow().is_empty());
}

#[test]
fn an_ended_run_resource_cannot_be_used_or_alias_another_resource() {
    let rig = reovim_rig::Rig::new("fipe-ended-resource");
    let host = rig.host();
    let first = alloc::rc::Rc::new(Counting::default());
    let second = alloc::rc::Rc::new(Counting::default());
    host.load("first", first.clone(), alloc::vec![first.clone()]).unwrap();
    host.load("second", second.clone(), alloc::vec![second.clone()]).unwrap();
    let ctx = host.own();
    let tracked = Tracked { ctx: &ctx, open: RefCell::new(Vec::new()) };
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (report, output) = executor
        .run(
            &tracked,
            "/first.fipe",
            "use text.open\nh = text.open.at \"/self/first/open\"",
            1000,
        )
        .unwrap();
    let output = presented(output);
    assert!(report.unit.is_some(), "{output}");
    assert!(tracked.open.borrow().is_empty());
    let (_, output) = executor
        .run(&tracked, "/second.fipe", "text.open.new h", 1000)
        .unwrap();
    let output = presented(output);
    assert!(
        output.contains("the resource belongs to a run that has ended"),
        "{output}"
    );
    assert!(tracked.open.borrow().is_empty());
    let (_, output) = executor
        .run(
            &tracked,
            "/third.fipe",
            concat!(
                "_ = text.open.at \"/self/second/open\"\n",
                "text.open.new h",
            ),
            1000,
        )
        .unwrap();
    let output = presented(output);
    assert!(
        output.contains("the resource belongs to a run that has ended"),
        "{output}"
    );
    assert!(tracked.open.borrow().is_empty());
    assert_eq!(first.calls.get(), 0, "the expired target was not called");
    assert_eq!(second.calls.get(), 0, "a fresh resource was not substituted");
}

#[test]
fn sequential_lines_keep_values_and_withdraw_only_faulting_bindings() {
    let rig = reovim_rig::Rig::new("fipe-session-values");
    let host = rig.host();
    let ctx = host.own();
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (report, output) =
        executor.run(&ctx, "/first.fipe", "kept = 40", 1000).unwrap();
    let output = presented(output);
    assert!(report.unit.is_some(), "{output}");
    let (_, output) =
        executor.run(&ctx, "/second.fipe", "kept + 2", 1000).unwrap();
    let output = presented(output);
    assert_eq!(output, "42\n");
    let (report, output) = executor
        .run(
            &ctx,
            "/fault.fipe",
            "loop: I64 -> I64 = n => loop (n + 1)\nbad = loop 0",
            100,
        )
        .unwrap();
    let output = presented(output);
    assert!(report.unit.is_none(), "{output}");
    assert!(output.contains("budget is exhausted"), "{output}");
    assert!(executor.session.withdrawn("bad"));
    let (_, output) =
        executor.run(&ctx, "/next.fipe", "kept + 3", 1000).unwrap();
    let output = presented(output);
    assert_eq!(output, "43\n");
    let (report, output) =
        executor.run(&ctx, "/missing.fipe", "bad", 1000).unwrap();
    let output = presented(output);
    assert!(report.unit.is_none(), "{output}");
    assert!(output.contains("unknown name"), "{output}");
}

#[test]
fn tetromino_rules_run_in_fipe() {
    let rig = reovim_rig::Rig::new("fipe-tetromino-rules");
    let host = rig.host();
    let ctx = host.own();
    let source = include_str!("../../../tetromino/tetromino.fipe");
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (_, output) =
        executor.run(&ctx, "/tetromino.fipe", source, 1_000_000).unwrap();
    let output = presented(output);
    assert!(output.is_empty(), "{output}");
    let fixtures = concat!(
        "almost = map (i => if (i < 150 || (i >= 153 && i <= 156)) ",
        "{ 0 } else { 1 }) (indices 160)\n",
        "single = Game { board: almost, piece: 0, turn: 0, x: 3, ",
        "y: 0, cleared: 0, over: False }\n",
        "pair = map (i => if (i < 140 || i % 10 == 4 || ",
        "i % 10 == 5) { 0 } else { 1 }) (indices 160)\n",
        "double = Game { board: pair, piece: 1, turn: 0, x: 3, ",
        "y: 0, cleared: 0, over: False }\n",
        "blocked = map (i => if i == 4 { 1 } else { 0 }) ",
        "(indices 160)\n",
        "last = Game { board: blocked, piece: 0, turn: 0, x: 3, ",
        "y: 0, cleared: 0, over: False }",
    );
    let (_, output) =
        executor.run(&ctx, "/fixtures.fipe", fixtures, 1_000_000).unwrap();
    let output = presented(output);
    assert!(output.is_empty(), "{output}");
    for (expression, expected) in [
        ("fits fresh", "True\n"),
        ("rotate 3 4 (0, 1)", "(0, 1)\n"),
        ("fits (placed fresh -1 0 0)", "False\n"),
        ("(step (placed fresh 0 0 0) \"left\").x", "0\n"),
        ("(step single \"drop\").cleared", "1\n"),
        ("(step single \"drop\").board == empty", "True\n"),
        ("(step double \"drop\").cleared", "2\n"),
        ("(step double \"drop\").board == empty", "True\n"),
        ("(step last \"drop\").over", "True\n"),
        ("(step (step last \"drop\") \"left\").x", "3\n"),
        ("(step fresh \"left\").x", "2\n"),
        ("(step fresh \"left\").y", "1\n"),
        ("(step fresh \"rotate\").turn", "1\n"),
        ("(step fresh \"drop\").piece", "1\n"),
        (
            "row (step fresh \"drop\").board 15",
            "[0, 0, 0, 1, 1, 1, 1, 0, 0, 0]\n",
        ),
        ("(encode (decode (encode fresh))) == (encode fresh)", "True\n"),
    ] {
        let (_, output) =
            executor.run(&ctx, "/rules.fipe", expression, 1_000_000).unwrap();
        let output = presented(output);
        assert_eq!(output, expected, "{expression}");
    }
}

#[test]
fn tetromino_rejects_invalid_persisted_state() {
    let rig = reovim_rig::Rig::new("fipe-tetromino-state");
    let host = rig.host();
    let ctx = host.own();
    let source = include_str!("../../../tetromino/tetromino.fipe");
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (_, output) =
        executor.run(&ctx, "/tetromino.fipe", source, 1_000_000).unwrap();
    let output = presented(output);
    assert!(output.is_empty(), "{output}");
    for bad in [
        "decode \"broken\"",
        "decode \"0 0 3 0 0 0\"",
        "decode (replace \"0\" \"9\" (encode fresh))",
    ] {
        let (_, output) =
            executor.run(&ctx, "/state.fipe", bad, 1_000_000).unwrap();
        let output = presented(output);
        assert!(output.contains("invalid tetromino.state"), "{output}");
    }
}

#[test]
fn unknown_names_include_their_spelling_in_units_and_imports() {
    let rig = reovim_rig::Rig::new("fipe-unknown-spelling");
    rig.file("missing.fipe", b"pub value = absent\n");
    let host = rig.host();
    let ctx = host.own();
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    let (_, result) = executor
        .run(&ctx, "/module/fs/root/main.fipe", "value = unbound", 1000)
        .unwrap();
    assert!(result.diagnostics.contains("unknown name: unbound"), "{result:?}");
    let (_, result) = executor
        .run(&ctx, "/module/fs/root/main.fipe", "use missing", 1000)
        .unwrap();
    assert!(result.diagnostics.contains("missing.fipe:1:"), "{result:?}");
    assert!(result.diagnostics.contains("unknown name: absent"), "{result:?}");
}

#[test]
fn interrupt_closes_live_host_handles_and_keeps_the_machine_reusable() {
    let rig = reovim_rig::Rig::new("fipe-interrupt-handles");
    let host = rig.host();
    let ctx = host.own();
    let tracked = Tracked { ctx: &ctx, open: RefCell::new(Vec::new()) };
    let mut executor = Executor::new(
        "/self/test",
        alloc::rc::Rc::default(),
        declarations().unwrap(),
    )
    .unwrap();
    let mut run = executor
        .prepare(
            &tracked,
            "/self/test",
            concat!(
                "use text.open\n",
                "handle = text.open.at /module/text/open\n",
                "loop: I64 -> I64 = n => loop (n + 1)\nloop 0",
            ),
            None,
            1_000_000,
            false,
        )
        .unwrap();
    for _ in 0..100 {
        assert!(!executor.advance(&tracked, &mut run).unwrap());
    }
    assert!(!tracked.open.borrow().is_empty());
    executor.interrupt(&tracked, run);
    assert!(tracked.open.borrow().is_empty());
    let next = executor.line(&tracked, "", "6 * 7", 1_000_000).unwrap();
    assert_eq!(next.output, b"42\n");
    assert!(tracked.open.borrow().is_empty());
}
