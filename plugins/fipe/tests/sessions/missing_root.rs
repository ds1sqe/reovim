use super::*;
use std::cell::OnceCell;
use std::rc::Rc;

use reovim_kernel_interface::{Driver, DriverId, Flags, Hash, Module, Reply};

struct MissingRoot {
    module: Rc<dyn Module>,
    driver: Rc<dyn Driver>,
    purge: OnceCell<Rd>,
}

impl Module for MissingRoot {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.module.start(ctx, home)?;
        let purge = ctx.register(DriverId(0), home, Some("purge"))?;
        ctx.report(purge, Flags::READ, &[])?;
        self.purge.set(purge).map_err(|_| Error::Invalid)
    }
}

impl Driver for MissingRoot {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.driver.open(ctx, rd, rights)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.driver.call(ctx, rd, api, method, input)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.purge.get() != Some(&Rd(rd)) {
            return self.driver.read(ctx, rd, at, len);
        }
        let root = cell::resolve(ctx, ROOT, "/self/math");
        root.and_then(|root| ctx.unregister(root)).map(|()| Vec::new()).into()
    }

    fn close(&self, ctx: &dyn Calls, rd: u64) -> Reply<()> {
        self.driver.close(ctx, rd)
    }
}

#[test]
fn a_missing_draft_export_root_does_not_break_other_surfaces() {
    let rig = Rig::new("fipe-missing-export-root");
    rig.file("math.fipe", b"pub add: I64 -> I64 = n => n + 1");
    let host = rig.host();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let mut fipe = reovim_plugin_fipe::boot();
    let service = Rc::new(MissingRoot {
        module: fipe.module,
        driver: fipe.drivers.remove(0),
        purge: OnceCell::new(),
    });
    host.load("fipe", service.clone(), vec![service]).unwrap();
    dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
        .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let draft = buffers::Call(&mut ctx, h).scratch().unwrap();
    load(ctx, &path(ctx, draft));
    let exported = cell::resolve(ctx, ROOT, "/self/math/add").unwrap();
    let purge = cell::resolve(ctx, ROOT, "/self/fipe/purge").unwrap();
    assert_eq!(ops::bytes(ctx, purge).unwrap(), b"");
    assert!(ops::info(ctx, exported).is_err());
    buffers::Call(&mut ctx, h).close(draft).unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(line(ctx, "/self/term", "42").output, b"42\n");
    restart(ctx, "/self/term").unwrap();
    assert_eq!(line(ctx, "/self/term", "43").output, b"43\n");
    let paths = cell::resolve(ctx, ROOT, "/self/fipe/paths").unwrap();
    assert_eq!(ops::bytes(ctx, paths).unwrap(), b"");
}
