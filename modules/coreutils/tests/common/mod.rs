//! Declared command integration helpers.
#![allow(dead_code)]
use reovim_client_api::exec::LineResult;
use reovim_kernel_interface::Calls;
use reovim_sdk::{cell, env, ops, walk::ROOT};
pub fn line(ctx: &dyn Calls, text: &str) -> LineResult {
    reovim_rig::bins::line(ctx, "/self/term", text).unwrap()
}
pub fn text(ctx: &dyn Calls, source: &str) -> String {
    let result = line(ctx, source);
    assert_eq!(result.tier, 0, "{source}: {result:?}");
    String::from_utf8(result.output).unwrap()
}
pub fn set(ctx: &dyn Calls, key: &str, value: &str) {
    let home = cell::resolve(ctx, ROOT, "/self/term").unwrap();
    env::set(ctx, home, env::Level::Surface, key, value).unwrap();
}
pub fn at(ctx: &dyn Calls, path: &str) -> reovim_kernel_interface::Rd {
    cell::resolve(ctx, ROOT, path).unwrap()
}
pub fn bytes(ctx: &dyn Calls, path: &str) -> Vec<u8> {
    ops::bytes(ctx, at(ctx, path)).unwrap()
}

pub fn host(rig: &reovim_rig::Rig) -> std::rc::Rc<reovim_client::Host> {
    rig.utilities()
}
