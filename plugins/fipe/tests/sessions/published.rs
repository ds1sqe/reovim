//! An api no crate here links is usable where something serves it.
use super::*;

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
