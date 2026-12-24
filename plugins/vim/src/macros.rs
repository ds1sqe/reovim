//! Macro register encoding and replay state.
//!
//! Control spelling covers ASCII letters and @, [, \, ], ^, _, ?.
//! Tab, Enter and Esc are the canonical i, m and [ aliases; ? is DEL.
//! Arbitrary constructed Unicode Ctrl values are outside this spelling,
//! not additional control characters promised to round-trip.

use crate::pasted::Pasted;
use crate::visual::{Run, again::Size};
use crate::{Effect, Fed, Key, Kind, Mode, Pending, Register, Vim};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{one_line, origin, resolver::Outcome};

/// Maximum fed keys in one run; typed input starts a fresh budget.
pub const BUDGET: usize = 100_000;

/// Recorded state survives a stay; execution flags belong to one stay.
#[derive(Debug, Default)]
pub struct Macros {
    pub recording: Option<char>,
    pub last: Option<char>,
    pub last_ex: String,
    pub fed: bool,
    pub joined: bool,
    /// Where the cursor was when the run was typed, for its undo.
    pub began: Option<Began>,
    /// The run has found nothing to change so far, which is a step.
    pub idle: bool,
    /// The runs over lines under way, the innermost last.
    pub(crate) runs: Vec<Run>,
    /// The last error on one of their lines, said again at their end.
    pub(crate) failed: Option<String>,
}

/// Where a run was typed, and the column wanted there.
pub type Began = ((usize, usize), usize);

impl Macros {
    /// A person's key: no run is under way.
    pub(crate) fn typed(&mut self) {
        self.joined = false;
        self.began = None;
        self.idle = false;
        self.runs.clear();
        self.failed = None;
    }
}

/// What made the selection, and so what `.` makes it with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Made {
    /// The record's keys, which are typed again.
    #[default]
    Keys,
    /// `gv`: `.` takes one of its size.
    Size,
    /// A scroll, the wheel or `<BS>` moved its end, or a counted start
    /// had no room: by its size too, but `p` and `P` put as in Normal mode.
    Scroll,
}

/// What `.` needs: the keys of the command under way and of the last
/// change.
#[derive(Debug, Default)]
pub struct Repeat {
    pub record: Vec<Key>,
    pub last: Vec<Key>,
    /// Where the record's last whole Visual command begins.
    pub selected: usize,
    /// The register named for that command, before it or among its keys.
    pub register: Option<char>,
    pub made: Made,
    /// What the last operator on a selection took.
    pub size: Option<Size>,
    /// `.` is feeding keys back in.
    pub replaying: bool,
    /// A repeat's keys are at the queue's front and none of them has
    /// edited yet: the first that does pushes the undo cursor, as a
    /// typed change's first edit does. One stay's, cleared by
    /// `leave()`.
    pub first: bool,
}

fn encode(keys: &[Key], pasted: &Pasted) -> String {
    let mut text = String::new();
    for &key in keys {
        let c = match key {
            Key::Char(c @ '\u{e000}'..='\u{e00d}') => {
                text.push('\u{e00a}');
                c
            }
            Key::Char(c) => c,
            Key::Esc => '\u{1b}',
            Key::Enter => '\r',
            Key::ShiftEnter => '\u{e008}',
            Key::CtrlEnter => '\u{e009}',
            Key::Tab => '\t',
            Key::Ctrl('?') => '\u{7f}',
            Key::Ctrl(c) => char::from_u32(u32::from(c) & 31).unwrap(),
            Key::Backspace => '\u{e000}',
            Key::Left => '\u{e001}',
            Key::Right => '\u{e002}',
            Key::Up => '\u{e003}',
            Key::Down => '\u{e004}',
            Key::Home => '\u{e005}',
            Key::End => '\u{e006}',
            Key::Delete => '\u{e00d}',
            Key::Alt(c) => {
                text.push('\u{e007}');
                c
            }
            Key::Paste(number) => {
                let kept = pasted.text(number).unwrap_or_default();
                text.push('\u{e00b}');
                escape(&kept, &mut text);
                '\u{e00c}'
            }
        };
        text.push(c);
    }
    text
}

/// `count` in front of `keys`, in place of their own before and after
/// an operator. A Visual change keeps its own behind it, as in nvim:
/// `3Vd` and then `2.` is `23Vd`.
fn recount(keys: &mut Vec<Key>, count: usize) {
    let digits = |keys: &[Key]| {
        keys.iter().take_while(|key| crate::is_digit(**key)).count()
    };
    let own = digits(keys);
    let selects =
        matches!(keys.get(own), Some(Key::Char('v' | 'V') | Key::Ctrl('v')));
    if !selects {
        keys.drain(..own);
        let after = operator_end(keys);
        // A `0` there is the motion.
        if keys.get(after) != Some(&Key::Char('0')) {
            keys.drain(after..after + digits(&keys[after..]));
        }
    }
    let count = alloc::format!("{count}");
    keys.splice(..0, count.chars().map(Key::Char));
}

/// As nvim, `.` after `"1p` puts from `"2`, and then from `"3`.
fn next_register(keys: &mut [Key]) {
    let own = keys.iter().take_while(|key| crate::is_digit(**key)).count();
    if let [Key::Char('"'), Key::Char(name @ '1'..='8'), ..] = &mut keys[own..]
    {
        *name = char::from(*name as u8 + 1);
    }
}

/// Where a register and an operator at the front of `keys` end.
fn operator_end(keys: &[Key]) -> usize {
    let named = if keys.first() == Some(&Key::Char('"')) { 2 } else { 0 };
    let Some(Key::Char(first)) = keys.get(named) else { return 0 };
    match first {
        'd' | 'c' | 'y' | '>' | '<' => named + 1,
        'g' => named + 2,
        _ => 0,
    }
}

/// A paste in a register: its text, no char of which ends it.
fn escape(pasted: &str, text: &mut String) {
    for c in pasted.chars() {
        if matches!(c, '\u{e000}'..='\u{e00d}') {
            text.push('\u{e00a}');
        }
        text.push(c);
    }
}

fn unescaped(chars: &mut impl Iterator<Item = char>) -> String {
    let mut text = String::new();
    while let Some(c) = chars.next().filter(|&c| c != '\u{e00c}') {
        text.push(if c == '\u{e00a}' { chars.next().unwrap_or(c) } else { c });
    }
    text
}

fn decode(
    mut chars: impl Iterator<Item = char>,
    pasted: &mut Pasted,
) -> Vec<Key> {
    let mut keys = Vec::new();
    while keys.len() < BUDGET + 1 {
        let Some(c) = chars.next() else { break };
        let key = match c {
            '\u{1b}' => Key::Esc,
            '\u{7f}' => Key::Ctrl('?'),
            '\r' => Key::Enter,
            '\t' => Key::Tab,
            '\u{e000}' => Key::Backspace,
            '\u{e001}' => Key::Left,
            '\u{e002}' => Key::Right,
            '\u{e003}' => Key::Up,
            '\u{e004}' => Key::Down,
            '\u{e005}' => Key::Home,
            '\u{e006}' => Key::End,
            '\u{e00d}' => Key::Delete,
            '\u{e008}' => Key::ShiftEnter,
            '\u{e009}' => Key::CtrlEnter,
            '\u{e007}' => chars.next().map_or(Key::Char(c), Key::Alt),
            '\u{e00a}' => Key::Char(chars.next().unwrap_or(c)),
            '\u{e00b}' => pasted.keep(&unescaped(&mut chars)),
            '\0' | '\u{1c}'..='\u{1f}' => {
                Key::Ctrl(char::from_u32(u32::from(c) + 64).unwrap())
            }
            '\u{1}'..='\u{1a}' => {
                Key::Ctrl(char::from_u32(u32::from(c) + 96).unwrap())
            }
            _ => Key::Char(c),
        };
        keys.push(key);
    }
    keys
}

/// Whether a pair that does nothing here is no refusal in Neovim: Esc,
/// `<C-\><C-n>`, and the marks that are not kept here.
pub fn is_quiet(first: char, key: Key) -> bool {
    match (first, key) {
        (_, Key::Esc) | ('\\', Key::Ctrl('n' | 'g')) => true,
        ('m', Key::Char(c)) => c.is_ascii_digit() || "'`[]<>\"".contains(c),
        _ => false,
    }
}

impl Vim {
    /// The Visual command under way is given up: the record keeps the
    /// selection's keys before it, and nothing without a selection.
    pub(crate) fn unrecorded(&mut self) {
        let keep = match self.mode {
            Mode::Visual(_) => self.repeat.selected,
            _ => 0,
        };
        self.repeat.record.truncate(keep);
    }

    pub(crate) fn record_into(&mut self, name: char) -> Effect {
        self.macros.recording = Some(name);
        self.repeat.record.clear();
        Effect::Moved
    }

    pub(crate) const fn recorded(&mut self) -> Effect {
        let Some(name) = self.macros.recording.take() else {
            return Effect::Nothing;
        };
        Effect::Recorded(name)
    }

    /// Store the keys recorded by the host before focus dispatch.
    /// Upper-case names append using the ordinary register policy.
    pub fn recorded_keys(&mut self, name: char, keys: &[u64]) {
        let keys =
            keys.iter().filter_map(|code| Key::of(*code)).collect::<Vec<_>>();
        let text = encode(&keys, &self.pasted);
        let taken = Register { text, kind: Kind::Char };
        if name.is_ascii_uppercase() {
            self.append(name.to_ascii_lowercase(), &taken);
        } else {
            self.registers.insert(name, taken);
        }
        // A selection it ended in goes on, and what `.` types with it.
        if !matches!(self.mode, Mode::Visual(_)) {
            self.repeat.record.clear();
        }
    }

    pub(crate) fn macro_run(&mut self, name: char, count: usize) -> Effect {
        self.repeat.record.clear();
        self.keep_want = true;
        let name = if name == '@' { self.macros.last } else { Some(name) };
        let Some(name) = name else {
            return self.error("E748: No previously used register");
        };
        if name == ':' && self.macros.last_ex.is_empty() {
            return self.error("E30: No previous command line");
        }
        self.macros.last = Some(name);
        if !self.macros.fed {
            self.macros.began = Some((self.position(), self.window.want));
        }
        let (head, text, tail) = if name == ':' {
            (":", self.macros.last_ex.as_str(), "\r")
        } else if let Some(held) =
            self.registers.get(&name.to_ascii_lowercase())
        {
            let tail = match held.kind {
                Kind::Line => "\n",
                _ => "",
            };
            ("", held.text.as_str(), tail)
        } else {
            ("", "", "")
        };
        let chars = head.chars().chain(text.chars()).chain(tail.chars());
        let keys = decode(chars, &mut self.pasted);
        let len = keys.len().saturating_mul(count).min(BUDGET + 1);
        let keys = keys.iter().copied().cycle().take(len).collect::<Vec<_>>();
        Effect::Fed(Fed { keys: crate::coded(&keys), repeat: false })
    }

    /// `.`: the last change's keys for the queue to run, with `count`
    /// when there is one.
    pub(crate) fn replay(&mut self, count: usize) -> Effect {
        self.repeat.record.clear();
        self.keep_want = true;
        let mut keys = self.repeat.last.clone();
        if keys.is_empty() {
            return Effect::Nothing;
        }
        if count > 0 {
            recount(&mut keys, count);
        }
        next_register(&mut keys);
        if self.uneditable().is_none() {
            self.repeat.last.clone_from(&keys);
        }
        self.repeat.first = true;
        Effect::Fed(Fed { keys: crate::coded(&keys), repeat: true })
    }

    pub(crate) const fn ring(&mut self) {
        self.bell = true;
    }

    /// A command is left before its end, and nothing waits any more.
    pub(crate) fn given_up(&mut self) {
        self.pending = Pending::default();
        self.unrecorded();
        self.keep_want = true;
    }

    /// `<C-\><C-n>`, and `<C-g>`, leave Insert as Esc does.
    pub(crate) fn normal_prefix(&mut self, key: Key) -> Option<Outcome> {
        let first = self.pending.key.take();
        match key {
            Key::Ctrl('\\') => {
                self.pending.key = Some('\\');
                Some(Outcome::Nothing)
            }
            Key::Ctrl('n' | 'g') if first == Some('\\') => {
                // As nvim, what the count has left is not typed.
                self.repeating = crate::insert::Repeating::default();
                Some(Outcome::Leave)
            }
            _ => None,
        }
    }

    /// Ring for a command that is refused. As nvim, up and down go on
    /// at the column wanted before it.
    pub(crate) const fn declined(&mut self) -> Effect {
        self.ring();
        self.keep_want = true;
        Effect::Nothing
    }

    /// Takes the bell raised by an unsuccessful command.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"a\n");
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('h'), origin::TYPED, &none));
    /// assert!(vim.rung());
    /// assert!(!vim.rung());
    /// ```
    pub fn rung(&mut self) -> bool {
        core::mem::take(&mut self.bell)
    }

    /// A bell or the replay budget: what a macro fed goes and what a
    /// person typed stays. So a macro that ends inside a prefix
    /// cannot be finished by the next typed key.
    ///
    /// Only what the engine still holds: what it has let go is the
    /// host's queue's, which sweeps it by the same origin.
    ///
    /// The selection of a `.` goes too, for the operator that would
    /// have ended it never comes. A macro's stays, as in Neovim.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Mode, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"a\n");
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('V'), origin::REPEAT, &none));
    /// vim.cancel();
    /// assert_eq!(vim.mode(), Mode::Normal);
    /// ```
    pub fn cancel(&mut self) {
        self.held.keys.retain(|input| input.origin == origin::TYPED);
        if self.repeat.replaying && matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
    }

    pub fn error(&mut self, message: &str) -> Effect {
        // A line end in a name would hide the reason behind it.
        self.failed_output(one_line(message).into_owned())
    }

    /// Say what a failed run put out: [`Self::error`] with its lines kept.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.error("no \"a\nb\"");
    /// assert_eq!(vim.notice().2, "no \"a^Jb\"");
    /// vim.failed_output("one\ntwo".into());
    /// assert_eq!(vim.notice().2, "one\ntwo");
    /// assert!(vim.rung());
    /// ```
    pub fn failed_output(&mut self, message: String) -> Effect {
        if !self.macros.runs.is_empty() {
            self.macros.failed = Some(message.clone());
        }
        self.noted(3, message);
        self.ring();
        Effect::Moved
    }

    /// Say what went wrong and go on: unlike [`Self::error`], no bell,
    /// so a macro and the keys behind it still run.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.warn("W: not stored");
    /// assert_eq!(vim.notice().2, "W: not stored");
    /// assert!(!vim.ringing());
    /// ```
    pub fn warn(&mut self, message: &str) {
        self.noted(4, one_line(message).into_owned());
    }

    /// Edits of a fed or global run share its first revision.
    pub(crate) fn continued(&mut self, effect: &mut Effect) {
        let Effect::Edits(edits) = effect else { return };
        if !(self.macros.fed || self.global.busy) {
            return;
        }
        for edit in edits {
            edit.join |= self.macros.joined;
            self.macros.joined = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use reovim_client_api::origin::{FED, TYPED};

    use crate::{Effect, Fed, Key, Vim, coded, tapped};

    fn encode(keys: &[Key]) -> String {
        super::encode(keys, &Pasted::default())
    }

    fn decode(chars: impl Iterator<Item = char>) -> Vec<Key> {
        super::decode(chars, &mut Pasted::default())
    }

    #[test]
    fn a_paste_in_a_register_is_text_again_and_ends_where_it_ended() {
        let mut pasted = Pasted::default();
        let text = "a\u{1b}\u{e00c}\u{e00a}\n\u{e000}";
        let keys = [Key::Char('i'), pasted.keep(text), Key::Esc];
        let register = super::encode(&keys, &pasted);
        let mut other = Pasted::default();
        let again = super::decode(register.chars(), &mut other);
        assert_eq!(again, [Key::Char('i'), other.keep(text), Key::Esc]);
        assert_eq!(again.len(), 3);
    }

    /// The keys a run answers with, as the record spells them.
    fn replayed(keys: &[Key]) -> Effect {
        Effect::Fed(Fed { keys: coded(keys), repeat: false })
    }

    #[test]
    fn decoding_stops_at_the_key_budget_without_reading_the_tail() {
        let text = alloc::format!("{}\u{e007}éTAIL", "x".repeat(BUDGET));
        let consumed = core::cell::Cell::new(0);
        let mut chars = text.chars().inspect(|_| {
            consumed.set(consumed.get() + 1);
        });
        let keys = decode(chars.by_ref());
        assert_eq!(
            consumed.get(),
            BUDGET + 2,
            "the last key is a complete two-scalar Alt, then reading stops"
        );
        assert_eq!(keys.last(), Some(&Key::Alt('é')));
        assert_eq!(chars.collect::<String>(), "TAIL");
    }

    #[test]
    fn bounded_preparation_preserves_repetition_and_implicit_keys() {
        let mut vim = Vim::default();
        vim.registers.insert(
            'a',
            Register { text: String::from("x"), kind: Kind::Line },
        );
        assert_eq!(
            vim.macro_run('a', 2),
            replayed(&[
                Key::Char('x'),
                Key::Ctrl('j'),
                Key::Char('x'),
                Key::Ctrl('j'),
            ])
        );
        vim.macros.last_ex = String::from("write");
        assert_eq!(
            vim.macro_run(':', 1),
            replayed(&[
                Key::Char(':'),
                Key::Char('w'),
                Key::Char('r'),
                Key::Char('i'),
                Key::Char('t'),
                Key::Char('e'),
                Key::Enter,
            ])
        );
        vim.registers.get_mut(&'a').unwrap().text = "x".repeat(BUDGET + 2);
        assert_eq!(
            vim.macro_run('a', 2),
            replayed(&alloc::vec![Key::Char('x'); BUDGET + 1])
        );
        vim.macros.last_ex = "x".repeat(BUDGET + 2);
        let mut expected = alloc::vec![Key::Char('x'); BUDGET + 1];
        expected[0] = Key::Char(':');
        assert_eq!(vim.macro_run(':', 2), replayed(&expected));
    }

    #[test]
    fn every_reserved_literal_round_trips_without_becoming_a_key() {
        let keys: Vec<_> = ('\u{e000}'..='\u{e00d}')
            .flat_map(|c| [Key::Char(c), Key::Char('x'), Key::Alt(c)])
            .collect();
        assert_eq!(decode(encode(&keys).chars()), keys);
        assert_eq!(decode("\u{e00a}".chars()), [Key::Char('\u{e00a}')]);
    }

    #[test]
    fn every_key_round_trips_and_controls_have_canonical_spellings() {
        let keys = [
            Key::Char('é'),
            Key::ShiftEnter,
            Key::CtrlEnter,
            Key::Esc,
            Key::Enter,
            Key::Tab,
            Key::Ctrl('a'),
            Key::Ctrl('j'),
            Key::Ctrl('@'),
            Key::Ctrl('\\'),
            Key::Ctrl(']'),
            Key::Ctrl('^'),
            Key::Ctrl('_'),
            Key::Backspace,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::Delete,
            Key::Alt('é'),
        ];
        assert_eq!(decode(encode(&keys).chars()), keys);
        assert_eq!(
            ['4', '5', '6', '7'].map(Key::control),
            ['\\', ']', '^', '_'].map(Key::Ctrl)
        );
        assert_eq!(
            decode(
                encode(&[Key::Ctrl('i'), Key::Ctrl('m'), Key::Ctrl('[')])
                    .chars()
            ),
            [Key::Tab, Key::Enter, Key::Esc]
        );
        assert_eq!(decode("\n".chars()), [Key::Ctrl('j')]);
    }

    #[test]
    fn del_is_control_question_mark_not_control_underscore() {
        assert_eq!(encode(&[Key::Ctrl('?')]), "\u{7f}");
        assert_eq!(decode("\u{7f}".chars()), [Key::Ctrl('?')]);
        assert_ne!(encode(&[Key::Ctrl('?')]), encode(&[Key::Ctrl('_')]));
    }

    #[test]
    fn leave_keeps_recording_and_last_run_but_ends_the_revision() {
        let mut vim = Vim::default();
        vim.loaded(b"abc\n");
        for key in [Key::Char('q'), Key::Char('a')] {
            vim.key(tapped(key, TYPED));
        }
        vim.key(tapped(Key::Char('l'), TYPED));
        vim.key(tapped(Key::Char('x'), FED));
        vim.ring();
        vim.macros.last = Some('b');
        vim.macros.last_ex = String::from("write");
        vim.leave();
        assert_eq!(vim.macros.recording, Some('a'));
        assert_eq!(vim.macros.last, Some('b'));
        assert_eq!(vim.macros.last_ex, "write");
        assert!(!vim.macros.fed);
        assert!(!vim.macros.joined);
        assert!(!vim.rung());
    }

    #[test]
    fn nested_dot_restores_the_callers_fed_context() {
        let mut vim = Vim::default();
        vim.loaded(b"abcdef\n");
        vim.key(tapped(Key::Char('x'), TYPED));
        let effect = vim.key(tapped(Key::Char('.'), FED));
        assert!(matches!(effect, Effect::Fed(..)), "keys for the queue");
        assert!(vim.macros.fed);
        assert!(!vim.repeat.replaying);
    }
}
