//! Captured clean-nvim window commands through the public TUI journey.
mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::rc::Rc;

use reovim_client::Host;
use reovim_client_api::windows::{geometry, tabs, windows};
use reovim_client_api::{NONE, window};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

#[derive(Debug, PartialEq, Eq)]
struct Observed {
    identity: u64,
    buffer: u64,
    active: bool,
    position: (u64, u64),
    size: (u64, u64),
    cursor: (u64, u64),
}

#[derive(Default)]
struct Identities {
    windows: BTreeMap<Rd, u64>,
    buffers: BTreeMap<Rd, u64>,
}

struct Scene {
    _rig: Rig,
    host: Rc<Host>,
    tui: Tui,
    ids: Identities,
}

impl Scene {
    fn new(name: &str, grid: bool) -> Self {
        let rig = Rig::new(name);
        let mut text = String::new();
        for i in 1..=80 {
            writeln!(&mut text, "line {i:02} alpha beta gamma").unwrap();
        }
        rig.file("source", text.as_bytes());
        let host = rig.utilities();
        let editor = Editor::new();
        let mut tui = opened(
            &host,
            common::one(editor),
            rig.clipping(),
            "",
            Some("source"),
            None,
        )
        .unwrap();
        tui.frame(80, 23).unwrap();
        common::completed(&host, &mut tui, "3G4l");
        if grid {
            common::completed(&host, &mut tui, "<C-w>v<C-w>s<C-w>l<C-w>s");
        }
        tui.frame(80, 23).unwrap();
        Self { _rig: rig, host, tui, ids: Identities::default() }
    }

    fn snapshot(&mut self) -> Vec<Observed> {
        let ctx = self.host.own();
        let manager = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
        let h = ctx.open(manager, Rights::READ).unwrap();
        let mut caller: &dyn Calls = &ctx;
        let mut call = windows::Call(&mut caller, h);
        let current = call.current().unwrap();
        let tab: tabs::Tab =
            decode(&ops::bytes(&ctx, current.tab).unwrap()).unwrap();
        let areas = areas(&ctx, tab.root, current.revision);
        let mut result = Vec::new();
        for window in leaves(&mut call, tab.root) {
            let view = cell::resolve(&ctx, window, "view").unwrap();
            let view: window::View =
                decode(&ops::bytes(&ctx, view).unwrap()).unwrap();
            let area = areas.iter().find(|a| a.window == window).unwrap();
            let text = ops::bytes(&ctx, view.over).unwrap();
            let cursor = cursor(&text, view.cursor);
            result.push(Observed {
                identity: identity(&mut self.ids.windows, window),
                buffer: identity(&mut self.ids.buffers, view.over),
                active: window == current.window,
                position: (area.row, area.col),
                size: (area.rows, area.cols),
                cursor,
            });
        }
        ops::close(&ctx, h).unwrap();
        result
    }
}

fn identity(ids: &mut BTreeMap<Rd, u64>, rd: Rd) -> u64 {
    let next = ids.len() as u64 + 1;
    *ids.entry(rd).or_insert(next)
}

fn cursor(text: &[u8], at: u64) -> (u64, u64) {
    let before = &text[..usize::try_from(at).unwrap()];
    let line =
        std::str::from_utf8(before).unwrap().matches('\n').count() as u64 + 1;
    let column = before.rsplit(|&b| b == b'\n').next().unwrap().len() as u64;
    (line, column)
}

fn areas(ctx: &dyn Calls, root: Rd, revision: u64) -> Vec<geometry::Rect> {
    let rd = cell::resolve(ctx, ROOT, "/self/tui-geometry/geometry").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut caller = ctx;
    let mut call = geometry::Call(&mut caller, h);
    let tree = geometry::Tree {
        root,
        revision,
        zoom: NONE,
        size: call.bounds().unwrap(),
    };
    let mut result = Vec::new();
    let mut after = NONE;
    loop {
        let page = call
            .allocate(geometry::Page { tree: tree.clone(), after })
            .unwrap();
        result.extend(page.items);
        after = page.next;
        if after == NONE {
            break;
        }
    }
    ops::close(ctx, h).unwrap();
    result
}

fn expected(text: &str) -> Vec<Observed> {
    text.split(';').map(expected_window).collect()
}

fn expected_window(text: &str) -> Observed {
    let fields: Vec<u64> =
        text.split(',').map(|n| n.parse().unwrap()).collect();
    let [identity, buffer, active, row, col, rows, cols, line, column]: [u64;
        9] = fields.try_into().unwrap();
    Observed {
        identity,
        buffer,
        active: active == 1,
        position: (row, col),
        size: (rows, cols),
        cursor: (line, column),
    }
}

#[test]
fn split_commands_and_every_window_key_match_captured_nvim() {
    let mut failures = Vec::new();
    for line in include_str!("windows/nvim.tsv").lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [name, keys, grid, before, after]: [&str; 5] =
            fields.try_into().unwrap();
        eprintln!("window parity {name}");
        let mut scene = Scene::new(name, grid == "1");
        let actual = scene.snapshot();
        if actual != expected(before) {
            failures.push(format!("{name} before: {actual:?}"));
        }
        common::completed(&scene.host, &mut scene.tui, keys);
        let frame = scene.tui.frame(80, 23).unwrap();
        let actual = scene.snapshot();
        if actual != expected(after) {
            failures.push(format!(
                "{name} after: {actual:?} status={:?}",
                frame.status
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn leaves(call: &mut windows::Call<'_, &dyn Calls>, root: Rd) -> Vec<Rd> {
    let mut pending = vec![root];
    let mut windows = Vec::new();
    while let Some(node) = pending.pop() {
        let node = call.node(node).unwrap();
        if node.axis == 0 {
            windows.push(node.window);
        } else {
            pending.extend([node.second, node.first]);
        }
    }
    windows
}
