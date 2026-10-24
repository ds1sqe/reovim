//! Resolve the declared service through the same tree as a cli caller.

use reovim_client::dev::{self, Clip};
use reovim_client_api::{buffers, exec, notebook};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_rig::{Rig, bins};
use reovim_sdk::{cell, ops, walk::ROOT};

#[test]
fn live_drafts_offer_the_notebook_contract_and_typed_stubs() {
    let rig = Rig::new("notebook-contract");
    rig.file("demo.fipe", b"# %%\n42\n");
    let host = rig.utilities();
    dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
        .unwrap();
    let booted = reovim_plugin_notebook::boot();
    host.load("notebook", booted.module, booted.drivers).unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
    let draft = buffers::Call(&mut ctx, h).open(file).unwrap();
    let name = ops::info(ctx, draft).unwrap().name.unwrap();
    let path = format!("/self/notebook/{name}");
    let rd = cell::resolve(ctx, ROOT, &path).unwrap();
    assert!(ops::info(ctx, rd).unwrap().apis.contains(&notebook::hash()));
    let both = Rights::READ.union(Rights::WRITE);
    let call = ctx.open(rd, both).unwrap();
    assert_eq!(notebook::Call(&mut ctx, call).run(0), Err(Error::Unsupported));
    assert_eq!(
        notebook::Call(&mut ctx, call).run_at(0),
        Err(Error::Unsupported)
    );
    assert_eq!(notebook::Call(&mut ctx, call).cells(), Err(Error::Unsupported));
    assert_eq!(
        notebook::Call(&mut ctx, call).result(0),
        Err(Error::Unsupported)
    );
    assert_eq!(
        notebook::Call(&mut ctx, call).restart(),
        Err(Error::Unsupported)
    );
    ops::close(ctx, call).unwrap();
    let listing =
        bins::line(ctx, "/self/term", &format!("stat {path}")).unwrap();
    assert_eq!(listing.tier, 0, "{listing:?}");
    let shown = String::from_utf8(listing.output).unwrap();
    for method in ["run", "run_at", "cells", "result", "restart"] {
        assert!(shown.contains(method), "{shown}");
    }
    let script =
        format!("use client.notebook\nnotebook.cells (notebook.at {path})");
    let refused = bins::line(ctx, "/self/term", &script).unwrap();
    assert!(refused.diagnostics.is_empty(), "{refused:?}");
    assert!(refused.fault.contains("Unsupported"), "{refused:?}");
    buffers::Call(&mut ctx, h).close(draft).unwrap();
    let home = cell::resolve(ctx, ROOT, "/self/notebook").unwrap();
    assert!(ops::lookup(ctx, home, "missing").is_err());
    assert!(ops::lookup(ctx, home, &name).is_err());
    assert!(ops::info(ctx, rd).is_err());
    ops::close(ctx, h).unwrap();
    assert_eq!(rig.disk("demo.fipe"), b"# %%\n42\n");
}

#[test]
fn exec_version_two_resolves_restart_but_does_not_run_it() {
    let rig = Rig::new("notebook-restart-contract");
    let host = rig.scripted();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let (hash, method) = ops::method(ctx, rd, "restart").unwrap();
    assert_eq!(hash, exec::hash());
    assert_eq!(method.name, "restart");
    let declaration = ops::decl(ctx, hash).unwrap();
    assert_eq!(declaration.ver, 2);
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    assert_eq!(
        exec::Call(&mut ctx, h).restart("/self/term".into()),
        Err(Error::Unsupported)
    );
    ops::close(ctx, h).unwrap();
    let result = bins::line(
        ctx,
        "/self/term",
        concat!(
            "use client.exec\n",
            "exec.restart (exec.at /self/fipe/exec) \"/self/term\""
        ),
    )
    .unwrap();
    assert!(result.diagnostics.is_empty(), "{result:?}");
    assert!(result.fault.contains("Unsupported"), "{result:?}");
}
