//! The command line: `:` and what a person types after it, and the
//! `/` and `?` prompts that share it.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_pattern::{Pattern, Spent};

use crate::edits::{Break, Lines as Moved, minimal_edit, spliced};
use crate::slices::{Crossing, Substitution};
use crate::{Command, Edit, Effect, Key, Mode, Motion, Vim, edited};

/// Lines from 0, both ends included.
type Lines = (usize, usize);

/// As nvim, no offset goes so far.
const FAR: isize = 0x7fff_ffff;
const E16: &str = "E16: Invalid range";
const E35: &str = "E35: No previous regular expression";

impl Vim {
    /// `:`, `/` or `?`: the prompt opens over an empty line of the
    /// two, the mode to return to kept, and the want with it: nvim's
    /// `nv_colon` and `nv_search` leave `curswant` alone.
    ///
    /// A `/` or `?` line opens a preview with it, which holds the
    /// cursor and the first line shown as they stand now: every way
    /// out of the line puts them back, and the match the line finds
    /// as it is typed moves them meanwhile. A `:` line has none.
    pub(crate) fn prompt(&mut self, prompt: char, count: usize) -> Effect {
        self.keep_want = true;
        self.prompt.at = prompt;
        self.prompt.text.clear();
        // `:` from a selection is nvim's OP_COLON operator, not a
        // prompt over it: `do_pending_operator` puts the cursor at
        // the selection's start and sets the want there, and only
        // then does `op_colon` put `'<,'>` on the line. The marks
        // `<` and `>` are still the selection's, so it is left first.
        if prompt == ':'
            && let Mode::Visual(kind) = self.mode
        {
            let start = self.selection_start(kind);
            self.take_visual();
            self.window.cursor = start;
            self.clamp();
            self.keep_want = false;
            self.prompt.selected = true;
            self.prompt.text = String::from("'<,'>");
        }
        let shows = prompt != ':' && !self.is_paged();
        self.preview = shows.then_some(crate::search::Preview {
            cursor: self.window.cursor,
            top: self.window.top,
            at: None,
        });
        self.prompt.before = self.mode;
        self.mode = Mode::Command;
        self.pending.count = count;
        Effect::Moved
    }

    /// Open the ordinary command prompt with an owner's initial text.
    pub fn command_prompt(&mut self, text: String) -> Effect {
        let effect = self.prompt(':', 1);
        self.prompt.text = text;
        effect
    }

    /// The open prompt's label and current preview text. The line editor
    /// belongs to the minibuffer; Vim retains only the operation state.
    #[must_use]
    pub fn prompt_session(&self) -> Option<(char, &str)> {
        (self.mode == Mode::Command)
            .then_some((self.prompt.at, self.prompt.text.as_str()))
    }

    /// Update the owner's preview from a complete minibuffer line.
    pub fn prompt_changed(&mut self, text: String) -> Effect {
        self.keep_want = true;
        self.found.shown = None;
        self.prompt.text = text;
        if self.prompt.at == ':' { Effect::Moved } else { self.previewed() }
    }

    /// Submit the external line while retaining the pending Vim motion.
    pub fn prompt_submitted(&mut self, text: String) -> Effect {
        self.keep_want = true;
        let origin =
            self.preview.map_or(self.window.cursor, |preview| preview.cursor);
        let before = self.position_of(self.inside(origin));
        self.buffer_state.undone.want = self.window.want;
        let mut effect = self.run(text);
        if effect == Effect::Nothing && !self.message.is_empty() {
            effect = Effect::Moved;
        }
        self.around(before, false, effect)
    }

    /// Cancel the external line and restore its saved origin and mode.
    pub fn prompt_cancelled(&mut self) -> Effect {
        let effect = self.leave_prompt();
        if let Some(input) = self.taken.as_ref()
            && let Some(crate::Key::Alt(c)) = crate::key_of(&input.press)
        {
            self.let_alt_go(c);
        }
        effect
    }

    /// Retain input provenance; `.` types the line as it was entered.
    /// Editing the line and macro recording both belong to the host.
    pub fn prompt_input(&mut self, input: crate::Input) {
        self.message.clear();
        self.found.shown = None;
        self.took(input);
    }

    pub(crate) fn prompt_status(&self) -> String {
        alloc::format!("{}{}", self.prompt.at, self.prompt.text)
    }

    /// Esc, Ctrl-C, or Backspace on an empty line: the prompt goes,
    /// the mode it was opened from comes back, and a `/` or `?`
    /// line's cursor and window go back where it was opened.
    fn leave_prompt(&mut self) -> Effect {
        self.leave_command();
        self.unpreviewed();
        Effect::Moved
    }

    fn leave_command(&mut self) {
        self.mode = self.prompt.before;
        self.prompt.text.clear();
        self.pending.count = 0;
        self.pending.operator = None;
        // As nvim, only `:` keeps the wanted column for the next key.
        self.keep_want &= self.prompt.at == ':';
        self.unrecorded();
    }

    /// The line run: a search for `/` and `?`, else a command.
    ///
    /// A `/` or `?` line's preview goes first, cursor and window with
    /// it, so the motion below starts where the line was opened. The
    /// list the preview began stands, so the motion asks for no other.
    fn run(&mut self, line: String) -> Effect {
        self.mode = self.prompt.before;
        self.unpreviewed();
        let count = core::mem::take(&mut self.pending.count);
        if self.prompt.at != ':' {
            return self.run_search(line, count.max(1));
        }
        self.repeat.record.clear();
        if !self.macros.fed {
            self.macros.last_ex.clone_from(&line);
        }
        let effect = self.ex(&line);
        self.settle(&effect);
        effect
    }

    /// A line a person typed, kept for `.` as it was entered.
    fn run_search(&mut self, line: String, n: usize) -> Effect {
        // A search is a motion: the want is set where it lands.
        self.keep_want = false;
        if !self.repeat.replaying {
            let keys = line.chars().map(Key::Char).chain([Key::Enter]);
            self.repeat.record.extend(keys);
        }
        self.searched(line, self.prompt.at == '/', n)
    }

    /// `/pat` or `?pat` entered: the last pattern unless empty, then
    /// the motion, for the cursor or the operator waiting.
    fn searched(&mut self, line: String, forward: bool, n: usize) -> Effect {
        if let Some(refused) = self.paged_search() {
            return refused;
        }
        if !line.is_empty() {
            self.search.look_for(line);
        }
        self.search.forward = forward;
        self.refusable(|vim| vim.motion(Motion::Search { forward }, n))
    }

    /// `search [--backward] [PATTERN]`, the name on PATH whose line
    /// the `/` and `?` keys are one door of: a pattern is searched
    /// for from the cursor exactly as a typed line's is — the same
    /// motion, the same view, and the pattern the last one after it,
    /// so `n` and `N` and `hlsearch` follow it. No pattern opens the
    /// prompt those keys open, which is what makes a key bound to
    /// this name the `/` key.
    pub fn searching(&mut self, pattern: &str, backward: bool) -> Effect {
        let forward = !backward;
        let at = if forward { '/' } else { '?' };
        if pattern.is_empty() {
            return self.prompt(at, 0);
        }
        // A search is a motion: the want is set where it lands, as
        // `run` sets it for the line a person typed.
        self.keep_want = false;
        self.searched(String::from(pattern), forward, 1)
    }

    /// A bare address moves here; a command keeps its original Ex text.
    /// The host chooses the command service and owns its word cut. Address
    /// resolution still belongs to the one resolver, [`Vim::lines_of`].
    pub(crate) fn ex(&mut self, line: &str) -> Effect {
        if let Some(effect) = self.paged_ex(line) {
            return effect;
        }
        let line = line.trim();
        let (address, rest) = address_span(line);
        let rest = rest.trim();
        if rest.is_empty() {
            return self.addressed(address);
        }
        Effect::Command(Command { line: String::from(line) })
    }

    /// A `:` line with no word on it: the cursor to the last line the
    /// address names, at the wanted column, where `:12` and `:$` leave
    /// it; nothing at all for a line that named no address either.
    /// nvim's `do_one_cmd` ends a bare address with `beginline(BL_SOL
    /// | BL_FIX)`, which under `nostartofline` (its default) is
    /// `coladvance(curswant)` and leaves `curswant` alone. A bare
    /// address is not a jump: it pushes nothing of its own, so `'` is
    /// not this door's to set.
    fn addressed(&mut self, address: &str) -> Effect {
        if address.is_empty() {
            return Effect::Moved;
        }
        let (_, line) = match self.resolved_lines(address) {
            Ok(lines) => lines,
            Err(effect) => return effect,
        };
        if line < 0 {
            return self.word(E16);
        }
        // nvim's `do_one_cmd` clamps a bare address to the last line
        // where a name past the same address is `E16` instead.
        let line = index(line).min(self.line_count() - 1);
        if let Some(effect) = self.paged_target(line) {
            return effect;
        }
        let at = self.line_at(line).unwrap_or(self.window.cursor);
        self.go_clamped(self.at_screen_column(at, self.window.want))
    }

    /// The one resolver a bin's own `address: utf8` text and the
    /// engine's own bare address both read through. As nvim, it reads any
    /// number of items joined by `,` or `;`, of which the last two count:
    /// `%`, `N`, `.`, `$`, `'x` (`<` and `>` among them), `/pat/`,
    /// `?pat?`, `\/`, `\?` and `\&`, each with its own offsets. A `;`
    /// puts the cursor on the line before it, where it stays though the
    /// rest is refused.
    ///
    /// A mark not set and a pattern not found are said here, since a
    /// bin's own call has nowhere else to say it. So is a range that
    /// ends above its start (`E493`; nvim asks whether to swap it, a
    /// question this resolver has no door for), or that leaves the text
    /// (`E16`). A bare address past the text clamps instead.
    ///
    /// # Errors
    /// The `Effect` the failure already said, `Nothing` in every case
    /// today.
    pub fn lines_of(&mut self, address: &str) -> Result<Lines, Effect> {
        let (from, to) = self.resolved_lines(address)?;
        if to < from {
            return Err(self.word("E493: Backwards range given"));
        }
        if from < 0 || to > self.last_line() {
            return Err(self.word(E16));
        }
        Ok((index(from), index(to)))
    }

    /// The number of the last line, which counts from 1.
    fn last_line(&self) -> isize {
        self.line_count().cast_signed()
    }

    /// The address resolved, its lines numbered from 1 and not yet
    /// judged against the text: 0 and less stand before it. A part that
    /// is no address is an error: nvim goes on with what it did read, so
    /// `:%5d` empties a file there.
    fn resolved_lines(
        &mut self,
        address: &str,
    ) -> Result<(isize, isize), Effect> {
        let mut rest = address.trim_start();
        let mut here = self.position().0.cast_signed() + 1;
        let mut from = None;
        loop {
            let first = rest.starts_with('%').then_some(1).or(from);
            let (to, past) = self.resolved_item(rest, here)?;
            match past.chars().next() {
                Some(';') => here = self.based(to),
                Some(',') => (),
                Some(_) => return Err(self.unread(past)),
                None => return Ok((first.unwrap_or(to), to)),
            }
            from = Some(to);
            rest = past[1..].trim_start();
        }
    }

    fn unread(&mut self, part: &str) -> Effect {
        self.word(&alloc::format!("E488: Trailing characters: {part}"))
    }

    /// The cursor on `line`, or the nearest one there is, and the line
    /// that what follows a `;` counts from: also one before the text.
    fn based(&mut self, line: isize) -> isize {
        let (_, column) = self.position();
        self.window.cursor = self.at_position((index(line), column));
        self.clamp();
        line.min(self.last_line())
    }

    /// One address item and what follows it: a base, or the cursor's line
    /// for none, its offsets, and any patterns searched for from there.
    fn resolved_item<'a>(
        &mut self,
        text: &'a str,
        here: isize,
    ) -> Result<(isize, &'a str), Effect> {
        if let Some(rest) = text.strip_prefix('%') {
            return Ok((self.last_line(), rest.trim_start()));
        }
        let base = self.resolved_base(text, here)?;
        let (mut line, mut rest) = self.offsets(base)?;
        while rest.starts_with(['/', '?']) {
            // As nvim, from the cursor where the line is before the first.
            let from = Some(line).filter(|&line| line > 0).unwrap_or(here);
            let found = self.resolved_pattern(rest, from)?;
            (line, rest) = self.offsets(found)?;
        }
        Ok((line, rest))
    }

    /// `line` moved by every offset that `text` begins with.
    fn offsets<'a>(
        &mut self,
        (mut line, text): (isize, &'a str),
    ) -> Result<(isize, &'a str), Effect> {
        let mut rest = text.trim_start();
        while rest.starts_with(['+', '-']) || digits(rest) > 0 {
            let (by, past) = offset(rest);
            let moved = line.checked_add(by).filter(|_| by.abs() < FAR);
            let far = "E1247: Line number out of range";
            line = moved.ok_or_else(|| self.word(far))?;
            rest = past.trim_start();
        }
        Ok((line, rest))
    }

    fn resolved_base<'a>(
        &mut self,
        text: &'a str,
        here: isize,
    ) -> Result<(isize, &'a str), Effect> {
        // As nvim: a quote with no name is no address.
        if text == "'" {
            return Ok((here, ""));
        }
        if let Some(rest) = text.strip_prefix('.') {
            return Ok((here, rest));
        }
        if let Some(rest) = text.strip_prefix('$') {
            return Ok((self.last_line(), rest));
        }
        if let Some(rest) = text.strip_prefix('\'') {
            return self.resolved_mark(rest);
        }
        if let Some(rest) = text.strip_prefix('\\') {
            return self.resolved_last(rest, here);
        }
        if text.starts_with(['/', '?']) {
            return self.resolved_pattern(text, here);
        }
        let (number, rest) = text.split_at(digits(text));
        if number.is_empty() {
            return Ok((here, rest));
        }
        Ok((number.parse().unwrap_or(isize::MAX), rest))
    }

    /// `'x`: the mark's own line, `E20` for one not set or one in
    /// another buffer, which a range cannot cross.
    fn resolved_mark<'a>(
        &mut self,
        rest: &'a str,
    ) -> Result<(isize, &'a str), Effect> {
        let name = rest.chars().next().unwrap_or('\'');
        let found = self
            .found_mark(name)
            .filter(|(elsewhere, _)| elsewhere.is_none())
            .map(|(_, p)| p.line);
        let Some(line) = found else {
            return Err(self.word("E20: Mark not set"));
        };
        let line = (line.cast_signed() + 1).min(self.last_line());
        Ok((line, &rest[name.len_utf8()..]))
    }

    /// `\/` and `\?`, the last pattern searched for, and `\&`, that of
    /// the last `:s`.
    fn resolved_last<'a>(
        &mut self,
        rest: &'a str,
        here: isize,
    ) -> Result<(isize, &'a str), Effect> {
        let (source, none) = if rest.starts_with('&') {
            let source = self.search.substitution.0.clone();
            (source, "E33: No previous substitute regular expression")
        } else {
            (self.search.searched.clone(), E35)
        };
        if source.is_empty() {
            return Err(self.word(none));
        }
        // As nvim, a `\&` makes it the last pattern searched for too.
        self.search.look_for(source.clone());
        let line = self.scanned(&source, here, !rest.starts_with('?'))?;
        Ok((line, &rest[1..]))
    }

    /// `/pat/` or `?pat?`: the next (`/`) or previous (`?`) line the
    /// pattern matches, wrapping all the way round to `here` itself.
    /// An empty pattern is the last one searched, which this also
    /// becomes for the next empty one — and the delimiter is the last
    /// search's direction, as nvim's `v:searchforward` records it, so
    /// `n` after `:/x/d` goes forward and after `:?x?d` back. One offset
    /// right behind it is the search's own, which nvim's `do_search`
    /// clamps to the text.
    fn resolved_pattern<'a>(
        &mut self,
        text: &'a str,
        here: isize,
    ) -> Result<(isize, &'a str), Effect> {
        let forward = text.starts_with('/');
        let delimiter = if forward { '/' } else { '?' };
        let (body, rest) = text.split_at(pattern_span(text));
        let body = &body[1..];
        let pattern = body.strip_suffix(delimiter).unwrap_or(body);
        let source = if pattern.is_empty() {
            self.search.pattern.clone()
        } else {
            String::from(pattern)
        };
        if source.is_empty() {
            return Err(self.word(E35));
        }
        self.search.look_for(source.clone());
        self.search.forward = forward;
        let line = self.scanned(&source, here, forward)?;
        if !rest.starts_with(['+', '-']) && digits(rest) == 0 {
            return Ok((line, rest));
        }
        let (by, rest) = offset(rest);
        Ok((line.saturating_add(by).clamp(1, self.last_line()), rest))
    }

    /// One line the pattern matches, walking from `here` forward or
    /// back and wrapping at either end; `E486` where none does.
    fn scanned(
        &mut self,
        source: &str,
        here: isize,
        forward: bool,
    ) -> Result<isize, Effect> {
        let options = self.search.options;
        let Some(pattern) =
            Pattern::parse(source, options.ignorecase, options.smartcase)
        else {
            return Err(self.missing(source));
        };
        // Under `wrapscan` nvim's address search runs from the
        // cursor's own position all the way round, so `here` is the
        // last line tried and not one skipped: `:/alpha/d` at line 1
        // of `alpha` takes line 1 itself. From line 0 it is the first.
        let count = self.line_count();
        let here = usize::try_from(here).unwrap_or(0).min(count);
        let order: Vec<usize> = if forward {
            (here..count).chain(0..here).collect()
        } else {
            let here = here.max(1) - 1;
            (0..here).rev().chain((here..count).rev()).collect()
        };
        let ended = self.ended_text(&pattern);
        for line in order {
            match self.begins_on(line, &pattern, ended.as_deref()) {
                Ok(true) => return Ok(line.cast_signed() + 1),
                Ok(false) => (),
                Err(Spent) => return Err(self.too_costly()),
            }
        }
        Err(self.missing(source))
    }

    /// The `\n` Vim writes at the end of a last line that has none, as
    /// `fixendofline` does: its own edit, through `marked`, since it
    /// reaches no key's `changing`. Bytes that are not UTF-8 stay as
    /// they are.
    pub fn fixed_eol(&mut self) -> Option<Edit> {
        if self.buffer_state.raw.is_some()
            || self.buffer_state.text.is_empty()
            || self.buffer_state.text.ends_with('\n')
        {
            return None;
        }
        let at = self.buffer_state.text.len();
        self.buffer_state.text.push('\n');
        let edit = edited(at, 0, String::from("\n"), false);
        self.marked(core::slice::from_ref(&edit));
        Some(edit)
    }

    /// The text of the lines `lines` names, each ended by its own
    /// newline as a file's lines are: what `:{range}w FILE` writes.
    /// A last line the text ends without one still gets one here,
    /// which is what nvim writes under `fixeol`. Lines that are not
    /// UTF-8 are the bytes themselves.
    #[must_use]
    pub fn text_of(&self, (first, last): Lines) -> Vec<u8> {
        if let Some(raw) = &self.buffer_state.raw {
            let lines = raw.split_inclusive(|byte| *byte == b'\n');
            return lines
                .take(last + 1)
                .skip(first)
                .flatten()
                .copied()
                .collect();
        }
        let Some(from) = self.line_at(first) else {
            return Vec::new();
        };
        let to = self
            .line_at(last)
            .map_or(self.buffer_state.text.len(), |at| self.line_end(at));
        let mut text = String::from(&self.buffer_state.text[from..to]);
        text.push('\n');
        text.into_bytes()
    }

    /// `:nohlsearch`, which `/self/vim/bin/nohlsearch` runs: the marks
    /// of the last search stop being drawn until the next one.
    pub const fn nohlsearch(&mut self) -> Effect {
        self.search.stale = true;
        Effect::Moved
    }

    /// What a `:s` looks for and what it puts, and the record of it
    /// kept for the next one. `bare` is a `:s` with nothing at all
    /// after the name — nvim's `:&` — which repeats the last
    /// substitute whole, its own pattern and its own replacement, and
    /// searches nothing, so it leaves the last searched pattern where
    /// it stands. Every other form takes the pattern it was given, or
    /// the last searched one for an empty one (`:s//Y/`), and becomes
    /// both the last searched pattern and the last substitute.
    fn repeated(&mut self, parts: &[&str], bare: bool) -> (String, String) {
        if bare {
            return self.search.substitution.clone();
        }
        let given = parts.first().copied().unwrap_or("");
        let source = if given.is_empty() {
            self.search.pattern.clone()
        } else {
            String::from(given)
        };
        let replacement = String::from(parts.get(1).copied().unwrap_or(""));
        self.search.pattern.clone_from(&source);
        self.search.substitution = (source.clone(), replacement.clone());
        (source, replacement)
    }

    /// `:s/pat/rep/[g][i]` over `lines`, which
    /// `/self/vim/bin/substitute` runs: each line's replacements one
    /// edit, bottom-up so no offset moves under another, all one
    /// revision; the cursor on the last line changed. A `:g` with this
    /// and nothing else goes over all its lines at once.
    ///
    /// `lines` are lines from 0, both ends included, and `spec` is the
    /// rest of the line past the name, spaces and all, which is why it
    /// reaches this parser whole and not as tokens.
    pub fn substitute(&mut self, lines: Lines, spec: &str) -> Effect {
        if let Err(effect) = self.substitution(lines, spec) {
            return effect;
        }
        self.work(&mut || true);
        self.substituted()
    }

    /// Begin a [`Self::substitute`] that [`Self::work`] goes on with and
    /// [`Self::substituted`] ends. The text stays as it is meanwhile, so
    /// what the lines so far changed is whole after any of them.
    ///
    /// # Errors
    /// The refusal of a pattern that is none, which has its message.
    pub fn substitution(
        &mut self,
        lines: Lines,
        spec: &str,
    ) -> Result<(), Effect> {
        let parts: Vec<&str> = split_unescaped(spec, '/');
        let flags = parts.get(2).copied().unwrap_or("");
        let (all, ignore) = (flags.contains('g'), flags.contains('i'));
        let (source, replacement) = self.repeated(&parts, spec.is_empty());
        let options = self.search.options;
        let ignorecase = ignore || (options.ignorecase && !flags.contains('I'));
        let Some(pattern) =
            Pattern::parse(&source, ignorecase, options.smartcase && !ignore)
        else {
            return Err(self.missing(&source));
        };
        // Nvim runs a `:s/\n//` as it does `gJ`, over each break once.
        let joins = parts.first() == Some(&"\\n")
            && replacement.is_empty()
            && matches!(flags, "" | "g");
        let whole = self.global.whole;
        let crossing = pattern
            .takes_break()
            .then(|| Crossing::new(self, &pattern, whole, joins));
        let over = self.lines_over(lines);
        self.begin_substitution(Substitution {
            pattern,
            source,
            replacement,
            all,
            over,
            done: 0,
            edits: Vec::new(),
            crossing,
        });
        Ok(())
    }

    /// Line `start..end` as `text`: the narrowest edit its rebuild
    /// admits, not the whole line. `[` and `]` must land on what
    /// changed, not on a byte the substitution only carried along.
    pub(crate) fn rebuilt(
        &self,
        start: usize,
        end: usize,
        mut text: String,
    ) -> Edit {
        self.owed_eol(start, end - start, &mut text);
        let old = &self.buffer_state.text[start..end];
        minimal_edit(start, old, &text, true)
    }

    /// The end of a `:s`: `edits`, one a line from top to bottom,
    /// change the text as one. `last` is where the last line of a `:g`
    /// ended, on which nvim leaves the cursor, changed or not. `breaks`
    /// are the lines that went and came, where the pattern took breaks.
    pub(crate) fn replace_lines(
        &mut self,
        mut edits: Vec<Edit>,
        last: Option<usize>,
        breaks: Option<Vec<Break>>,
    ) -> Effect {
        self.undo_to_typed();
        let (from, len, new) = spliced(&self.buffer_state.text, &edits);
        self.swap(from, len, &new);
        self.buffer_state.marks.broken = breaks.map(|breaks| {
            Moved::new(edited(from, len, new.clone(), true), breaks)
        });
        let end = from + new.len();
        let end = last.map_or(end, |last| last - (from + len) + end);
        // Where nvim's `do_sub` ends: `beginline(BL_WHITE | BL_FIX)`,
        // the want set there, on the last line substituted and after
        // any newline a `\r` brought into it.
        self.window.cursor = self.first_non_blank(end);
        self.clamp();
        self.window.want = self.wanted();
        self.joining = false;
        edits.reverse();
        edits[0].join = false;
        Effect::Edits(edits)
    }
}

/// The Ex prefix and remaining argument text, without resolving addresses.
///
/// ```
/// let (range, name, bang, tail) =
///     reovim_plugin_vim::ex_parts("2,3w! my file");
/// assert_eq!((range, name, bang, tail), ("2,3", "w", true, "my file"));
/// ```
#[must_use]
pub fn ex_parts(line: &str) -> (&str, &str, bool, &str) {
    let (range, rest) = address_span(line.trim());
    let Typed { name, bang, arg } = typed(rest.trim());
    (range, name, bang, arg)
}

/// A `:` line past its range, as Vim's own rule reads it: `name[!] arg`,
/// the argument being everything left. [`ex`]'s own reading and
/// nothing the engine hands out: a caller outside reads a line by
/// running it.
struct Typed<'a> {
    /// The run of letters at the front; empty for a line that begins
    /// with none, which no name of Vim's can be.
    pub name: &'a str,
    /// A `!` straight after the name.
    pub bang: bool,
    /// What follows, trimmed, which is one argument and never tokens:
    /// `:%s/^/> /` and `:w my file` both hold a space. `:s` keeps the
    /// `/` its pattern starts with, which is the one name that needs
    /// no space after it.
    pub arg: &'a str,
}

/// `line` read by that rule: the name, the bang on it, the argument.
fn typed(line: &str) -> Typed<'_> {
    let letters = line.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (name, rest) = line.split_at(letters);
    let (bang, rest) =
        rest.strip_prefix('!').map_or((false, rest), |r| (true, r));
    Typed { name, bang, arg: rest.trim() }
}

/// `args` split at `sep`, a backslash escaping one.
fn split_unescaped(args: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (i, c) in args.char_indices() {
        let cut = c == sep && !escaped;
        parts.extend(cut.then(|| &args[start..i]));
        start = if cut { i + 1 } else { start };
        escaped = c == '\\' && !escaped;
    }
    parts.push(&args[start..]);
    parts
}

/// The address text at the front of `line`, and the command after it: all
/// that nvim's `skip_range` passes over, read or not. Nothing is
/// resolved.
fn address_span(line: &str) -> (&str, &str) {
    let blank = [' ', '\t', ':'];
    let line = line.trim_start_matches(blank);
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        let past = &line[at + c.len_utf8()..];
        at += match c {
            ' '
            | '\t'
            | '0'..='9'
            | '.'
            | '$'
            | '%'
            | '+'
            | '-'
            | ','
            | ';' => 1,
            '\'' => 1 + past.chars().next().map_or(0, char::len_utf8),
            '/' | '?' => pattern_span(&line[at..]),
            '\\' if past.starts_with(['/', '?', '&']) => 2,
            _ => break,
        };
    }
    let (address, rest) = line.split_at(at);
    (address.trim_end(), rest.trim_start_matches(blank))
}

/// Whether `line` opens with an address of its own, as [`address_span`]
/// reads it — what a bound line already carrying `'<,'>` or any other
/// address is told from one that does not.
///
/// `mod command` is private, so this reaches no caller outside the
/// crate however it is spelled; `pub(crate)` and `pub(super)` are
/// both `redundant_pub_crate` here, which the workspace denies.
pub fn addressed_by(line: &str) -> bool {
    !address_span(line).0.is_empty()
}

/// How many digits `text` begins with.
fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// `/pat/` or `?pat?`'s own span: the delimiter, the pattern up to
/// the next unescaped delimiter, and that delimiter where there is
/// one — nvim's own rule, the closing mark optional only where
/// nothing follows the pattern in this address item.
fn pattern_span(text: &str) -> usize {
    let delimiter = text.as_bytes()[0] as char;
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        if c == delimiter && !escaped {
            return i + delimiter.len_utf8();
        }
        escaped = c == '\\' && !escaped;
    }
    text.len()
}

/// The offset `text` begins with and what follows it: `+N`, `-N`, a sign
/// alone for 1, or a bare `N`, which goes forward.
fn offset(text: &str) -> (isize, &str) {
    let rest = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (number, rest) = rest.split_at(digits(rest));
    let by = match number {
        "" => 1,
        number => number.parse().unwrap_or(isize::MAX),
    };
    (if text.starts_with('-') { -by } else { by }, rest)
}

/// The line of a number, which 0 has none of: as nvim, the first.
fn index(line: isize) -> usize {
    usize::try_from(line).unwrap_or(0).saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec;

    use reovim_pattern::Pattern;

    use super::{address_span, offset, split_unescaped};
    use crate::slices::substituted;

    fn subst(line: &str, pat: &str, rep: &str, all: bool) -> Option<String> {
        let pattern = Pattern::parse(pat, false, false).unwrap();
        substituted(line, &pattern, rep, all).expect("a budget to spare")
    }

    #[test]
    fn substitution_replaces_the_first_match_or_every_one() {
        assert_eq!(subst("a a a", "a", "b", false), Some("b a a".into()));
        assert_eq!(subst("a a a", "a", "b", true), Some("b b b".into()));
        assert_eq!(subst("abc", "x", "y", true), None);
        assert_eq!(subst("abc", "", "-", true), Some("-a-b-c".into()));
        assert_eq!(subst("", "^", "> ", true), Some("> ".into()));
        assert_eq!(subst("ab", "$", ";", true), Some("ab;".into()));
        assert_eq!(subst("a,b", ",", "\\r", false), Some("a\nb".into()));
        assert_eq!(subst("héllo", "l", "L", true), Some("héLLo".into()));
        assert_eq!(subst("aaa", "a*", "b", true), Some("b".into()));
    }

    #[test]
    fn a_backslash_keeps_a_separator() {
        assert_eq!(split_unescaped("a/b/c", '/'), vec!["a", "b", "c"]);
        assert_eq!(split_unescaped("a\\/b/c", '/'), vec!["a\\/b", "c"]);
        assert_eq!(split_unescaped("a\\\\/b", '/'), vec!["a\\\\", "b"]);
        assert_eq!(split_unescaped("", '/'), vec![""]);
        assert_eq!(split_unescaped("a/", '/'), vec!["a", ""]);
    }

    #[test]
    fn the_address_span_is_syntax_alone_nothing_resolved() {
        assert_eq!(address_span(".x"), (".", "x"));
        assert_eq!(address_span("$"), ("$", ""));
        assert_eq!(address_span("3,"), ("3,", ""));
        assert_eq!(address_span("50s/a/b/"), ("50", "s/a/b/"));
        assert_eq!(address_span("s/a/b/"), ("", "s/a/b/"), "no digit: no item");
        assert_eq!(address_span("%s"), ("%", "s"), "% is a whole range alone");
        assert_eq!(address_span("'a,'bs/x/y/"), ("'a,'b", "s/x/y/"));
        assert_eq!(address_span("'<,'>d"), ("'<,'>", "d"));
        assert_eq!(address_span("5;+2d"), ("5;+2", "d"));
        assert_eq!(address_span("/x/,$d"), ("/x/,$", "d"));
        assert_eq!(address_span("/x\\/y/d"), ("/x\\/y/", "d"), "escaped /");
        assert_eq!(address_span("12"), ("12", ""));
        assert_eq!(address_span("1,2;$-d"), ("1,2;$-", "d"));
        assert_eq!(address_span("\\/,\\&d"), ("\\/,\\&", "d"));
        assert_eq!(address_span(": 1 , 2 :d x"), ("1 , 2", "d x"));
    }

    #[test]
    fn a_sign_alone_counts_one() {
        assert_eq!(offset("+2-1"), (2, "-1"));
        assert_eq!(offset("-2"), (-2, ""));
        assert_eq!(offset("++"), (1, "+"));
        assert_eq!(offset("3d"), (3, "d"));
    }
}
