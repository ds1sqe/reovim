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
