use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::chrome::view_options::Values;

use crate::folds::{Candidate, Carried, Closed, Moved, State};
use crate::marks::Marks;
use crate::{Edit, edited};

/// Pieces of lines, short and wide, that make folds of each method.
const LINES: [&str; 12] = [
    "a\n",
    "\tb\n",
    "\té\n",
    "\t\t界c\n",
    "\t界\n",
    "\n",
    "\t\t\n",
    "é{{{\n",
    "\t}}}\n",
    "\t\td {{{2\n",
    "界\n",
    "\t\te }}}2\n",
];

struct Random(u64);

impl Random {
    fn under(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        usize::try_from((self.0 >> 33) % n as u64).unwrap()
    }

    fn text(&mut self, lines: usize) -> String {
        (0..lines).map(|_| LINES[self.under(LINES.len())]).collect()
    }

    /// A character's start in `text`, or its end.
    fn place(&mut self, text: &str) -> usize {
        let at = self.under(text.len() + 1);
        (0..=at).rev().find(|&at| text.is_char_boundary(at)).unwrap()
    }

    /// Anything, anywhere.
    fn any(&mut self, text: &str) -> Edit {
        let (a, b) = (self.place(text), self.place(text));
        let len = if self.under(3) == 0 { 0 } else { a.abs_diff(b) };
        let mut put = self.text(0);
        for _ in 0..self.under(3) {
            put.push_str(["é", "x\n", "\t界", "\n", "\ty\n"][self.under(5)]);
        }
        edited(a.min(b), len, put, false)
    }

    /// Some lines written anew, each as deep as it was.
    fn rewritten(&mut self, text: &str) -> Edit {
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let first = self.under(lines.len());
        let taken = 1 + self.under(lines.len() - first);
        let at = lines[..first].concat().len();
        let old = &lines[first..first + taken];
        let new: String = old.iter().map(|line| self.line(line)).collect();
        crate::minimal_edit(at, &old.concat(), &new, false)
    }

    fn line(&mut self, line: &str) -> String {
        let body = line.trim_start_matches('\t');
        let (tabs, end) = (&line[..line.len() - body.len()], "\n");
        let more = ["", "é", "x界"][self.under(3)];
        match body.strip_suffix('\n').unwrap_or(body) {
            "" => line.into(),
            _ if !line.ends_with('\n') => alloc::format!("{line}{more}"),
            body => alloc::format!("{tabs}{body}{more}{end}"),
        }
    }
}

fn options(method: &str) -> Values {
    Values { foldmethod: method.into(), shiftwidth: 8, ..Values::default() }
}

fn finished(state: &mut State, text: &str, options: &Values) {
    while state.pending() {
        state.advance(text, options);
    }
}

/// The folds of `text`, all closed, as a scan from nothing has them.
fn scanned(text: &str, method: &str) -> State {
    let options = Values { foldlevel: 0, ..options(method) };
    let mut state = State::default();
    let lines = if method == "syntax" { "indent" } else { method };
    state
        .prepare(text, &Values { foldmethod: lines.into(), ..options.clone() });
    finished(&mut state, text, &options);
    if method == "syntax" {
        // A node begins at its first line's text, not at the line.
        let ranges: Vec<_> = state
            .candidates
            .iter()
            .map(|v| v.marker as u64..v.range.to)
            .collect();
        state = State::default();
        state.prepare(text, &options);
        state.supplied(Ok(&ranges));
        while state.pending() {
            state.advance_syntax(text, 0);
        }
    }
    state
}

/// `edits`, each made on what the one before left.
fn changed(state: &mut State, text: &mut String, edits: &[Edit], by: &Values) {
    let mut marks = Marks::default();
    marks.index(text);
    let mut moved = Vec::new();
    for edit in edits {
        moved.push(Moved::new(edit, marks.lines()));
        let at = crate::counted(edit.at);
        text.replace_range(at..at + crate::counted(edit.len), &edit.text);
        marks.index(text);
    }
    state.edited(text, &Carried::new(moved), marks.lines(), by);
}

fn made(
    random: &mut Random,
    text: &str,
    one: fn(&mut Random, &str) -> Edit,
) -> Vec<Edit> {
    let mut text = String::from(text);
    (0..=random.under(3))
        .map(|_| {
            let edit = one(random, &text);
            let at = crate::counted(edit.at);
            text.replace_range(at..at + crate::counted(edit.len), &edit.text);
            edit
        })
        .collect()
}

fn on_lines(text: &str, fold: &Candidate) {
    let (from, to) =
        (crate::counted(fold.range.from), crate::counted(fold.range.to));
    let starts = |at: usize| at == 0 || text.as_bytes()[at - 1] == b'\n';
    assert!(starts(from), "{fold:?} starts inside a line of {text:?}");
    assert!(starts(to) || to == text.len(), "{fold:?} ends inside {text:?}");
    assert!(from <= fold.marker && fold.marker <= to, "{fold:?} {text:?}");
    assert!(text.is_char_boundary(fold.marker), "{fold:?} {text:?}");
    let lines = text[from..to].split_inclusive('\n').count() as u64;
    // The empty line after a last newline can be a fold's own.
    assert!(lines <= fold.range.lines && fold.range.lines <= lines + 1);
}

/// `one` over the fold methods, each with the same random numbers.
fn over_seeds(mut one: impl FnMut(&str, u64, Random)) {
    for seed in 0..6_000 {
        for method in ["indent", "syntax", "marker"] {
            one(method, seed, Random(seed));
        }
    }
}

#[test]
fn a_kept_fold_covers_whole_lines_after_any_edits() {
    over_seeds(|method, _, mut random| {
        let count = 1 + random.under(9);
        let mut text = random.text(count);
        let mut state = scanned(&text, method);
        for _ in 0..3 {
            let edits = made(&mut random, &text, Random::any);
            changed(&mut state, &mut text, &edits, &options(method));
            let all = state.closed.iter().chain(&state.candidates);
            all.for_each(|v| on_lines(&text, v));
        }
    });
}

fn ranges(state: &State) -> Vec<Closed> {
    state.closed.iter().map(|v| v.range.clone()).collect()
}

#[test]
fn a_kept_fold_equals_a_scan_where_the_edits_change_no_fold() {
    let mut kept = 0;
    over_seeds(|method, seed, mut random| {
        let count = 2 + random.under(9);
        let mut text = random.text(count);
        // The empty line it would leave last is no line to write anew.
        let bare = random.under(3) == 0 && !text.ends_with("\n\n");
        text.truncate(text.len() - usize::from(bare));
        let mut state = scanned(&text, method);
        let before = text.clone();
        let edits = made(&mut random, &text, Random::rewritten);
        changed(&mut state, &mut text, &edits, &options(method));
        // Their markers may be any character put before the old one.
        let fresh = scanned(&text, method);
        let (mine, all) = (ranges(&state), ranges(&fresh));
        assert!(
            mine.iter().all(|v| all.contains(v)),
            "{method} {seed}: {before:?} to {text:?}: {mine:?} of {all:?}"
        );
        kept += mine.len();
        if method == "indent" {
            finished(&mut state, &text, &options(method));
            assert_eq!(state.candidates, fresh.candidates, "{seed} {text:?}");
        }
    });
    assert!(kept > 6_000, "the edits kept {kept} folds");
}

#[test]
fn a_kept_fold_gains_and_loses_the_lines_put_and_taken_in_it() {
    // The fold is b, c and d; `to` is where e starts.
    let text = "a\n\tb\n\tc\n\td\ne\nf\n";
    for (at, len, put, line, lines) in [
        // Whole lines: in the fold, its last, from its last on, above it.
        (5, 0, "\tx\n", 1, 4),
        (5, 3, "", 1, 2),
        (8, 3, "", 1, 2),
        (8, 5, "", 1, 2),
        (5, 6, "\tx\n", 1, 2),
        (8, 4, "", 1, 2),
        (8, 4, "\ty\n", 1, 3),
        (8, 5, "\ty\n", 1, 3),
        (0, 0, "x\ny\n", 3, 3),
        (0, 2, "", 0, 3),
        // Below it, and a new line's text at its end.
        (11, 0, "x\n", 1, 3),
        (11, 2, "", 1, 3),
        (10, 0, "\n\tx", 1, 4),
        // Its last line joined to the next, and to the one before.
        (10, 1, " ", 1, 3),
        (10, 1, "", 1, 3),
        (7, 2, " ", 1, 2),
        // Its first line joined to the one above.
        (1, 1, "", 0, 3),
        // The same lines written anew across its end.
        (9, 3, "D\nE", 1, 3),
        (6, 6, "C\nE", 1, 3),
    ] {
        for method in ["indent", "syntax"] {
            let (mut text, mut state) = (text.into(), scanned(text, method));
            let edit = edited(at, len, String::from(put), false);
            changed(&mut state, &mut text, &[edit], &options(method));
            let range = &state.closed[0].range;
            on_lines(&text, &state.closed[0]);
            assert_eq!(
                (range.line, range.lines),
                (line, lines),
                "{method} {at} {len} {put:?}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Seen,
    Hidden,
    Put,
}

/// One change of whole lines or of a line's indent, and with it what each
/// line was.
fn line_edit(random: &mut Random, text: &str, was: &mut Vec<Line>) -> Edit {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let first = random.under(lines.len());
    let at = lines[..first].concat().len();
    match random.under(4) {
        0 if first > 0 => {
            let taken = 1 + random.under((lines.len() - first).min(3));
            was.drain(first..first + taken);
            let len = lines[first..first + taken].concat().len();
            edited(at, len, String::new(), false)
        }
        1 => {
            let count = 1 + random.under(3);
            was.splice(first..first, (0..count).map(|_| Line::Put));
            edited(at, 0, random.text(count), false)
        }
        2 if lines[first].starts_with('\t') => {
            edited(at, 1, String::new(), false)
        }
        _ => edited(at, 0, "\t".into(), false),
    }
}

fn lines_of(fold: &Candidate) -> core::ops::Range<usize> {
    let from = crate::counted(fold.range.line);
    from..from + crate::counted(fold.range.lines)
}

/// Some folds of `text` opened, and what each of its lines is then.
fn some_opened(random: &mut Random, state: &mut State) -> Vec<Line> {
    for fold in state.candidates.clone() {
        if random.under(3) > 0 {
            state.closed.retain(|v| v != &fold);
        }
    }
    let hidden =
        |line| state.closed.iter().any(|v| lines_of(v).contains(&line));
    let line = |at| if hidden(at) { Line::Hidden } else { Line::Seen };
    (0..9).map(line).collect()
}

/// The scan after an edit; a syntax tree answers at once.
fn rescanned(state: &mut State, text: &str, method: &str, by: &Values) {
    if method != "syntax" {
        return finished(state, text, by);
    }
    let fresh = scanned(text, method).candidates;
    state.closed = state.retained(&fresh, by.foldlevel);
    state.candidates = fresh;
}

/// A fold that is closed over a line in sight was closed before: it grew.
#[test]
fn no_edit_closes_a_fold_over_a_line_in_sight() {
    let mut looked = 0;
    over_seeds(|method, seed, mut random| {
        let mut text = random.text(9);
        let level = random.under(3) as u64;
        let by = Values { foldlevel: level, ..options(method) };
        let mut state = scanned(&text, method);
        let mut was = some_opened(&mut random, &mut state);
        let (before, mut now) = (text.clone(), text.clone());
        let mut edits = Vec::new();
        for _ in 0..=random.under(3) {
            let edit = line_edit(&mut random, &now, &mut was);
            let at = crate::counted(edit.at);
            now.replace_range(at..at + crate::counted(edit.len), &edit.text);
            edits.push(edit);
        }
        // One undo step at once, or with a scan after each edit.
        let at_once = random.under(2) == 0;
        for edit in edits.iter_mut().skip(1) {
            edit.join = true;
        }
        for edits in edits.chunks(if at_once { edits.len() } else { 1 }) {
            changed(&mut state, &mut text, edits, &by);
            rescanned(&mut state, &text, method, &by);
        }
        for fold in &state.closed {
            let lines = &was[lines_of(fold)];
            // The scan before can have closed what this step put.
            let shut =
                lines[0] == Line::Hidden || !at_once && lines[0] == Line::Put;
            assert!(
                shut || !lines.contains(&Line::Seen),
                "{method} {seed}: {before:?} {edits:?} {was:?} {fold:?}"
            );
            looked += 1;
        }
    });
    assert!(looked > 6_000, "{looked} folds were closed");
}
