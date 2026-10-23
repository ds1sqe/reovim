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
        .source("/module/fs/root/one.fipe".into())
        .unwrap();
    let two = exec::Call(&mut ctx, h)
        .source("/module/fs/root/two.fipe".into())
        .unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(ops::bytes(ctx, two).unwrap(), b"2\n");
    assert_eq!(ops::bytes(ctx, one).unwrap(), b"1\n");
    assert!(ops::info(ctx, one).is_err());
    assert!(ops::info(ctx, two).is_err());
}

fn line(ctx: &dyn Calls, surface: &str, text: &str) -> exec::LineResult {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller = ctx;
    let output = exec::Call(&mut caller, h)
        .line(exec::Line { surface: surface.into(), text: text.into() })
        .unwrap();
    ops::close(ctx, h).unwrap();
    reovim_sdk::decode(&ops::bytes(ctx, output).unwrap()).unwrap()
}

#[test]
fn surfaces_keep_bindings_and_source_uses_the_cli_surface() {
    let rig = Rig::new("fipe-surfaces");
    rig.file("binding.fipe", b"kept = 40");
    let host = rig.scripted();
    let ctx = host.own();
    assert_eq!(line(&ctx, "colon", "kept = 7").tier, 0);
    assert_eq!(line(&ctx, "cli", "kept").tier, 2);
    let rd = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let output = exec::Call(&mut caller, h)
        .source("/module/fs/root/binding.fipe".into())
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(ops::bytes(&ctx, output).unwrap(), b"");
    assert_eq!(line(&ctx, "cli", "kept + 2").value, "42\n");
    assert_eq!(line(&ctx, "colon", "kept + 2").value, "9\n");
}

#[test]
fn refused_lines_run_nothing_and_faults_have_a_separate_tier() {
    let rig = Rig::new("fipe-tiers");
    rig.file("unchanged", b"original");
    let host = rig.scripted();
    let ctx = host.own();
    let refused = line(
        &ctx,
        "cli",
        concat!(
            "\"changed\" | put /module/fs/root/unchanged\n",
            "bad: I64 = True"
        ),
    );
    assert_eq!(refused.tier, 2);
    assert!(refused.diagnostics.contains("cli:2:"));
    assert!(refused.diagnostics.contains("expected I64, found Bool"));
    assert_eq!(refused.fault, "");
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/unchanged").unwrap();
    assert_eq!(ops::bytes(&ctx, file).unwrap(), b"original");
    let err = line(
        &ctx,
        "cli",
        "failure: Result<I64, String> = Err \"failed\"\nfailure",
    );
    assert_eq!(err.tier, 1, "{}", err.diagnostics);
    assert_eq!(err.value, "Err \"failed\"\n");
    let fault = line(&ctx, "cli", "use text.open\ntext.open.at /missing");
    assert_eq!(fault.tier, 2);
    assert_ne!(fault.fault, "");
    assert_eq!(fault.diagnostics, "");
    assert_eq!(line(&ctx, "cli", "42").value, "42\n");
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    ops::put(&ctx, budget, b"100".to_vec()).unwrap();
    let exhausted =
        line(&ctx, "cli", "loop: I64 -> I64 = n => loop (n + 1)\nloop 0");
    assert_eq!(exhausted.tier, 2);
    assert!(exhausted.fault.contains("budget is exhausted"));
}

#[test]
fn put_and_append_write_shown_values_and_refuse_outside_the_root() {
    let rig = Rig::new("fipe-write");
    rig.file("out", b"a longer old value");
    let host = rig.scripted();
    let ctx = host.own();
    for text in [
        "with cwd /absent { \"hello\" | put /module/fs/root/out }",
        "with cwd /module/fs/root { \" world\" | append out }",
    ] {
        let result = line(&ctx, "cli", text);
        assert_eq!(result.tier, 0, "{}{}", result.diagnostics, result.fault);
        assert_eq!(result.value, "");
    }
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/out").unwrap();
    assert_eq!(ops::bytes(&ctx, file).unwrap(), b"hello world");
    let shown = line(
        &ctx,
        "cli",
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
        for target in ["/self/fipe/budget", "/module/fs/root/../../bad"] {
            let result =
                line(&ctx, "cli", &format!("\"bad\" | {command} {target}"));
            assert_eq!(result.tier, 2);
            assert!(result.fault.contains("Denied"), "{}", result.fault);
        }
    }
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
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
        "cli",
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
        let result = line(&ctx, "cli", text);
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
