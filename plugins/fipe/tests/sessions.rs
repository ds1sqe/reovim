//! Buffer sessions follow draft identity and restart independently.

use reovim_client::dev::{self, Clip};
use reovim_client_api::{buffers, exec};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};

fn line(ctx: &dyn Calls, surface: &str, text: &str) -> exec::LineResult {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut ctx = ctx;
    let out = exec::Call(&mut ctx, h)
        .line(exec::Line {
            label: String::new(),
            surface: surface.into(),
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    reovim_sdk::decode(&ops::bytes(ctx, out).unwrap()).unwrap()
}

fn restart(ctx: &dyn Calls, surface: &str) -> Result<(), Error> {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let h = ctx.open(rd, Rights::WRITE)?;
    let mut ctx = ctx;
    let result = exec::Call(&mut ctx, h).restart(surface.into());
    ops::close(ctx, h)?;
    result
}

fn path(ctx: &dyn Calls, rd: Rd) -> String {
    ops::where_is(ctx, rd).unwrap()
}

#[test]
fn drafts_isolate_names_and_restart_preserves_bytes_and_environment() {
    let rig = Rig::new("fipe-draft-sessions");
    let host = rig.scripted();
    dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
        .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let first = buffers::Call(&mut ctx, h).scratch().unwrap();
    let second = buffers::Call(&mut ctx, h).scratch().unwrap();
    let a = path(ctx, first);
    let b = path(ctx, second);
    restart(ctx, &b).unwrap();
    assert_eq!(line(ctx, &a, "x = 1").tier, 0);
    assert_eq!(line(ctx, &a, "x").output, b"1\n");
    assert_eq!(line(ctx, &b, "x").tier, 2);
    assert_eq!(line(ctx, "/self/term", "x").tier, 2);
    assert_eq!(line(ctx, &a, "x = 7\nbad: I64 = True").tier, 2);
    assert_eq!(line(ctx, &a, "x").output, b"1\n");
    assert_eq!(line(ctx, &a, "x = 9\n1 / 0").tier, 2);
    assert_eq!(line(ctx, &a, "x").output, b"1\n");
    let busy = line(
        ctx,
        &a,
        &format!(
            "use client.exec\nexec.restart (exec.at /self/fipe/exec) {a:?}"
        ),
    );
    assert!(busy.fault.contains("Busy"), "{busy:?}");
    reovim_sdk::env::set(
        ctx,
        first,
        reovim_sdk::env::Level::Client,
        "cwd",
        "/module/fs/root",
    )
    .unwrap();
    restart(ctx, &a).unwrap();
    assert_eq!(line(ctx, &a, "x").tier, 2);
    assert_eq!(line(ctx, &a, "x = 2\nx").output, b"2\n");
    assert_eq!(line(ctx, &a, "pwd").output, b"/module/fs/root\n");
    assert_eq!(ops::bytes(ctx, first).unwrap(), b"");
    buffers::Call(&mut ctx, h).close(first).unwrap();
    assert!(restart(ctx, &a).is_err());
    let next = buffers::Call(&mut ctx, h).scratch().unwrap();
    assert_ne!(next, first);
    assert_eq!(line(ctx, &path(ctx, next), "x").tier, 2);
    ops::close(ctx, h).unwrap();
}

fn load(ctx: &dyn Calls, surface: &str) {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let mut ctx = ctx;
    let output = exec::Call(&mut ctx, h)
        .load(exec::File {
            surface: surface.into(),
            path: "/module/fs/root/math.fipe".into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    let result: exec::LineResult =
        reovim_sdk::decode(&ops::bytes(ctx, output).unwrap()).unwrap();
    assert_eq!(result.tier, 0, "{result:?}");
}

#[test]
fn restart_retires_exports_and_allows_loading_the_same_module_again() {
    let rig = Rig::new("fipe-restart-exports");
    rig.file("math.fipe", b"pub add: I64 -> I64 = n => n + 1");
    let host = rig.scripted();
    let ctx = host.own();
    load(&ctx, "/self/term");
    let exported = cell::resolve(&ctx, ROOT, "/self/math/add").unwrap();
    assert_eq!(line(&ctx, "/self/term", "math.add 3").output, b"4\n");
    restart(&ctx, "/self/term").unwrap();
    assert!(ops::info(&ctx, exported).is_err());
    assert!(line(&ctx, "/self/term", "help \"math.add\"").tier > 0);
    let paths = cell::resolve(&ctx, ROOT, "/self/fipe/paths").unwrap();
    assert_eq!(ops::bytes(&ctx, paths).unwrap(), b"");
    load(&ctx, "/self/term");
    assert_eq!(line(&ctx, "/self/term", "math.add 4").output, b"5\n");
}

#[test]
fn reusing_a_surface_path_reaps_its_session_and_exports() {
    let rig = Rig::new("fipe-surface-reuse");
    rig.file("math.fipe", b"pub add: I64 -> I64 = n => n + 1");
    let host = rig.scripted();
    let surface = draft_slot();
    host.load("dev", surface.module, surface.drivers).unwrap();
    let ctx = host.own();
    let old = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").unwrap();
    assert_eq!(line(&ctx, "/self/dev/buffers/0", "x = 1").tier, 0);
    load(&ctx, "/self/dev/buffers/0");
    let exported = cell::resolve(&ctx, ROOT, "/self/math/add").unwrap();
    host.unload("dev").unwrap();
    let surface = draft_slot();
    host.load("dev", surface.module, surface.drivers).unwrap();
    assert_ne!(cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").unwrap(), old);
    assert_eq!(line(&ctx, "/self/dev/buffers/0", "x").tier, 2);
    assert!(ops::info(&ctx, exported).is_err());
    load(&ctx, "/self/dev/buffers/0");
    assert_eq!(line(&ctx, "/self/dev/buffers/0", "math.add 4").output, b"5\n");
}

struct DraftSlot;

impl reovim_kernel_interface::Module for DraftSlot {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        use reovim_kernel_interface::{DriverId, Flags};
        let buffers = ctx.register(DriverId(0), home, Some("buffers"))?;
        ctx.report(buffers, Flags::CONTAINER, &[])?;
        let draft = ctx.register(DriverId(0), buffers, Some("0"))?;
        ctx.report(draft, Flags::CONTAINER, &[])
    }
}

impl reovim_kernel_interface::Driver for DraftSlot {}

fn draft_slot() -> reovim_kernel_interface::Booted {
    let slot = std::rc::Rc::new(DraftSlot);
    reovim_kernel_interface::Booted {
        module: slot.clone(),
        drivers: vec![slot],
    }
}

#[test]
fn other_surfaces_keep_their_session_across_plugin_reload() {
    let rig = Rig::new("fipe-named-surface-reload");
    let host = rig.scripted();
    let surface = reovim_sdk::env::surface();
    host.load("colon", surface.module, surface.drivers).unwrap();
    let ctx = host.own();
    assert_eq!(line(&ctx, "/self/colon", "x = 7").tier, 0);
    host.unload("colon").unwrap();
    let surface = reovim_sdk::env::surface();
    host.load("colon", surface.module, surface.drivers).unwrap();
    assert_eq!(line(&ctx, "/self/colon", "x").output, b"7\n");
}

#[path = "sessions/missing_root.rs"]
mod missing_root;

#[path = "sessions/published.rs"]
mod published;
