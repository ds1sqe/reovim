//! Integration helpers for the one typed line service.
#![allow(dead_code)]

use reovim_client_api::exec;
use reovim_client_sh::Shell;
use reovim_kernel_interface::{Calls, Error};
use reovim_sdk::{cell, decode, encode, env, ops, walk::ROOT};

pub struct Ran {
    pub out: Vec<u8>,
    pub open: Option<cell::Open>,
}

pub fn result(ctx: &dyn Calls, text: &str) -> exec::LineResult {
    let service = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let output = ops::call(
        ctx,
        service,
        exec::hash(),
        &exec::decl().methods[2],
        encode(&exec::Line {
            label: String::new(),
            surface: "/self/term".into(),
            text: text.into(),
        }),
    )
    .unwrap();
    let output = decode(&output).unwrap();
    decode(&ops::bytes(ctx, output).unwrap()).unwrap()
}

pub fn run(
    ctx: &dyn Calls,
    shell: &mut Shell,
    text: &str,
) -> Result<Ran, String> {
    let home = cell::resolve(ctx, ROOT, "/self/term").unwrap();
    shell.bind(ctx, home).unwrap();
    let result = result(ctx, text);
    shell.refresh(ctx).unwrap();
    if result.tier != 0 {
        return Err(format!(
            "{}{}{}",
            String::from_utf8_lossy(&result.output),
            result.diagnostics,
            result.fault
        ));
    }
    let mut out = result.output;
    let mut open = if result.stream == ROOT {
        None
    } else {
        Some(cell::Open::stream(ctx, result.stream).unwrap())
    };
    if let Some(stream) = &mut open {
        let (bytes, ended) = stream.more(ctx).unwrap();
        out.extend(bytes);
        if ended {
            open = None;
        }
    }
    Ok(Ran { out, open })
}

pub fn typed(ctx: &dyn Calls, shell: &mut Shell, line: &str) -> String {
    match run(ctx, shell, line) {
        Ok(ran) => String::from_utf8(ran.out).unwrap(),
        Err(message) => message,
    }
}

pub fn screen(ctx: &dyn Calls, width: u64, color: bool) -> Result<(), Error> {
    let home = cell::resolve(ctx, ROOT, "/self/term")?;
    for (key, value) in
        [("screen", width.to_string()), ("color", color.to_string())]
    {
        env::set(ctx, home, env::Level::Surface, key, &value)?;
    }
    Ok(())
}

pub fn host(rig: &reovim_rig::Rig) -> std::rc::Rc<reovim_client::Host> {
    rig.utilities()
}
