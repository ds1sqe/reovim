//! A scroll by rows moves the screen, whatever the text and the cursor are.

use super::{Windows, common};
use reovim_client_tui::{Step, Tui};
use reovim_rig::typed;

/// What may leave the cursor and the top anywhere, one of these at a time.
const PLACES: &[&str] = &[
    "gj", "gk", "gj", "gk", "3gj", "4gk", "zt", "zt", "zz", "zb", "0", "$",
    "w", "7l", "j", "k", "G", "gg", "9G", "H", "M", "L", "<C-d>", "<C-u>",
    "<C-e>", "<C-y>", "2<C-e>", "3<C-y>", "gm", "20|", "150|",
];

/// Texts whose screen rows all differ, by name.
fn texts() -> Vec<(&'static str, String)> {
    let line = |pieces: &[&str], from: usize, count: usize| {
        let piece = |n| format!("{n}{}", pieces[n % pieces.len()]);
        (from..from + count).map(piece).collect::<String>()
    };
    let lines = |pieces: &[&str]| {
        // Short lines, empty lines and lines of many rows.
        let counts = [2, 60, 1, 25, 9, 90, 3, 40];
        let one = |n: usize| line(pieces, n * 100, counts[n % counts.len()]);
        (1..25).map(|n| one(n) + "\n").collect::<String>()
    };
    let controls = ["\x1b", "\u{9b}a", "\x07\x7f", "b"];
    let mixed = ["\t", "한", "\x1b", "x ", "é"];
    vec![
        ("plain", lines(&["a ", "bc", " d", "-"])),
        ("wide", lines(&["한글", "界", "가 "])),
        ("tabs", lines(&["\t", "a\t", "b"])),
        ("controls", lines(&controls)),
        ("mixed", lines(&mixed)),
        ("one plain", line(&["a ", "bc"], 1000, 400) + "\n"),
        ("one mixed", line(&mixed, 1000, 300)),
    ]
}

fn rows(tui: &mut Tui, width: u16) -> Vec<String> {
    let mut lines = tui.frame(width, 14).unwrap().lines;
    lines.truncate(13);
    lines
}

/// What was wrong with one row of `key`, from the rows of the screen alone.
fn stuck(tui: &mut Tui, width: u16, key: &str, home: &str) -> Option<String> {
    let before = rows(tui, width);
    let ended =
        if key == "<C-e>" { before[1].is_empty() } else { before[0] == home };
    let step = typed(tui, key);
    let after = rows(tui, width);
    let last = before.len() - 1;
    let moved = if key == "<C-e>" {
        before[1..] == after[..last]
    } else {
        before[..last] == after[1..]
    };
    let shown = step != Step::Same || before == after;
    let right = moved || ended && before == after;
    let row = |rows: &[String]| rows[..2].join("|");
    (!(right && shown))
        .then(|| format!("{key} {step:?}: {} => {}", row(&before), row(&after)))
}

/// Random numbers below what is asked, the same ones in every run.
struct Random(u32);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        usize::try_from(self.0 >> 16).unwrap() % end
    }
}

/// Go to some place and scroll there by up to three rows, many times. The
/// answer is every scroll that went wrong, behind the last keys.
fn wander(tui: &mut Tui, width: u16, random: &mut Random) -> Vec<String> {
    let home = rows(tui, width)[0].clone();
    let (mut keys, mut wrong) = (Vec::new(), Vec::new());
    for _ in 0..60 {
        for _ in 0..=random.below(3) {
            let key = PLACES[random.below(PLACES.len())];
            keys.push(key);
            typed(tui, key);
            rows(tui, width);
        }
        let key = ["<C-e>", "<C-y>"][random.below(2)];
        for _ in 0..=random.below(3) {
            keys.push(key);
            let last = keys[keys.len().saturating_sub(8)..].join(" ");
            let what = stuck(tui, width, key, &home);
            wrong.extend(what.map(|what| format!("{last}: {what}")));
        }
    }
    wrong
}

#[test]
fn a_scroll_by_rows_moves_the_screen_until_the_text_ends() {
    let mut wrong = Vec::new();
    let mut random = Random(1);
    for (name, text) in texts() {
        let (it, mut tui) = Windows::with_tui("scroll-rows");
        it.rig.file("text", text.as_bytes());
        let set = ":set noscrollbar wrap showbreak=<CR>:edit text<CR>";
        common::completed(&it.host, &mut tui, set);
        for (width, margin) in
            [(20, 0), (20, 2), (43, 0), (43, 2), (80, 0), (80, 2)]
        {
            rows(&mut tui, width);
            typed(&mut tui, &format!(":set scrolloff={margin}<CR>gg0zt"));
            let found = wander(&mut tui, width, &mut random);
            let at = |what| format!("{name} {width} so={margin} … {what}");
            wrong.extend(found.into_iter().map(at));
        }
    }
    let count = wrong.len();
    wrong.truncate(20);
    assert!(wrong.is_empty(), "{count}:\n{}", wrong.join("\n"));
}
