use super::{lines, prompt, row};

#[test]
fn a_row_keeps_no_control_character_and_its_runs_stay_on_their_text() {
    for code in (0..0x20).chain(0x7f..0xa0) {
        let c = char::from_u32(code).unwrap();
        let text = format!("a{c}bc");
        let (at, end) = (1 + c.len_utf8() as u64, text.len() as u64);
        let runs = vec![(1, at, 7), (at, at + 1, 8), (at + 1, end + 1, 9)];
        let (plain, runs) = row(&text, runs);
        assert_eq!(plain, "a\u{fffd}bc", "{code:x}");
        assert_eq!(runs, [(1, 4, 7), (4, 5, 8), (5, 7, 9)], "{code:x}");
    }
    let (plain, runs) = row("a界", vec![(1, 4, 7)]);
    assert_eq!((&*plain, runs), ("a界", vec![(1, 4, 7)]));
}

#[test]
fn the_cursor_of_a_prompt_stands_behind_what_is_shown() {
    assert_eq!(prompt("/ > a\x1b界b", 7), ("/ > a^[界b".into(), 9));
    assert_eq!(prompt("/ > ls", 6), ("/ > ls".into(), 6));
}

#[test]
fn what_the_program_says_keeps_its_lines_only() {
    assert_eq!(lines("no \"a\x1b]2;x\x07\"\nnext"), "no \"a^[]2;x^G\"\nnext");
}
