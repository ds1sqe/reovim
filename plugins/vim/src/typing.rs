//! What the keys of Insert and Replace mode do, and what `.`, a count
//! and Ctrl-A type of them again.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::Key;
use reovim_client_api::resolver::Outcome;

use crate::insert::Typed;
use crate::motion::next_cell;
use crate::operator::whitespace;
use crate::{Effect, Kind, Mode, Pos, Put, Register, Vim, collect};

/// Ctrl-R and Ctrl-V, which wait for the keys that say what to put.
const REGISTER: char = '\u{12}';
const LITERAL: char = '\u{16}';

/// The insert under way.
#[derive(Debug, Default)]
pub struct Typing {
    /// Where it began, or went on after a move left of that. Ctrl-W and
    /// Ctrl-U stop there once.
    pub start: Option<Pos>,
    /// Ctrl-W or Ctrl-U was typed, and no move changes `start` again.
    fixed: bool,
    stage: Stage,
    /// The pointer was last to move in it. What is typed then is all
    /// that `.` repeats.
    pointed: bool,
    /// Where the typed keys begin among those of the command.
    from: usize,
    /// Where the keys of a Ctrl-R or Ctrl-V begin.
    prefix: usize,
    number: Number,
    /// How Ctrl-R puts it: Ctrl-O as it is, Ctrl-P indented as here.
    put: Option<char>,
    /// The letter just typed.
    letter: Option<char>,
    /// The indent that Ctrl-D after `^` took from this line only.
    indent: Option<String>,
    /// What the last insert typed, for Ctrl-A.
    last: Vec<Key>,
}

/// What was last in the insert.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Entered,
    Typed,
    Moved,
}

/// The number of a character after Ctrl-V, as far as it is typed.
#[derive(Clone, Copy, Debug, Default)]
struct Number {
    radix: u32,
    /// The digits it may still have.
    left: u8,
    value: u32,
    typed: bool,
    /// Any character, not one byte.
    wide: bool,
}

impl Number {
    /// The number that `c` begins.
    const fn named(c: char) -> Option<Self> {
        let (radix, left, wide) = match c {
            'x' | 'X' => (16, 2, false),
            'o' | 'O' => (8, 3, false),
            'u' => (16, 4, true),
            'U' => (16, 8, true),
            _ => return None,
        };
        Some(Self { radix, left, value: 0, typed: false, wide })
    }
}

/// How far a key takes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Back {
    Char,
    Word,
    Line,
}

const fn moves(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Left
            | Outcome::Right
            | Outcome::Up
            | Outcome::Down
            | Outcome::Home
            | Outcome::End
    )
}

const fn plain(key: Key) -> Option<Outcome> {
    Some(match key {
        Key::Char(c) => Outcome::Insert(c as u64),
        Key::Enter | Key::Ctrl('j' | 'm') => Outcome::Newline,
        Key::Tab | Key::Ctrl('i') => Outcome::Insert('\t' as u64),
        Key::Backspace | Key::Ctrl('h') => Outcome::Backspace,
        Key::Left => Outcome::Left,
        Key::Right => Outcome::Right,
        Key::Up => Outcome::Up,
        Key::Down => Outcome::Down,
        Key::Home => Outcome::Home,
        Key::End => Outcome::End,
        Key::Esc | Key::Ctrl('[' | 'c') => Outcome::Leave,
        _ => return None,
    })
}

/// The character a key is after Ctrl-V.
fn literal(key: Key) -> Option<char> {
    match key {
        Key::Char(c) => Some(c),
        Key::Enter => Some('\r'),
        Key::Tab => Some('\t'),
        Key::Esc => Some('\u{1b}'),
        Key::Ctrl(c) => char::from_u32(u32::from(c) & 31),
        _ => None,
    }
}

/// What Ctrl-V types of a key that is no character, as nvim does.
const fn spelled(key: Key) -> &'static str {
    match key {
        Key::Backspace => "<BS>",
        Key::Delete => "<Del>",
        Key::Left => "<Left>",
        Key::Right => "<Right>",
        Key::Up => "<Up>",
        Key::Down => "<Down>",
        Key::Home => "<Home>",
        Key::End => "<End>",
        _ => "",
    }
}

const fn blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// Where the last word of `before` starts.
fn word_start(before: &str) -> usize {
    let word = before.trim_end_matches(blank);
    let last = word.chars().next_back();
    let same = |c: char| crate::word::same_class(false, Some(c), last);
    word.trim_end_matches(same).len()
}

impl Typing {
    /// What was typed since the insert began or was moved in is for
    /// Ctrl-A, `keys` being its command's.
    fn kept_last(&mut self, keys: &[Key]) {
        if self.stage == Stage::Moved {
            return;
        }
        let typed =
            keys.get(self.from..).filter(|_| self.stage == Stage::Typed);
        // A move among them had nowhere to go.
        let typing = |key: &&Key| {
            plain(**key).is_none_or(|is| !moves(&is) && is != Outcome::Leave)
        };
        let typed = typed.unwrap_or_default().iter().filter(typing);
        self.last = typed.copied().collect();
    }

    /// A move ended what was typed so far.
    fn went(&mut self) {
        self.stage = Stage::Moved;
        self.indent = None;
    }

    /// The pointer did.
    pub(crate) const fn pointed(&mut self) {
        self.pointed = true;
    }

    pub(crate) fn forget(&mut self) {
        let last = core::mem::take(&mut self.last);
        *self = Self { last, ..Self::default() };
    }
}

impl Vim {
    /// Whether Ctrl-R or Ctrl-V waits for a key, which is then no other
    /// command's.
    pub(crate) const fn typing_waits(&self) -> bool {
        matches!(self.pending.key, Some(REGISTER | LITERAL))
    }

    /// One key of these modes, last in the record of its command.
    pub(crate) fn typed_key(
        &mut self,
        key: Key,
        decision: Option<Outcome>,
    ) -> Effect {
        if decision == Some(Outcome::Nothing) {
            return Effect::Nothing;
        }
        let first = self.pending.key.take();
        // As nvim, any key between a `0` and Ctrl-D parts them.
        let letter = self.typing.letter.take();
        let waits = matches!(first, Some(REGISTER | LITERAL));
        let known = decision.or_else(|| plain(key)).filter(|_| !waits);
        match known {
            Some(outcome) if moves(&outcome) => {
                return self.tried(outcome);
            }
            Some(Outcome::Leave) => return self.inserted(Outcome::Leave),
            _ => self.typing_begun(key),
        }
        if let Key::Paste(number) = key {
            return self.put_pasted(number);
        }
        match (first, known) {
            (Some(REGISTER), _) => self.typed_register(key),
            (Some(LITERAL), _) => self.typed_literal(key),
            (_, Some(outcome)) => {
                self.typing.letter = literal(key);
                self.tried(outcome)
            }
            (_, None) if key == Key::Delete => self.delete_ahead(),
            (_, None) => self.control(key, letter),
        }
    }

    /// The first key typed since the insert began or was moved in.
    fn typing_begun(&mut self, key: Key) {
        let here = self.pos_at(self.window.cursor);
        let back = matches!(key, Key::Ctrl('w' | 'u'));
        let typing = &mut self.typing;
        typing.fixed |= back && typing.start.is_some();
        if core::mem::replace(&mut typing.stage, Stage::Typed) == Stage::Typed {
            return;
        }
        // As nvim, further right it still began where it did.
        typing.fixed |= typing.start.is_some_and(|at| at.column < here.column);
        if !typing.fixed {
            typing.start = Some(here);
        }
        typing.fixed |= back;
        let pointed = core::mem::take(&mut self.typing.pointed);
        if self.repeat.replaying {
            return;
        }
        let keys = self.repeat.record.len().saturating_sub(1);
        if pointed {
            self.repeat.record.splice(..keys, [Key::Char('i')]);
        }
        self.typing.from = if pointed { 1 } else { keys };
    }

    pub(crate) fn typing_ended(&mut self) {
        let here = self.pos_at(self.window.cursor);
        self.buffer_state.marks.local.insert('^', here);
        self.typing_kept();
        self.typing.forget();
    }

    fn typing_kept(&mut self) {
        if !self.repeat.replaying {
            self.typing.kept_last(&self.repeat.record);
        }
    }

    pub(crate) fn typing_went(&mut self) {
        self.typing_kept();
        self.typing.went();
    }

    fn delete_ahead(&mut self) -> Effect {
        let effect = self.take_ahead();
        if effect == Effect::Nothing {
            return self.nothing_typed();
        }
        self.keep(Typed::Delete);
        effect
    }

    /// `u` takes back what is typed from here on first.
    fn undo_parts(&mut self) {
        if self.joining && !self.repeat.replaying {
            self.undo_to_here();
            self.joining = false;
        }
    }

    fn control(&mut self, key: Key, letter: Option<char>) -> Effect {
        let Key::Ctrl(c) = key else { return Effect::Nothing };
        let indent = self.indent_of(self.window.cursor);
        match c {
            'd' if matches!(letter, Some('0' | '^')) => {
                let effect = self.kept('0');
                self.typing.indent = (letter == Some('^')).then_some(indent);
                effect
            }
            'w' | 'u' => {
                // As nvim's own mapping of them, `u` brings back what
                // they take before the rest of the insert.
                self.undo_parts();
                self.kept(c)
            }
            't' | 'd' => self.kept(c),
            'y' | 'e' => {
                self.typing.prefix = self.repeat.record.len().saturating_sub(1);
                self.unprefixed();
                match self.beside(c == 'e') {
                    Some(c) => self.literally(c),
                    None => self.nothing_typed(),
                }
            }
            'r' => {
                self.typing.prefix = self.repeat.record.len().saturating_sub(1);
                self.typing.put = None;
                self.pending.key = Some(REGISTER);
                Effect::Nothing
            }
            'v' | 'q' => {
                self.typing.prefix = self.repeat.record.len().saturating_sub(1);
                self.typing.number = Number::default();
                self.pending.key = Some(LITERAL);
                Effect::Nothing
            }
            'a' => self.type_last(),
            '@' => {
                let mut edits = Vec::new();
                let effect = self.type_last();
                collect(&mut edits, effect);
                let effect = self.leave_typing();
                collect(&mut edits, effect);
                Effect::Edits(edits)
            }
            _ => Effect::Nothing,
        }
    }

    fn kept(&mut self, c: char) -> Effect {
        let effect = self.controlled(c);
        if effect == Effect::Nothing {
            self.went_nowhere();
        } else {
            self.keep(Typed::Control(c));
        }
        effect
    }

    /// A key that may have nowhere to go or nothing to take.
    fn tried(&mut self, outcome: Outcome) -> Effect {
        let effect = self.inserted(outcome);
        if effect == Effect::Nothing {
            self.went_nowhere();
        }
        effect
    }

    /// As nvim, `.` does not type a key again that had nowhere to go or
    /// nothing to take: where it is then it may have.
    fn went_nowhere(&mut self) {
        if !self.repeat.replaying {
            self.repeat.record.pop();
        }
    }

    /// Ctrl-W, Ctrl-U, Ctrl-T and Ctrl-D; `0` is Ctrl-D right after a `0`
    /// or `^`, which it takes back with all of the indent.
    pub(crate) fn controlled(&mut self, c: char) -> Effect {
        match c {
            'w' => self.take_back(Back::Word),
            'u' => self.take_back(Back::Line),
            '0' => {
                let mut edits = Vec::new();
                let taken = self.take_back(Back::Char);
                collect(&mut edits, taken);
                let cleared = self.reindent(|_, _| 0);
                collect(&mut edits, cleared);
                Effect::Edits(edits)
            }
            't' => self.reindent(|cells, step| (cells / step + 1) * step),
            _ => self
                .reindent(|cells, step| cells.saturating_sub(1) / step * step),
        }
    }

    pub(crate) fn backspace(&mut self) -> Effect {
        self.take_back(Back::Char)
    }

    fn take_back(&mut self, back: Back) -> Effect {
        let at = self.window.cursor;
        let Some((from, spaces)) = self.taken_from(back) else {
            return Effect::Nothing;
        };
        let effect = if self.mode == Mode::Replace {
            let before = self.position();
            let effect = self.restore_back(from, spaces);
            self.typed_nothing(before, &effect);
            effect
        } else {
            self.window.cursor = from + spaces;
            self.edit(from, at - from, " ".repeat(spaces))
        };
        let here = self.pos_at(self.window.cursor);
        self.typing.start = self.typing.start.map(|start| start.min(here));
        let kept = |indent: &usize| *indent > 0 && here.column > 1;
        self.indent = self.indent.filter(kept).map(|_| here.column);
        effect
    }

    /// As nvim, Ctrl-D that leaves the indent and `<BS>` in Replace mode
    /// that restores nothing are a step for `u` all the same, which goes
    /// back to `before`.
    fn typed_nothing(&mut self, before: (usize, usize), effect: &Effect) {
        if self.joining || *effect != Effect::Moved {
            return;
        }
        self.buffer_state.undone.saved.get_or_insert(before);
        let _: Effect = self.nothing_changed();
    }

    /// `<Del>`: the character under the cursor, or the end of its line.
    pub(crate) fn take_ahead(&mut self) -> Effect {
        let at = self.window.cursor;
        let len = self.forward_char(at) - at;
        if at + len >= self.buffer_state.text.len() && self.line_end(at) == at {
            return Effect::Nothing;
        }
        self.indent = None;
        self.edit(at, len, String::new())
    }

    /// Where `back` takes the text before the cursor from, and how many
    /// spaces it leaves there.
    fn taken_from(&self, back: Back) -> Option<(usize, usize)> {
        let at = self.window.cursor;
        let line = self.line_start(at);
        if at == line {
            return (at > 0).then(|| (at - 1, 0));
        }
        let before = &self.buffer_state.text[line..at];
        let from = match back {
            Back::Char if before.chars().all(blank) => {
                return Some(self.stop_before(line, before));
            }
            Back::Char => return Some((self.prev_char(at), 0)),
            Back::Word => line + word_start(before),
            Back::Line => Some(self.first_non_blank(at))
                .filter(|to| *to < at)
                .unwrap_or(line),
        };
        let start = self
            .typing
            .start
            .filter(|start| start.line == self.pos_at(at).line)
            // Another line may have come in its place.
            .map(|start| {
                let text = &self.buffer_state.text;
                text.floor_char_boundary(line + start.column)
            })
            .filter(|start| *start < at);
        Some((start.map_or(from, |start| from.max(start)), 0))
    }

    /// In an indent, the last multiple of 'shiftwidth' before the cursor.
    fn stop_before(&self, line: usize, indent: &str) -> (usize, usize) {
        let step = self.shiftwidth();
        let cells = self.block_cells(indent);
        let to = cells.saturating_sub(1) / step * step;
        let ends = indent.chars().scan(0, |cell, c| {
            *cell = next_cell(*cell, c, self.tabstop());
            Some(*cell)
        });
        // Blanks are one byte each.
        let (from, cell) = ends
            .take_while(|end| *end <= to)
            .fold((line, 0), |(from, _), end| (from + 1, end));
        (from, to - cell)
    }

    /// The indent of the cursor's line made `to` cells wide, from the
    /// cells it has and 'shiftwidth'. The cursor stays on its letter.
    fn reindent(&mut self, to: impl FnOnce(usize, usize) -> usize) -> Effect {
        let at = self.window.cursor;
        let (line, first) = (self.line_start(at), self.first_non_blank(at));
        let text = &self.buffer_state.text;
        let cells = self.block_cells(&text[line..first]);
        let to = to(cells, self.shiftwidth());
        let mut indent = whitespace(0, to, self.tabstop());
        let column = if at >= first {
            at - first + indent.len()
        } else {
            // As far left of the text as it was.
            let left = cells - self.block_cells(&text[line..at]);
            let mut start =
                whitespace(0, to.saturating_sub(left), self.tabstop());
            let column = start.len();
            start.push_str(&whitespace(
                to.saturating_sub(left),
                to,
                self.tabstop(),
            ));
            indent = start;
            column
        };
        if text[line..first] == *indent {
            self.typed_nothing(self.position(), &Effect::Moved);
            return Effect::Moved;
        }
        let (old, new) = (first - line, indent.len());
        let mut replacing = core::mem::take(&mut self.replacing);
        if at > first {
            replacing.shifted(line, old, new);
        } else if self.mode == Mode::Replace {
            replacing.widened(line, at, line + column);
        }
        // As nvim, an indent before text stays.
        let alone = first == self.line_end(at);
        self.window.cursor = line + column;
        self.indent = self.indent.filter(|_| alone).map(|_| column);
        let effect = self.edit(line, old, indent);
        self.replacing = replacing;
        self.start_shifted(at > first, old, new);
        effect
    }

    /// The first `old` bytes of the line the insert began on are `new`
    /// ones. As nvim, it began in the first column where the cursor is
    /// not yet `inside` the text.
    fn start_shifted(&mut self, inside: bool, old: usize, new: usize) {
        let line = self.pos_at(self.window.cursor).line;
        let start = self.typing.start.as_mut();
        let start = start.filter(|at| at.line == line && at.column > 0);
        let Some(Pos { column, .. }) = start else { return };
        let to = (*column + new).saturating_sub(old);
        *column = if inside { to } else { 0 };
    }

    /// Tab in an indent goes to the next multiple of 'shiftwidth'.
    pub(crate) fn tab(&mut self) -> Option<Effect> {
        let at = self.window.cursor;
        let line = self.line_start(at);
        let before = &self.buffer_state.text[line..at];
        let step = self.shiftwidth();
        if step == self.tabstop()
            || self.mode == Mode::Replace
            || !before.chars().all(blank)
        {
            return None;
        }
        let to = (self.block_cells(before) / step + 1) * step;
        let indent = whitespace(0, to, self.tabstop());
        self.indent = None;
        self.window.cursor = line + indent.len();
        let effect = self.edit(line, at - line, indent);
        let here = self.pos_at(self.window.cursor);
        self.typing.start = self.typing.start.map(|start| start.min(here));
        Some(effect)
    }

    /// The character above the cursor, or below it.
    fn beside(&self, below: bool) -> Option<char> {
        let at = self.window.cursor;
        let line = self.line_start(at);
        let cell = self.block_cells(&self.buffer_state.text[line..at]);
        let other = if below {
            self.line_end(at) + 1
        } else {
            self.line_start(line.checked_sub(1)?)
        };
        if other > self.bound() {
            return None;
        }
        let to = self.at_screen_column(other, cell);
        self.char_at(to).filter(|c| *c != '\n')
    }

    fn record_key(&mut self, key: Key) {
        if !self.repeat.replaying {
            self.repeat.record.push(key);
        }
    }

    fn literally(&mut self, c: char) -> Effect {
        let key = match c {
            '\t' => Key::Tab,
            '\r' => Key::Enter,
            '\u{1b}' => Key::Esc,
            c if c < ' ' => {
                Key::Ctrl(char::from((c as u8 | 64).to_ascii_lowercase()))
            }
            c => Key::Char(c),
        };
        if key != Key::Char(c) {
            self.record_key(Key::Ctrl('v'));
        }
        self.record_key(key);
        self.type_text(&String::from(c))
    }

    fn typed_literal(&mut self, key: Key) -> Effect {
        let mut number = self.typing.number;
        let named = match key {
            Key::Char(c) if number.radix == 0 => Number::named(c),
            _ => None,
        };
        if let Some(number) = named {
            return self.literal_goes_on(number);
        }
        if number.radix == 0 {
            (number.radix, number.left) = (10, 3);
        }
        let digit = match key {
            Key::Char(c) => c.to_digit(number.radix),
            _ => None,
        };
        if let Some(digit) = digit {
            number.value = number.value * number.radix + digit;
            (number.left, number.typed) = (number.left - 1, true);
            return self.literal_goes_on(number);
        }
        if !number.typed {
            self.unprefixed();
            return match literal(key) {
                Some(c) => self.literally(c),
                None => self.typed_text(spelled(key)),
            };
        }
        // It ends the number, and is typed after it.
        let mut edits = Vec::new();
        let effect = self.by_number(number);
        collect(&mut edits, effect);
        self.record_key(key);
        let effect = self.typed_key(key, None);
        collect(&mut edits, effect);
        Effect::Edits(edits)
    }

    fn literal_goes_on(&mut self, number: Number) -> Effect {
        if number.left == 0 {
            return self.by_number(number);
        }
        self.typing.number = number;
        self.pending.key = Some(LITERAL);
        Effect::Nothing
    }

    fn by_number(&mut self, number: Number) -> Effect {
        self.unprefixed();
        // As nvim, a NUL is kept as the end of a line.
        let most = if number.wide { u32::MAX } else { 255 };
        let value = if number.value == 0 { 10 } else { number.value.min(most) };
        char::from_u32(value).map_or(Effect::Nothing, |c| self.literally(c))
    }

    /// The keys that said what to put make way for what they put.
    fn unprefixed(&mut self) {
        if !self.repeat.replaying {
            self.repeat.record.truncate(self.typing.prefix);
        }
    }

    fn typed_register(&mut self, key: Key) -> Effect {
        let name = match key {
            Key::Ctrl(c @ ('r' | 'o' | 'p')) => {
                self.typing.put = Some(c);
                self.pending.key = Some(REGISTER);
                return Effect::Nothing;
            }
            Key::Char(name) => name,
            _ => {
                self.unprefixed();
                return self.nothing_typed();
            }
        };
        self.pending.register = Some(name);
        let Some(Register { mut text, kind }) = self.fetch() else {
            let continuation = self.continuing();
            self.put = Some(Put {
                lowercase: false,
                count: 1,
                past: false,
                over: None,
                typed: true,
                continuation,
            });
            return Effect::Clipboard(continuation);
        };
        let whole = kind == Kind::Line;
        let put = self.typing.put.filter(|c| *c != 'r');
        // As nvim, `"` alone types whole lines where the cursor is.
        let above = whole && name != '"' && text.contains('\n');
        if whole {
            text.push('\n');
        }
        if text.is_empty() || put.is_none() && !above {
            return self.typed_text(&text);
        }
        if whole && put == Some('p') {
            text = self.indented_here(&text);
        }
        let effect = self.put_whole(whole, &text);
        self.keep(Typed::Put { whole, text });
        effect
    }

    /// `text` as it is, before the cursor or its line.
    pub(crate) fn put_whole(&mut self, whole: bool, text: &str) -> Effect {
        let cursor = self.window.cursor;
        let at = if whole { self.line_start(cursor) } else { cursor };
        self.window.cursor = at + text.len();
        // As nvim, an indent still pending is after the cursor then.
        self.indent = self.indent.filter(|_| whole).map(|_| 0);
        let effect = self.edit(at, 0, text.into());
        if !whole && self.mode == Mode::Replace {
            let before = &self.buffer_state.text[..self.window.cursor];
            self.replacing.carried(before);
        }
        effect
    }

    /// Lines with the first one's indent made that of the cursor's.
    fn indented_here(&self, text: &str) -> String {
        let cells = |line: &str| {
            let rest = line.trim_start_matches(blank);
            self.block_cells(&line[..line.len() - rest.len()])
        };
        let here = cells(&self.indent_of(self.window.cursor));
        let first = cells(text);
        text.split_inclusive('\n')
            .flat_map(|line| {
                let to = (cells(line) + here).saturating_sub(first);
                let indent = whitespace(0, to, self.tabstop());
                [indent, line.trim_start_matches(blank).into()]
            })
            .collect()
    }

    /// A register's text, typed. `.` and a count type it, whatever the
    /// register then has.
    pub(crate) fn typed_text(&mut self, text: &str) -> Effect {
        self.unprefixed();
        if !self.repeat.replaying {
            let keys = text.chars().map(|c| match c {
                '\n' => Key::Enter,
                '\t' => Key::Tab,
                c => Key::Char(c),
            });
            self.repeat.record.extend(keys);
        }
        self.type_text(text)
    }

    fn type_text(&mut self, text: &str) -> Effect {
        let effect = self.put_text_in(text);
        if effect != Effect::Moved {
            self.keep(Typed::Text(text.into()));
        }
        effect
    }

    pub(crate) fn put_text_in(&mut self, text: &str) -> Effect {
        let mut edits = Vec::new();
        for part in text.split_inclusive('\n') {
            let line = part.strip_suffix('\n');
            let effect = self.put_line(line.unwrap_or(part));
            collect(&mut edits, effect);
            let effect = line.map_or(Effect::Nothing, |_| self.newline());
            collect(&mut edits, effect);
        }
        let edits = self.as_one(&edits);
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    /// Text of one line, typed.
    fn put_line(&mut self, line: &str) -> Effect {
        if self.mode != Mode::Replace && !line.is_empty() {
            self.indent = None;
            return self.put_str(line);
        }
        let mut edits = Vec::new();
        for c in line.chars() {
            let effect = self.overtyped(c);
            collect(&mut edits, effect);
        }
        Effect::Edits(edits)
    }

    fn type_last(&mut self) -> Effect {
        if !self.repeat.replaying {
            self.repeat.record.pop();
        }
        let keys = self.typing.last.clone();
        if keys.is_empty() {
            return self.nothing_typed();
        }
        // What the pair provider answered is among them.
        let pairing = core::mem::take(&mut self.pairing);
        let mut edits = Vec::new();
        for key in keys {
            self.record_key(key);
            let effect = self.typed_key(key, None);
            collect(&mut edits, effect);
        }
        self.pairing = pairing;
        let edits = self.as_one(&edits);
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    pub(crate) fn newline(&mut self) -> Effect {
        let at = self.window.cursor;
        let end = self.first_non_blank(at).min(at);
        let indent = self.typing.indent.take().unwrap_or_else(|| {
            self.buffer_state.text[self.line_start(at)..end].into()
        });
        self.open_line(&indent)
    }

    /// Rings, but `.` goes on to its end.
    const fn nothing_typed(&mut self) -> Effect {
        if self.repeat.replaying { Effect::Nothing } else { self.declined() }
    }

    /// `gi` where the last insert ended, `gI` in the first column.
    pub(crate) fn insert_again(&mut self, last: bool, count: usize) -> Effect {
        self.undo_to_here();
        let to = if last {
            let mark = self.buffer_state.marks.local.get(&'^').copied();
            mark.map_or(self.window.cursor, |pos| self.byte_at(pos))
        } else {
            self.line_start(self.window.cursor)
        };
        self.window.cursor = to;
        let effect = self.enter_insert();
        self.count_insert(Key::Char('i'), count);
        if last && !self.repeat.replaying {
            // As nvim, `.` inserts where the cursor is.
            let gi = self.repeat.record.len().saturating_sub(2);
            self.repeat.record.splice(gi.., [Key::Char('i')]);
        }
        effect
    }
}
