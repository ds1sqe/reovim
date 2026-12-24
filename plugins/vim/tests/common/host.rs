//! The engine with what a host does for it, for whole runs of keys.

use std::collections::VecDeque;

use reovim_client_api::resolver::{Input, Outcome, Released, Reply};
use reovim_client_api::{NONE, keyboard::Press, origin, reply};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Edit, Effect, Fed, Filled, Key, Want, ex_parts};
use reovim_search_api::search::Match;

use super::{Vim, on};

/// The host's part: the queue, the clipboard, searches and history.
pub struct Host {
    pub vim: Vim,
    text: String,
    steps: Vec<String>,
    at: usize,
    queue: VecDeque<Input>,
    /// What another Client makes of the text before the next key that
    /// waits in the queue.
    pub between: Option<String>,
}

impl Host {
    pub fn new(text: &str) -> Self {
        Self::with(on(text), text)
    }

    /// `vim` shows `text` already.
    pub fn with(vim: Vim, text: &str) -> Self {
        let text = text.to_string();
        let steps = vec![text.clone()];
        let queue = VecDeque::new();
        Self { vim, text, steps, at: 0, queue, between: None }
    }

    /// How many changes an undo can take back.
    pub const fn changes(&self) -> usize {
        self.at
    }

    pub fn typed(&mut self, key: Key) {
        self.queue.push_back(coded(key.code(), origin::TYPED));
        // A macro may run itself without end.
        let mut left = 200;
        while let Some(input) = self.queue.pop_front().filter(|_| left > 0) {
            self.ran(input);
            left -= 1;
        }
        self.queue.clear();
    }

    fn ran(&mut self, input: Input) {
        let effect = self.vim.key(input);
        self.answered(effect);
        let released = self.vim.released();
        self.first(released);
        if self.vim.rung() {
            self.queue.clear();
            self.vim.cancel();
        }
        self.shown();
        if !self.queue.is_empty()
            && let Some(text) = self.between.take()
        {
            self.changed(&text);
        }
    }

    /// `inputs` before everything that waits.
    fn first(&mut self, inputs: Vec<Input>) {
        for input in inputs.into_iter().rev() {
            self.queue.push_front(input);
        }
    }

    fn answered(&mut self, mut effect: Effect) {
        while let Some(next) = self.answer(effect) {
            effect = next;
        }
    }

    /// Does what `effect` asks, and what the answer to it asks next.
    fn answer(&mut self, effect: Effect) -> Option<Effect> {
        match effect {
            Effect::Resolve(input) => {
                Some(self.vim.told(|vim| vim.resolved(resolve(&input))))
            }
            Effect::Tree(want) => {
                Some(self.vim.told(|vim| vim.tree_found(want.epoch, None)))
            }
            Effect::Search(want) => Some(self.found(&want)),
            Effect::Clipboard(continuation) => {
                let reply = Reply {
                    continuation,
                    kind: reply::PASTED,
                    text: String::from("p\n\nq"),
                    error: 0,
                };
                Some(self.vim.told(|vim| vim.reply(&reply)))
            }
            Effect::Command(command) => Some(self.ex(&command.line)),
            other => {
                self.take(other);
                None
            }
        }
    }

    fn take(&mut self, effect: Effect) {
        match effect {
            Effect::Undo => self.walked(self.at.saturating_sub(1)),
            Effect::Redo => {
                self.walked((self.at + 1).min(self.steps.len() - 1));
            }
            Effect::Fed(fed) => self.fed(&fed),
            Effect::Edits(edits) => edits.iter().for_each(|e| self.edit(e)),
            _ => {}
        }
    }

    fn fed(&mut self, fed: &Fed) {
        let from = if fed.repeat { origin::REPEAT } else { origin::FED };
        self.first(fed.keys.iter().map(|&k| coded(k, from)).collect());
    }

    fn edit(&mut self, edit: &Edit) {
        let at = usize::try_from(edit.at).unwrap();
        let end = at + usize::try_from(edit.len).unwrap();
        self.text.replace_range(at..end, &edit.text);
        if !edit.join {
            self.steps.truncate(self.at + 1);
            self.steps.push(String::new());
            self.at += 1;
        }
        self.steps[self.at].clone_from(&self.text);
    }

    /// `:d`, `:s`, `:g` and `:set`, as their commands run them.
    fn ex(&mut self, line: &str) -> Effect {
        let (mut range, name, _, rest) = ex_parts(line);
        if name == "g" && range.is_empty() {
            range = "%";
        }
        let Ok(lines) = self.vim.lines_of(range) else {
            return Effect::Nothing;
        };
        match name {
            "d" => self.vim.ran(|vim| vim.delete(lines, rest)),
            "s" => {
                let rest = rest.strip_prefix('/').unwrap_or(rest);
                self.vim.ran(|vim| vim.substitute(lines, rest))
            }
            "g" => self.each(lines, rest),
            "set" => self.vim.ran(|vim| vim.set(rest)),
            _ => Effect::Nothing,
        }
    }

    /// `:g`: its command on every line it picked.
    fn each(&mut self, lines: (usize, usize), rest: &str) -> Effect {
        if !self.vim.picked(lines, rest, false) {
            return Effect::Nothing;
        }
        while let Some(effect) = self.vim.next_marked() {
            self.answered(effect);
        }
        self.vim.unpicked();
        Effect::Nothing
    }

    fn found(&mut self, want: &Want) -> Effect {
        let found: Vec<_> = self
            .text
            .match_indices(want.pattern.as_str())
            .filter(|(_, m)| !m.is_empty())
            .map(|(at, m)| Match {
                over: NONE,
                at: at as u64,
                len: m.len() as u64,
            })
            .collect();
        self.vim.told(|vim| vim.matched(want.epoch, &found, Filled::Whole))
    }

    /// Another Client made `text` of the text.
    pub fn changed(&mut self, text: &str) {
        self.text = text.into();
        self.steps = vec![text.into()];
        self.at = 0;
        self.vim.loaded(text.as_bytes());
        self.vim.changed_elsewhere();
    }

    fn walked(&mut self, to: usize) {
        if to == self.at {
            self.vim.history_refused();
        }
        self.at = to;
        self.text.clone_from(&self.steps[self.at]);
        self.vim.loaded(self.text.as_bytes());
    }

    /// What a host reads after every key.
    fn shown(&mut self) {
        assert_eq!(self.vim.text(), self.text, "the edits make the text");
        let view = self.vim.view(3);
        for at in view.spans.iter().flat_map(|s| [s.from, s.to]) {
            assert!(at <= self.text.len() as u64 + 1, "a span past the text");
        }
        let cursor = usize::try_from(view.cursor).unwrap();
        assert!(self.text.is_char_boundary(cursor), "a cursor in a char");
        let _ = self.vim.status();
    }
}

const fn coded(key: u64, origin: u64) -> Input {
    let press = Press { key, when: 1, source: NONE };
    Input { press, origin, released: false }
}

/// What the bundled `resolve/insert.fipe` answers.
fn resolve(input: &Input) -> Outcome {
    match Key::of(input.press.key) {
        Some(Key::Char(c)) => Outcome::Insert(u64::from(c)),
        Some(Key::Enter) => Outcome::Newline,
        Some(Key::Tab) => Outcome::Insert(9),
        Some(Key::Backspace) => Outcome::Backspace,
        Some(Key::Left) => Outcome::Left,
        Some(Key::Right) => Outcome::Right,
        Some(Key::Up) => Outcome::Up,
        Some(Key::Down) => Outcome::Down,
        Some(Key::Home) => Outcome::Home,
        Some(Key::End) => Outcome::End,
        Some(Key::Esc) => Outcome::Leave,
        Some(Key::Alt(c)) => Outcome::Release(Released {
            keys: vec![Key::Esc.code(), Key::Char(c).code()],
        }),
        _ => Outcome::Nothing,
    }
}

pub type Row = (&'static str, &'static str, (usize, usize), &'static str);

/// Each row's keys typed over `text`, and what they leave: the text, the
/// cursor and the unnamed register, with the insert resolver and without.
/// `|` ends a line.
pub fn check(text: &str, rows: &[Row]) {
    let lines = |text: &str| text.replace('|', "\n");
    let both = rows.iter().flat_map(|row| [(row, false), (row, true)]);
    for ((typed, left, cursor, register), scripted) in both {
        let mut host = Host::new(&(lines(text) + "\n"));
        host.vim.resolve_insert(scripted);
        for key in keys(typed).unwrap() {
            host.typed(key);
        }
        let held = host.vim.stored('"');
        let held = held.strip_suffix('\n').unwrap_or(&held);
        let text = host.vim.text();
        let text = text.strip_suffix('\n').unwrap_or(text);
        let got = (text, host.vim.position(), held);
        let expected = (&*lines(left), *cursor, &*lines(register));
        assert_eq!(got, expected, "{typed} scripted: {scripted}");
    }
}
