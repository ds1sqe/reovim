//! Independent callers own independent executor output cells.

use reovim_client_api::exec;
use reovim_kernel_interface::{Calls, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};

#[test]
fn each_source_call_keeps_its_own_output_until_read() {
    let rig = Rig::new("fipe-output-isolation");
    rig.file("one.fipe", b"1\n");
    rig.file("two.fipe", b"2\n");
    let host = rig.scripted();
    let mut ctx: &dyn Calls = &host.own();
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let one = exec::Call(&mut ctx, h)
        .source(exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/one.fipe".into(),
        })
        .unwrap();
    let two = exec::Call(&mut ctx, h)
        .source(exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/two.fipe".into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(read_line(ctx, two).output, b"2\n");
    assert_eq!(read_line(ctx, one).output, b"1\n");
    assert!(ops::info(ctx, one).is_err());
    assert!(ops::info(ctx, two).is_err());
}

fn read_line(
    ctx: &dyn Calls,
    rd: reovim_kernel_interface::Rd,
) -> exec::LineResult {
    reovim_sdk::decode(&ops::bytes(ctx, rd).unwrap()).unwrap()
}

fn decoded(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes).unwrap()
}

fn line(ctx: &dyn Calls, surface: &str, text: &str) -> exec::LineResult {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller = ctx;
    let output = exec::Call(&mut caller, h)
        .line(exec::Line {
            label: String::new(),
            surface: surface.into(),
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    reovim_sdk::decode(&ops::bytes(ctx, output).unwrap()).unwrap()
}

#[test]
fn surfaces_keep_bindings_and_source_uses_its_explicit_surface() {
    let rig = Rig::new("fipe-surfaces");
    rig.file("binding.fipe", b"kept = 40");
    let host = rig.scripted();
    let colon = reovim_sdk::env::surface();
    host.load("colon", colon.module, colon.drivers).unwrap();
    let ctx = host.own();
    assert_eq!(line(&ctx, "/self/colon", "kept = 7").tier, 0);
    assert_eq!(line(&ctx, "/self/term", "kept").tier, 2);
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let output = exec::Call(&mut caller, h)
        .source(exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/binding.fipe".into(),
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(read_line(&ctx, output).output, b"");
    assert_eq!(decoded(&line(&ctx, "/self/term", "kept + 2").output), "42\n");
    assert_eq!(decoded(&line(&ctx, "/self/colon", "kept + 2").output), "9\n");
    assert_eq!(decoded(&line(&ctx, "/self/colon/.", "kept + 2").output), "9\n");
}

#[test]
fn cached_declarations_keep_imports_specific_to_each_surface() {
    let rig = Rig::new("fipe-cached-imports");
    let host = rig.scripted();
    let vim = reovim_sdk::env::surface();
    host.load("vim", vim.module, vim.drivers).unwrap();
    let ctx = host.own();
    assert_eq!(line(&ctx, "/self/term", "kept = 7").tier, 0);
    assert_eq!(
        line(&ctx, "/self/term", r#"binding = keys => bind keys "unused""#)
            .tier,
        2
    );
    assert_eq!(
        line(&ctx, "/self/vim", r#"binding = keys => bind keys "unused""#).tier,
        0
    );
    assert_eq!(line(&ctx, "/self/vim", "kept").tier, 2);
    assert_eq!(line(&ctx, "/self/term", "binding").tier, 2);
    assert_eq!(line(&ctx, "/self/term", "kept").output, b"7\n");
}

#[test]
fn refused_lines_run_nothing_and_faults_have_a_separate_tier() {
    let rig = Rig::new("fipe-tiers");
    rig.file("unchanged", b"original");
    let host = rig.scripted();
    let ctx = host.own();
    let refused = line(
        &ctx,
        "/self/term",
        concat!(
            "\"changed\" | put /module/fs/root/unchanged\n",
            "bad: I64 = True"
        ),
    );
    assert_eq!(refused.tier, 2);
    assert!(refused.diagnostics.contains("/self/term:2:"));
    assert!(refused.diagnostics.contains("expected I64, found Bool"));
    assert_eq!(refused.fault, "");
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/unchanged").unwrap();
    assert_eq!(ops::bytes(&ctx, file).unwrap(), b"original");
    let err = line(
        &ctx,
        "/self/term",
        "failure: Result<I64, String> = Err \"failed\"\nfailure",
    );
    assert_eq!(err.tier, 1, "{}", err.diagnostics);
    assert_eq!(decoded(&err.output), "failed\n");
    let text = "use text.open\ntext.open.at /missing";
    let fault = line(&ctx, "/self/term", text);
    let [diagnostic] = fault.runtime.as_slice() else {
        panic!("missing submitted runtime diagnostic: {fault:?}");
    };
    assert_eq!(diagnostic.source, "fipe.run");
    assert_eq!(diagnostic.severity, 1);
    assert_eq!(diagnostic.code, Vec::<String>::new());
    assert_eq!(diagnostic.related, []);
    assert_eq!(diagnostic.message, "host: text.open.at: Invalid");
    let from = usize::try_from(diagnostic.from).unwrap();
    let to = usize::try_from(diagnostic.to).unwrap();
    assert_eq!(&text[from..to], "text.open.at /missing");
    assert_eq!(fault.tier, 2);
    assert_ne!(fault.fault, "");
    assert_eq!(fault.diagnostics, "");
    assert_eq!(decoded(&line(&ctx, "/self/term", "42").output), "42\n");
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    ops::put(&ctx, budget, b"100".to_vec()).unwrap();
    let exhausted = line(
        &ctx,
        "/self/term",
        "loop: I64 -> I64 = n => loop (n + 1)\nloop 0",
    );
    assert_eq!(exhausted.tier, 2);
    assert!(exhausted.fault.contains("budget is exhausted"));
}

#[test]
fn put_and_append_write_granted_cells_and_create_only_under_fs() {
    let rig = Rig::new("fipe-write");
    rig.file("out", b"a longer old value");
    std::fs::create_dir(rig.dir().join("child")).unwrap();
    rig.file("child/existing", b"original");
    let host = rig.scripted();
    let ctx = host.own();
    for text in [
        "with cwd /absent { \"hello\" | put /module/fs/root/out }",
        "with cwd /module/fs/root { \" world\" | append out }",
    ] {
        let result = line(&ctx, "/self/term", text);
        assert_eq!(result.tier, 0, "{}{}", result.diagnostics, result.fault);
        assert_eq!(decoded(&result.output), "");
    }
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/out").unwrap();
    assert_eq!(ops::bytes(&ctx, file).unwrap(), b"hello world");
    let create = line(
        &ctx,
        "/self/term",
        concat!("cd /module/fs/root\n", "cd child\n", "\"there\" | put out",),
    );
    assert_eq!(create.tier, 0, "{create:?}");
    let child = cell::resolve(&ctx, ROOT, "/module/fs/root/child/out").unwrap();
    assert_eq!(ops::bytes(&ctx, child).unwrap(), b"there");
    assert_eq!(line(&ctx, "/self/term", "\"!\" | append out").tier, 0);
    assert_eq!(rig.disk("child/out"), b"there!");
    assert_eq!(rig.disk("out"), b"hello world");
    let shown = line(
        &ctx,
        "/self/term",
        concat!(
            "type Info: Show { name: String }\n",
            "Info { name: \"record\" } | put /module/fs/root/new"
        ),
    );
    assert_eq!(shown.tier, 0, "{}{}", shown.diagnostics, shown.fault);
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/new").unwrap();
    let bytes = ops::bytes(&ctx, file).unwrap();
    assert_eq!(bytes, b"Info \"record\"");
    for command in ["put", "append"] {
        for (target, words) in [
            ("/sys/info/time", &["Denied", "Unsupported"][..]),
            ("/module/fs/root/../../bad", &["/../../bad is missing"]),
        ] {
            let result = line(
                &ctx,
                "/self/term",
                &format!("\"bad\" | {command} {target}"),
            );
            assert_eq!(result.tier, 2);
            assert!(
                words.iter().any(|word| result.fault.contains(word)),
                "{}",
                result.fault
            );
        }
    }
    let changed =
        line(&ctx, "/self/term", "\"100000\" | put /self/fipe/budget");
    assert_eq!(changed.tier, 0, "{changed:?}");
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    assert_eq!(ops::bytes(&ctx, budget).unwrap(), b"100000");
    let appended = line(&ctx, "/self/term", "\"0\" | append /self/fipe/budget");
    assert_eq!(appended.tier, 0, "{appended:?}");
    assert_eq!(ops::bytes(&ctx, budget).unwrap(), b"1000000");
}

#[derive(Default)]
struct EnvironmentCommand {
    home: std::cell::OnceCell<reovim_kernel_interface::Rd>,
    seen: std::cell::RefCell<Vec<String>>,
}

impl reovim_kernel_interface::Module for EnvironmentCommand {
    fn start(
        &self,
        ctx: &dyn Calls,
        home: reovim_kernel_interface::Rd,
    ) -> Result<(), reovim_kernel_interface::Error> {
        use reovim_kernel_interface::{DriverId, Flags};
        self.home.set(home).unwrap();
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(
            rd,
            Flags::READ.union(Flags::WRITE),
            &[reovim_text_api::open::decl()],
        )?;
        let rd = ctx.register(DriverId(0), home, Some("env"))?;
        ctx.report(rd, Flags::READ, &[reovim_sdk::env::env::decl()])
    }
}

impl reovim_kernel_interface::Driver for EnvironmentCommand {
    fn open(
        &self,
        _: &dyn Calls,
        rd: reovim_kernel_interface::Rd,
        _: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        reovim_kernel_interface::Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        use reovim_sdk::{
            encode,
            env::{self, Entry},
        };
        if api == env::env::hash() {
            return reovim_kernel_interface::Reply::ok(encode(&Entry {
                set: true,
                value: "/surface".into(),
            }));
        }
        assert_eq!(method, 1);
        assert_eq!(input, b"");
        let cwd = env::get(ctx, *self.home.get().unwrap(), "cwd").unwrap();
        let cwd = cwd.unwrap();
        self.seen.borrow_mut().push(cwd.clone());
        if cwd == "/failed" {
            return reovim_kernel_interface::Reply::err(
                reovim_kernel_interface::Error::Denied,
            );
        }
        reovim_kernel_interface::Reply::ok(encode(
            &reovim_kernel_interface::Rd(h),
        ))
    }
}

#[test]
fn with_is_nearer_than_the_surface_and_is_removed_after_calls_and_faults() {
    let rig = Rig::new("fipe-with");
    let host = rig.scripted();
    let command = std::rc::Rc::new(EnvironmentCommand::default());
    host.load("test", command.clone(), vec![command.clone()]).unwrap();
    let ctx = host.own();
    let setup = line(
        &ctx,
        "/self/term",
        concat!(
            "use text.open\n",
            "run: () -> () = _ => {\n",
            "    _ = text.open.new (text.open.at /self/test/open)\n",
            "    ()\n}",
        ),
    );
    assert_eq!(setup.tier, 0, "{}", setup.diagnostics);
    for text in [
        "with cwd /x { with cwd /inner { run () } }",
        "run ()",
        "with cwd /failed { run () }",
        "run ()",
    ] {
        let result = line(&ctx, "/self/term", text);
        assert!(result.diagnostics.is_empty(), "{}", result.diagnostics);
    }
    assert_eq!(
        *command.seen.borrow(),
        ["/inner", "/surface", "/failed", "/surface"]
    );
    assert_eq!(
        reovim_sdk::env::get(&ctx, *command.home.get().unwrap(), "cwd"),
        Ok(Some("/surface".into()))
    );
}

#[test]
fn cli_commands_share_surface_env_with_completion() {
    use reovim_sdk::env::{self, Level};
    let rig = Rig::new("fipe-cli-names");
    rig.file("file", b"contents");
    let host = rig.scripted();
    let colon = env::surface();
    host.load("colon", colon.module, colon.drivers).unwrap();
    let ctx = host.own();
    let mut shell = reovim_client_sh::Shell::default();
    let term = cell::resolve(&ctx, ROOT, "/self/term").unwrap();
    shell.bind(&ctx, term).unwrap();
    for surface in ["/self/term", "/self/colon"] {
        let result = line(&ctx, surface, "cd /module/fs/root");
        assert_eq!(result.tier, 0, "{}{}", result.diagnostics, result.fault);
        assert_eq!(decoded(&result.output), "");
        assert_eq!(
            decoded(&line(&ctx, surface, "pwd").output),
            "/module/fs/root\n"
        );
        assert_eq!(line(&ctx, surface, "cd").tier, 0);
        assert_eq!(decoded(&line(&ctx, surface, "pwd").output), "/\n");
        assert_eq!(line(&ctx, surface, "cd \"-\"").tier, 0);
        assert_eq!(
            decoded(&line(&ctx, surface, "pwd").output),
            "/module/fs/root\n"
        );
        let one = line(&ctx, surface, "help \"pwd\"");
        assert!(
            decoded(&one.output).contains("where the line stands now"),
            "{one:?}"
        );
        let cat = line(&ctx, surface, "help \"cat\"");
        assert!(
            decoded(&cat.output).contains("cat [-raw] [targets]"),
            "{cat:?}"
        );
        let all = line(&ctx, surface, "help");
        for name in ["pwd", "cd", "help", "env.where", "env.log", "put"] {
            assert!(decoded(&all.output).contains(name), "{all:?}");
        }
        let local = line(&ctx, surface, "env.where cwd");
        assert!(
            decoded(&local.output).contains("cwd=/module/fs/root"),
            "{local:?}"
        );
        let scoped = line(&ctx, surface, "with cwd /module { env.where cwd }");
        assert!(
            decoded(&scoped.output).contains("* with cwd=/module"),
            "{scoped:?}"
        );
        assert!(
            decoded(&line(&ctx, surface, "env.where cwd").output)
                .contains("cwd=/module/fs/root")
        );
        let home = cell::resolve(&ctx, ROOT, surface).unwrap();
        env::set(&ctx, home, Level::Surface, "cwd", "/module").unwrap();
        assert_eq!(decoded(&line(&ctx, surface, "pwd").output), "/module\n");
        assert!(
            decoded(&line(&ctx, surface, "env.where cwd").output)
                .contains(&format!("* {surface} cwd=/module"))
        );
        let env_log = line(&ctx, surface, "env.log");
        assert!(
            decoded(&env_log.output).contains("env: surface cwd="),
            "{env_log:?}"
        );
    }
    shell.refresh(&ctx).unwrap();
    assert_eq!(shell.path(), "/module");
    assert_eq!(line(&ctx, "/self/term", "cd /module/fs/root").tier, 0);
    assert_eq!(
        decoded(&line(&ctx, "/self/term", "pwd").output),
        "/module/fs/root\n"
    );
    assert_eq!(decoded(&line(&ctx, "/self/colon", "pwd").output), "/module\n");
    // Above the files the tree goes on, for a line that walks it.
    assert_eq!(line(&ctx, "/self/term", "cd ..").tier, 0);
    assert_eq!(
        decoded(&line(&ctx, "/self/term", "pwd").output),
        "/module/fs\n"
    );
    assert_eq!(line(&ctx, "/self/term", "cd /..").tier, 0);
    assert_eq!(decoded(&line(&ctx, "/self/term", "pwd").output), "/\n");
    assert_eq!(line(&ctx, "/self/term", "cd /module/fs/root").tier, 0);
    let refused = line(&ctx, "/self/term", "cd file");
    assert_eq!(refused.tier, 2);
    assert!(refused.fault.contains("Unsupported"), "{refused:?}");
    assert_eq!(
        decoded(&line(&ctx, "/self/term", "pwd").output),
        "/module/fs/root\n"
    );
    env::set(
        &ctx,
        term,
        Level::Surface,
        "cwd.previous",
        "/module/fs/root/file",
    )
    .unwrap();
    assert_eq!(line(&ctx, "/self/term", "cd \"-\"").tier, 2);
    shell.refresh(&ctx).unwrap();
    assert_eq!(shell.path(), "/module/fs/root");
}

#[test]
fn help_and_completion_read_command_and_loaded_function_metadata() {
    let rig = Rig::new("fipe-cli-metadata");
    rig.file(
        "math.fipe",
        concat!(
            "## Add the supplied amount.\n",
            "pub add: I64 -> I64 = amount => amount + 1",
        )
        .as_bytes(),
    );
    let host = rig.scripted();
    let ctx = host.own();
    let mut shell = reovim_client_sh::Shell::default();
    shell.bind(&ctx, cell::resolve(&ctx, ROOT, "/self/term").unwrap()).unwrap();
    let complete =
        |text| reovim_client_sh::complete(&ctx, &shell, text).candidates;
    assert_eq!(complete("pu"), ["put"]);
    assert_eq!(complete("put -t"), ["-to"]);
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let output = exec::Call(&mut caller, h)
        .load(exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/math.fipe".into(),
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(read_line(&ctx, output).output, b"");
    assert_eq!(complete("math.a"), ["math.add"]);
    assert_eq!(complete("math.add -a"), ["-amount"]);
    let help = line(&ctx, "/self/term", "help \"math.add\"");
    assert!(
        decoded(&help.output).contains("Add the supplied amount."),
        "{help:?}"
    );
    assert!(decoded(&help.output).contains("math.add [amount]"), "{help:?}");
}

#[test]
fn source_and_exported_calls_use_their_explicit_surface() {
    let rig = Rig::new("fipe-file-surface");
    rig.file("pwd.fipe", b"pwd");
    rig.file("place.fipe", b"pub pwd: () -> String = ignored => cli.pwd");
    let host = rig.scripted();
    let colon = reovim_sdk::env::surface();
    host.load("colon", colon.module, colon.drivers).unwrap();
    let ctx = host.own();
    assert_eq!(line(&ctx, "/self/colon", "cd /module/fs/root").tier, 0);
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let output = exec::Call(&mut caller, h)
        .source(exec::File {
            surface: "/self/colon".into(),
            path: "pwd.fipe".into(),
        })
        .unwrap();
    assert_eq!(read_line(&ctx, output).output, b"/module/fs/root\n");
    let output = exec::Call(&mut caller, h)
        .load(exec::File {
            surface: "/self/colon".into(),
            path: "place.fipe".into(),
        })
        .unwrap();
    assert_eq!(read_line(&ctx, output).output, b"");
    ops::close(&ctx, h).unwrap();
    let function = cell::resolve(&ctx, ROOT, "/self/place/pwd").unwrap();
    let (api, method) = ops::method(&ctx, function, "call").unwrap();
    let output = ops::call(&ctx, function, api, &method, Vec::new()).unwrap();
    assert_eq!(
        reovim_sdk::decode::<String>(&output).unwrap(),
        "/module/fs/root"
    );
    assert_eq!(decoded(&line(&ctx, "/self/term", "pwd").output), "/\n");
    let help = line(&ctx, "/self/colon", "help \"place.pwd\"");
    assert_eq!(help.tier, 0, "{help:?}");
    assert_eq!(line(&ctx, "/self/term", "help \"place.pwd\"").tier, 2);
}

#[test]
fn output_keeps_checked_bytes_distinct_from_integer_vectors() {
    let rig = Rig::new("fipe-byte-output");
    rig.file("bytes.fipe", b"data: Vec<U8> = [0, 255, 120]\ndata");
    let host = rig.scripted();
    let ctx = host.own();
    for (source, expected) in [
        ("data: Vec<U8> = [0, 255, 120]\ndata", &[0, 255, 120][..]),
        ("[1, 2]", &b"[1, 2]\n"[..]),
        ("\"hello\"", &b"hello\n"[..]),
    ] {
        let got = line(&ctx, "/self/term", source);
        assert_eq!(got.tier, 0, "{got:?}");
        assert_eq!(got.output, expected);
    }
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let output = exec::Call(&mut caller, h)
        .source(exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/bytes.fipe".into(),
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(read_line(&ctx, output).output, &[0, 255, 120]);
}

mod commands;

mod queued;

#[test]
fn pour_follows_updates_and_closes_both_streams_on_end_or_cancel() {
    use reovim_sdk::cell::Open;
    for bounded in [false, true] {
        let rig = Rig::new(&format!("pour-{bounded}"));
        rig.file("tail", b"first");
        rig.file("out", b"prefix:");
        let host = rig.utilities();
        let ctx = &host.own();
        let source = if bounded {
            "follow /module/fs/root/tail -n 1 | pour /module/fs/root/out"
        } else {
            "follow /module/fs/root/tail | pour /module/fs/root/out"
        };
        let result = line(ctx, "/self/term", source);
        assert_eq!(result.tier, 0, "{result:?}");
        let provider = cell::resolve(ctx, ROOT, "/self/bin/follow").unwrap();
        let sources = ops::children(ctx, provider).unwrap();
        let mut stream = Open::stream(ctx, result.stream).unwrap();
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
        assert_eq!(rig.disk("out"), b"prefix:first");
        let tail = cell::resolve(ctx, ROOT, "/module/fs/root/tail").unwrap();
        ops::put(ctx, tail, b"firstsecond".to_vec()).unwrap();
        assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), bounded));
        assert_eq!(rig.disk("out"), b"prefix:firstsecond");
        stream.close(ctx).unwrap();
        assert!(ops::info(ctx, result.stream).is_err());
        for source in sources {
            assert!(ops::info(ctx, source).is_err());
        }
    }
}

#[test]
fn pour_setup_and_write_failures_release_the_source() {
    use reovim_sdk::cell::Open;
    let rig = Rig::new("pour-failures");
    rig.file("tail", b"invalid");
    let host = rig.utilities();
    let ctx = &host.own();
    let provider = cell::resolve(ctx, ROOT, "/self/bin/follow").unwrap();
    let refused = line(
        ctx,
        "/self/term",
        "follow /module/fs/root/tail | pour /sys/info/time",
    );
    assert_eq!(refused.tier, 2, "{refused:?}");
    assert_eq!(ops::children(ctx, provider).unwrap(), []);
    let result = line(
        ctx,
        "/self/term",
        "follow /module/fs/root/tail | pour /sys/loglevel",
    );
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    assert!(stream.more(ctx).is_err());
    assert!(ops::info(ctx, result.stream).is_err());
    assert_eq!(ops::children(ctx, provider).unwrap(), []);
    assert_eq!(
        ops::bytes(ctx, cell::resolve(ctx, ROOT, "/sys/loglevel").unwrap())
            .unwrap(),
        b"info"
    );
}

#[test]
fn resource_resolves_cwd_and_accepts_readonly_grants() {
    let rig = Rig::new("resource-grants");
    rig.file("note", b"unchanged");
    let host = rig.utilities();
    let ctx = &host.own();
    for source in [
        "unused = resource /sys/info/time",
        "with cwd /missing { unused = resource /sys/info/time }",
        "with cwd /module/fs/root { unused = resource note }",
    ] {
        let result = line(ctx, "/self/term", source);
        assert_eq!(result.tier, 0, "{source}: {result:?}");
    }
    let missing = line(ctx, "/self/term", "resource /missing");
    assert_eq!(missing.tier, 2, "{missing:?}");
    assert_eq!(rig.disk("note"), b"unchanged");
}

#[test]
fn whole_units_locate_values_without_changing_aggregate_output() {
    let rig = Rig::new("fipe-located");
    let host = rig.scripted();
    let ctx = host.own();
    line(&ctx, "/self/term", "previous = 7");
    let result = line(
        &ctx,
        "/self/term",
        concat!(
            "# counted\n\n42\n",
            "failure: Result<I64, String> = Err \"failed\"\nfailure\n",
            "previous\n",
        ),
    );
    assert_eq!(result.output, b"42\nfailed\n7\n");
    assert_eq!(
        result.values,
        [
            exec::Located { line: 3, tier: 0, output: b"42\n".to_vec() },
            exec::Located { line: 5, tier: 1, output: b"failed\n".to_vec() },
            exec::Located { line: 6, tier: 0, output: b"7\n".to_vec() },
        ]
    );
}

#[test]
fn located_output_has_a_bounded_number_of_entries() {
    let rig = Rig::new("fipe-located-limit");
    let host = rig.scripted();
    let ctx = host.own();
    let result = line(&ctx, "/self/term", &"\"x\"\n".repeat(4097));
    assert_eq!(result.tier, 2);
    assert!(result.fault.contains("unit output limit exceeded"));
    assert_eq!(result.values.len(), 4096, "declared located-value bound");
}

#[test]
fn diagnostics_keep_submitted_spans_separate_from_imported_sources() {
    let rig = Rig::new("fipe-diagnostic-spans");
    rig.file("broken.fipe", b"pub value = missing_in_file\n");
    let host = rig.scripted();
    let ctx = host.own();
    for text in ["missing_here", "bad: I64 = True"] {
        let result = line(&ctx, "/self/term", text);
        assert_eq!(result.tier, 2, "{result:?}");
        let diagnostic = &result.spans[0];
        let from = usize::try_from(diagnostic.from).unwrap();
        let to = usize::try_from(diagnostic.to).unwrap();
        let spelling = &text[from..to];
        assert!(matches!(spelling, "missing_here" | "True"), "{result:?}");
        assert_eq!(diagnostic.severity, 2);
        assert!(result.diagnostics.contains(&diagnostic.text));
    }
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let reply = exec::Call(&mut caller, h)
        .line(exec::Line {
            surface: "/self/term".into(),
            label: "/module/fs/root/input.fipe".into(),
            text: "use broken\nbroken.value".into(),
        })
        .unwrap();
    let imported = read_line(&ctx, reply);
    ops::close(&ctx, h).unwrap();
    assert_eq!(imported.tier, 2, "{imported:?}");
    assert!(imported.diagnostics.contains("missing_in_file"), "{imported:?}");
    assert!(imported.spans.is_empty(), "{imported:?}");
}

#[test]
fn chrome_declarations_import_without_runtime_providers() {
    let rig = Rig::new("fipe-chrome-contracts");
    let host = rig.scripted();
    let result = line(
        &host.own(),
        "/self/term",
        concat!(
            "use client.regions\n",
            "use client.folds\n",
            "revision_at = path => folds.revision (folds.at path)\n",
            "use client.minibuffer\n",
            "use client.prompt\n",
            "use client.messages\n",
            "1",
        ),
    );
    assert_eq!(result.tier, 0, "{result:?}");
    assert_eq!(result.output, b"1\n");
}

#[test]
fn a_fault_in_an_earlier_submission_has_no_callers_coordinates() {
    let rig = Rig::new("fipe-foreign-runtime");
    let host = rig.scripted();
    let ctx = host.own();
    let accepted =
        line(&ctx, "/self/term", "use text.open\nbad = p => text.open.at p");
    assert_eq!(accepted.tier, 0, "{accepted:?}");
    let failed = line(&ctx, "/self/term", "bad /missing");
    assert_eq!(failed.tier, 2, "{failed:?}");
    assert_eq!(failed.runtime, []);
    assert!(failed.fault.contains("Invalid"), "{failed:?}");
    assert!(!failed.fault.contains('['), "{failed:?}");
    let clean = line(&ctx, "/self/term", "42");
    assert_eq!(clean.tier, 0);
    assert_eq!(clean.runtime, []);
}
