//! An api no crate here links is usable where something serves it.
use super::*;

use reovim_client_api::execution;
use reovim_kernel_interface::{
    Decl, Driver, DriverId, Flags, Hash, Module, Reply,
};

mod ring {
    reovim_sdk::declare! {
        api ring ver 1 { 0 count() -> u64: READ; }
    }
}

mod chime {
    reovim_sdk::declare! {
        api chime ver 1 { 0 count() -> u64: READ; }
    }
}

/// One service at `/self/NAME/bell`, whose only method answers 3.
struct Bell(Decl);

impl Module for Bell {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("bell"))?;
        ctx.report(rd, Flags::READ, core::slice::from_ref(&self.0))
    }
}

impl Driver for Bell {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        _: Hash,
        _: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        Reply::ok(reovim_sdk::encode(&3_u64))
    }
}

fn serve(host: &reovim_client::Host, name: &str, decl: Decl) {
    let bell = std::rc::Rc::new(Bell(decl));
    host.load(name, bell.clone(), vec![bell]).unwrap();
}

#[test]
fn a_script_uses_an_api_that_is_only_served() {
    let rig = Rig::new("fipe-published");
    let host = rig.scripted();
    let ctx = host.own();
    let count = "use client.ring\nring.count (ring.at \"/self/ring/bell\")";
    let absent = line(&ctx, "/self/term", count);
    assert_eq!(absent.tier, 2, "{absent:?}");
    serve(&host, "ring", ring::ring::decl());
    let used = line(&ctx, "/self/term", count);
    assert_eq!((used.tier, &used.output[..]), (0, &b"3\n"[..]), "{used:?}");
    // The session holds a line now, and learns no more.
    serve(&host, "chime", chime::chime::decl());
    let chime = "use client.chime\nchime.count (chime.at \"/self/chime/bell\")";
    for _ in 0..2 {
        let late = line(&ctx, "/self/term", chime);
        assert_eq!(late.tier, 2, "{late:?}");
        let said = "client.chime: a session started now has it\n";
        assert!(late.diagnostics.contains(said), "{late:?}");
    }
    assert_eq!(line(&ctx, "/self/term", "1").output, b"1\n");
    restart(&ctx, "/self/term").unwrap();
    assert_eq!(line(&ctx, "/self/term", chime).output, b"3\n");
}

#[test]
fn a_started_line_and_a_script_say_that_the_session_is_too_old() {
    let rig = Rig::new("fipe-published-late");
    let host = rig.host();
    let service = reovim_plugin_fipe::Fipe::new();
    let booted = service.booted();
    let module = host.load("fipe", booted.module, booted.drivers).unwrap();
    let mut ctx: &dyn Calls = &host.calls(module);
    let surface = "/self/fipe";
    assert_eq!(line(ctx, surface, "1").output, b"1\n");
    assert_eq!(line(ctx, surface, "2").output, b"2\n");
    serve(&host, "chime", chime::chime::decl());
    let text = "use client.chime";
    let said = "client.chime: a session started now has it\n";

    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let run = exec::Call(&mut ctx, h)
        .start(exec::Line {
            label: String::new(),
            surface: surface.into(),
            text: text.into(),
        })
        .unwrap();
    while service.tick(ctx, || true).unwrap() {}
    let of_run = ctx.open(run, Rights::READ).unwrap();
    let cell = execution::Call(&mut ctx, of_run).result().unwrap();
    let started = result(ctx, cell);
    assert_eq!(started.tier, 2, "{started:?}");
    assert!(started.diagnostics.ends_with(said), "{started:?}");

    rig.file("chime.fipe", text.as_bytes());
    let path = "/module/fs/root/chime.fipe".into();
    let cell = exec::Call(&mut ctx, h)
        .source(exec::File { surface: surface.into(), path })
        .unwrap();
    let sourced = result(ctx, cell);
    assert!(sourced.diagnostics.ends_with(said), "{sourced:?}");
}

fn result(ctx: &dyn Calls, cell: Rd) -> exec::LineResult {
    reovim_sdk::decode(&ops::bytes(ctx, cell).unwrap()).unwrap()
}
