//! What every test of the host starts from. Each test binary compiles
//! this on its own and uses what it needs.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::Table;
use reovim_client_api::keyboard::Press;
use reovim_client_api::{NONE, origin, resolver::Input};
use reovim_kernel_interface::{Op, Rd, Rights};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Edit, Effect, Fed, Key, Vim, edited, keyed};
use reovim_plugin_vim_host::Editor;
use reovim_rig::Rig;
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops};
use reovim_text_api::{bytes, pages};

/// The press this test stands for `n`: a clock of its own counting
/// up, and the rig's own source, which is no Client of a keyboard.
/// The engine keeps it whole and reads none of it.
const fn stamped(n: u64) -> Press {
    Press { key: 0, when: n, source: NONE }
}

/// The keys an `Effect::Fed` carries, as the record spells them:
/// codes, which the host makes its inputs of.
pub fn fed(keys: &[Key], repeat: bool) -> Effect {
    let keys = keys.iter().map(|key| key.code()).collect();
    Effect::Fed(Fed { keys, repeat })
}

pub fn edit(at: usize, len: usize, text: &str, join: bool) -> Effect {
    Effect::Edits(vec![edited(at, len, text.to_string(), join)])
}

/// Every key of `text` in Vim notation, each an input of a press of
/// this run's own; the last effect. What a failed prefix let go runs
/// again, and what `.` answered runs as a repeat's, both as the
/// Plugin's queue runs them.
pub fn typed(vim: &mut Vim, text: &str) -> Effect {
    let mut last = Effect::Nothing;
    for (n, key) in keys(text).unwrap().into_iter().enumerate() {
        let effect = vim.key(input(key, origin::TYPED, n));
        last = ran(vim, effect);
    }
    last
}

/// One input of `key` in `origin`, its press the `n`th of this run.
fn input(key: Key, origin: u64, n: usize) -> Input {
    keyed(key, origin, &stamped(n as u64 + 1))
}

/// One input of the key `code` names, as the host makes one of the
/// codes a `Fed` carries.
const fn coded(code: u64, origin: u64, n: usize) -> Input {
    let press = Press { key: code, ..stamped(n as u64 + 1) };
    Input { press, origin, released: false }
}

/// One key typed, for a test that hands the engine its inputs itself.
pub fn tapped(key: Key) -> Input {
    input(key, origin::TYPED, 0)
}

/// One key of `origin`, for a test that hands the engine its inputs
/// itself: `FED` a macro's, `REPEAT` a `.`'s.
pub fn as_of(key: Key, origin: u64) -> Input {
    input(key, origin, 0)
}

/// One key of `origin` that a failed prefix let go, as the queue
/// hands it back: whose it is, and that it is not looked up again.
pub fn let_go(key: Key, origin: u64) -> Input {
    Input { released: true, ..input(key, origin, 0) }
}

/// The queue's own two turns around one effect: the keys a failed
/// prefix let go, and the keys `.` answered, each through the door
/// the Plugin puts them through. A repeat is answered as the edits
/// its keys made, which is what one `.` did.
fn ran(vim: &mut Vim, effect: Effect) -> Effect {
    let last = drained(vim, effect);
    let Effect::Fed(fed) = &last else { return last };
    if !fed.repeat {
        return last;
    }
    let mut edits = Vec::new();
    for (n, code) in fed.keys.clone().into_iter().enumerate() {
        let effect = vim.key(coded(code, origin::REPEAT, n));
        if let Effect::Edits(more) = drained(vim, effect) {
            edits.extend(more);
        }
    }
    if edits.is_empty() { Effect::Nothing } else { Effect::Edits(edits) }
}

/// What `released()` holds, each through `past` and at the front, so
/// a key that lets go of more is drained before what follows it.
fn drained(vim: &mut Vim, mut last: Effect) -> Effect {
    let mut released = vim.released();
    while !released.is_empty() {
        last = vim.key(released.remove(0));
        // A released key may let go of more — an unbound Alt among
        // them — which belong in front of what still stands.
        let mut more = vim.released();
        more.append(&mut released);
        released = more;
    }
    last
}

/// Every key of `text`; every edit they made, in order, a repeat's
/// keys run as the queue runs them.
pub fn edits(vim: &mut Vim, text: &str) -> Vec<Edit> {
    let mut all = Vec::new();
    for (n, key) in keys(text).unwrap().into_iter().enumerate() {
        let effect = vim.key(input(key, origin::TYPED, n));
        if let Effect::Edits(more) = ran(vim, effect) {
            all.extend(more);
        }
    }
    all
}

/// A Vim on `text`, in normal mode at the start.
pub fn on(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.loaded(text.as_bytes());
    vim
}

/// A table over one `Editor`, given for every want alike, as the
/// app's own table does for `vim` (01.0).
pub fn one(vim: Rc<Editor>) -> Table {
    Box::new(move |_| Some((String::from("vim"), vim.booted())))
}

/// What the cell `path` under `/self/vim` holds, as `cat` prints it.
pub fn cat(host: &Rc<Host>, path: &str) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, &format!("/self/vim/{path}")).unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

/// Call a declared Vim command without the colon editor.
pub fn command(
    ctx: &dyn reovim_client::Calls,
    name: &str,
    args: Vec<(&str, reovim_sdk::dynamic::Value)>,
) -> String {
    try_command(ctx, "/self/vim", name, args).unwrap()
}

pub fn try_command(
    ctx: &dyn reovim_client::Calls,
    surface: &str,
    name: &str,
    args: Vec<(&str, reovim_sdk::dynamic::Value)>,
) -> Result<String, reovim_kernel_interface::Error> {
    use reovim_sdk::dynamic::{self, Value};
    let rd =
        cell::resolve(ctx, ROOT, &format!("{surface}/bin/{name}")).unwrap();
    let (api, method) = ops::method(ctx, rd, "value").unwrap();
    let input = Value::Record(vec![
        ("surface".into(), Value::Utf8(surface.into())),
        (
            "args".into(),
            Value::Record(
                args.into_iter()
                    .map(|(name, value)| (name.into(), value))
                    .collect(),
            ),
        ),
    ]);
    let output = ops::call(
        ctx,
        rd,
        api,
        &method,
        dynamic::encode(&method.input, &input).unwrap(),
    )?;
    Ok(match dynamic::decode(&method.output, &output).unwrap() {
        Value::Choice(_, value) => match *value {
            Value::Unit => String::new(),
            Value::Utf8(text) => text,
            value => panic!("unexpected command result: {value:?}"),
        },
        value => panic!("unexpected command result: {value:?}"),
    })
}

pub use reovim_rig::finish_write as settled;

/// Finish a key's deferred save without changing an existing quit result.
pub fn completed_step(
    host: &reovim_client::Host,
    tui: &mut reovim_client_tui::Tui,
    step: reovim_client_tui::Step,
) -> reovim_client_tui::Step {
    use reovim_client_tui::Step;
    if matches!(step, Step::Quit(_)) {
        return step;
    }
    match settled(host, tui) {
        Step::Same => step,
        completed => completed,
    }
}

/// Replay a fixture to completion, including a save's later frames.
pub fn completed(
    host: &reovim_client::Host,
    tui: &mut reovim_client_tui::Tui,
    keys: &str,
) -> reovim_client_tui::Step {
    let sequence = reovim_rig::save_state(host).map_or(0, |s| s.sequence);
    let step = reovim_rig::typed(tui, keys);
    if matches!(step, reovim_client_tui::Step::Quit(_)) {
        return step;
    }
    match reovim_rig::finish_write_since(host, tui, sequence) {
        reovim_client_tui::Step::Same => step,
        completed => completed,
    }
}

/// A retained Buffer has a usable declared looks provider under Vim.
pub fn assert_looks(host: &Host, number: &str) {
    use reovim_client_api::looks;
    use reovim_kernel_interface::{Calls, Rights};
    let ctx = host.own();
    let node = cell::resolve(&ctx, ROOT, &format!("/self/vim/{number}/looks"))
        .unwrap();
    assert!(ops::info(&ctx, node).unwrap().apis.contains(&looks::hash()));
    let h = ctx.open(node, Rights::READ).unwrap();
    let mut calls: &dyn reovim_kernel_interface::Calls = &ctx;
    let found = looks::Call(&mut calls, h)
        .runs(looks::Range { from: 0, to: 64, window: NONE })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(found.items, []);
}

pub fn current_window(host: &Host) -> reovim_kernel_interface::Rd {
    use reovim_client_api::windows::windows;
    use reovim_kernel_interface::{Calls, Rights};
    let mut ctx = &host.own() as &dyn Calls;
    let rd = cell::resolve(ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let window = windows::Call(&mut ctx, h).current().unwrap().window;
    ops::close(ctx, h).unwrap();
    window
}

/// Run a command of Vim's as another program does, with no keys.
pub fn call(host: &Host, name: &str) {
    use reovim_sdk::dynamic::Value;
    use reovim_sdk::{cell, dynamic, ops, walk::ROOT};
    let ctx = host.own();
    let path = format!("/self/vim/bin/{name}");
    let command = cell::resolve(&ctx, ROOT, &path).unwrap();
    let (hash, method) = ops::method(&ctx, command, "value").unwrap();
    let input = Value::Record(vec![
        ("surface".into(), Value::Utf8("/self/vim".into())),
        ("args".into(), Value::Record(Vec::new())),
    ]);
    let input = dynamic::encode(&method.input, &input).unwrap();
    ops::call(&ctx, command, hash, &method, input).unwrap();
}

/// Another Client over the file `f`, who edits it right after each answer
/// that a Client got about its text, while the cell is set. An edit puts a
/// new byte over the first `len`.
pub fn restless(rig: &Rig, len: u64) -> Rc<Cell<bool>> {
    let mut peer = rig.client();
    let source = peer.resolve("/module/fs/root/f").unwrap();
    let opener = peer.resolve("/module/text/open").unwrap();
    let out = peer.call_by_name(opener, "open", encode(&source)).unwrap();
    let over: Rd = decode(&out).unwrap();
    let h = peer.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
    let (peer, on) = (RefCell::new((peer, 0_u8)), Rc::new(Cell::new(false)));
    let edits = on.clone();
    rig.observe(move |op| {
        let text = match op {
            Op::Read { .. } => true,
            Op::Call { api, .. } => {
                [bytes::hash(), pages::hash()].contains(api)
            }
            _ => false,
        };
        // The requests of this Client come through here as well.
        let Ok(mut peer) = peer.try_borrow_mut() else { return };
        if !text || !edits.get() {
            return;
        }
        let (client, made) = &mut *peer;
        *made = (*made + 1) % 26;
        let edit = bytes::Edit { at: 0, len, bytes: vec![b'A' + *made] };
        let mut call = bytes::Call(client.tree(), h);
        let expected = call.snapshot().unwrap().revision;
        call.replace(bytes::Replace { expected, edits: vec![edit] }).unwrap();
    });
    on
}
