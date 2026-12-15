//! Window mode availability follows the current tab and geometry.

use crate::window_commands::{last_window, ordered};
use alloc::{format, string::String, vec::Vec};
use reovim_client_api::{
    Key,
    chrome::keymap::{Binding, Hints},
    windows::windows,
};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim::window_command::WindowCommand;
use reovim_sdk::{cell, ops, walk::ROOT};

pub(super) fn current(mut ctx: &dyn Calls) -> Result<Hints, Error> {
    let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    let h = ctx.open(manager, Rights::READ)?;
    let result = read(ctx, &mut windows::Call(&mut ctx, h));
    ops::close(ctx, h)?;
    result
}

fn read(
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
) -> Result<Hints, Error> {
    let current = call.current()?;
    let tiles = ordered(ctx, call)?;
    let tool = !tiles.contains(&current.window);
    let split = tiles.len() > 1;
    let mut bindings = Vec::new();
    let layout = call.layout()?;
    let close = tool || split || !last_window(ctx, call)?;
    for c in "hjklHJKL|-co=m".chars() {
        let Some(command) = WindowCommand::in_mode(Key::Char(c)) else {
            continue;
        };
        let hint = match command {
            WindowCommand::Focus { direction, .. } => Some((
                format!("Go {direction}"),
                target(&layout, direction) != current.window,
            )),
            WindowCommand::Swap { direction }
                if !tool
                    && tiles.contains(&target(&layout, direction))
                    && target(&layout, direction) != current.window =>
            {
                Some((format!("Swap {direction}"), true))
            }
            WindowCommand::Close { .. } if close => {
                Some(("Close this window".into(), true))
            }
            _ if !tool => {
                tile(&command, &layout, split).map(|d| (d.into(), true))
            }
            _ => None,
        };
        if let Some((doc, enabled)) = hint {
            bindings.push(Binding {
                keys: String::from(c),
                line: String::new(),
                doc,
                enabled,
            });
        }
    }
    bindings.push(Binding {
        keys: "<Esc>".into(),
        line: String::new(),
        doc: "Leave window mode".into(),
        enabled: true,
    });
    Ok(Hints { prefix: "windows".into(), since: 0, bindings })
}

fn target(layout: &windows::Layout, direction: &str) -> Rd {
    match direction {
        "left" => layout.left,
        "down" => layout.down,
        "up" => layout.up,
        _ => layout.right,
    }
}

const fn tile(
    command: &WindowCommand,
    layout: &windows::Layout,
    split: bool,
) -> Option<&'static str> {
    use WindowCommand::{Equalize, MaximizeOrEqualize, Only, Split};
    match command {
        Split { axis: 1, .. } if layout.columns => Some("Split side by side"),
        Split { axis: 2, .. } if layout.rows => Some("Split above and below"),
        Only(_) if split => Some("Close the others"),
        MaximizeOrEqualize if layout.grow => Some("Maximize"),
        MaximizeOrEqualize | Equalize if layout.equalize => Some("Make equal"),
        _ => None,
    }
}
