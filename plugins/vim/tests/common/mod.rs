//! What every test of the engine starts from. Each test binary
//! compiles this on its own and uses what it needs.
#![allow(dead_code)]

pub mod host;

use reovim_client_api::keyboard::Press;
use reovim_client_api::{NONE, origin, resolver::Input};
use reovim_client_sh::{Act, Line};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{
    Edit, Effect, Fed, Key, Mode, Vim as Engine, edited, keyed,
};

/// A test host for the engine's external line and macro handovers.
#[derive(Default)]
pub struct Vim {
    engine: Engine,
    ex: Line,
    search: Line,
    recorded: Vec<u64>,
}

impl core::ops::Deref for Vim {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.engine
    }
}

impl core::ops::DerefMut for Vim {
    fn deref_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

impl Vim {
    pub fn key(&mut self, input: Input) -> Effect {
        match (input.origin, input.released, self.engine.recording()) {
            (origin::TYPED, false, Some(_)) => {
                self.recorded.push(input.press.key);
            }
            (origin::TYPED, false, None) => self.recorded.clear(),
            _ => (),
        }
        let opened = self.engine.mode() == Mode::Command;
        let effect =
            if opened { self.line_key(input) } else { self.engine.key(input) };
        if !opened && let Some((label, text)) = self.engine.prompt_session() {
            let text = text.to_string();
            self.line(label).put(0, &text);
        }
        if let Effect::Recorded(name) = effect {
            self.recorded.pop();
            self.engine.recorded_keys(name, &self.recorded);
            self.recorded.clear();
            Effect::Moved
        } else {
            effect
        }
    }

    const fn line(&mut self, label: char) -> &mut Line {
        if label == ':' { &mut self.ex } else { &mut self.search }
    }

    fn line_key(&mut self, input: Input) -> Effect {
        let Some(key) = Key::of(input.press.key) else {
            return Effect::Nothing;
        };
        let label = self.engine.prompt_session().unwrap().0;
        self.engine.prompt_input(input);
        let key = if key == Key::Ctrl('j') { Key::Enter } else { key };
        let line = self.line(label);
        let act = if matches!(key, Key::Esc | Key::Alt(_))
            || (key == Key::Backspace && line.text().is_empty())
        {
            Act::Quit
        } else {
            line.key(key)
        };
        match act {
            Act::Redraw => {
                let text = self.line(label).text().to_string();
                self.engine.prompt_changed(text)
            }
            Act::Submit(text) => self.engine.prompt_submitted(text),
            Act::Quit => {
                self.line(label).put(0, "");
                self.engine.prompt_cancelled()
            }
            _ => Effect::Nothing,
        }
    }
}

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
        let effect = match effect {
            Effect::Tree(want) => vim.tree_found(want.epoch, None),
            effect => effect,
        };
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
    if let Effect::Tree(want) = last {
        last = vim.tree_found(want.epoch, None);
    }
    let mut released = vim.released();
    while !released.is_empty() {
        last = vim.key(released.remove(0));
        if let Effect::Tree(want) = last {
            last = vim.tree_found(want.epoch, None);
        }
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
        let effect = match effect {
            Effect::Tree(want) => vim.tree_found(want.epoch, None),
            effect => effect,
        };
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
