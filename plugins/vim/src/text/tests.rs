use super::*;
use crate::{Key, Vim};
use alloc::string::ToString;
use reovim_kernel_interface::Rd;

fn pressed(vim: &mut Vim, keys: &str) {
    for key in keys.chars() {
        vim.key(crate::tapped(Key::Char(key), 0));
    }
}

#[test]
fn a_turn_without_a_key_does_not_walk_the_text_again() {
    let mut vim = Vim::default();
    let lines: String = (0..500).map(|n| n.to_string() + " line\n").collect();
    vim.loaded(lines.as_bytes());
    pressed(&mut vim, "Gk$");
    let _ = vim.view(20);
    let walks = vim.buffer_state.text.walks.get();
    for _ in 0..5 {
        vim.resized(20, 80);
        assert_eq!(vim.page_needed(), None);
        let _ = vim.view(20);
        assert_eq!(vim.position(), (498, 7));
    }
    assert_eq!(vim.buffer_state.text.walks.get(), walks);
}

#[test]
fn a_change_of_the_text_forgets_its_places() {
    let mut text = Text::default();
    text.push_str("ab\ncd\n");
    assert_eq!((text.place(4), text.line(1)), ((1, 1), Some(3)));
    text.insert(0, '\n');
    assert_eq!((text.place(4), text.line(1)), ((2, 0), Some(1)));
    assert_eq!((text.line(3), text.line(4)), (Some(7), None));
    assert_eq!(text.line(3), Some(7));
}

#[test]
fn several_windows_on_one_text_do_not_walk_it_again() {
    let mut vim = Vim::default();
    let text = "a line\n".repeat(500);
    vim.opened(Rd(20), None, text.as_bytes(), 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    for window in 2..5 {
        pressed(&mut vim, &(window * 100).to_string());
        pressed(&mut vim, "G");
        let _ = vim.view(20);
        vim.copy_window(Rd(window - 1), Rd(window)).unwrap();
        vim.activate_window(Rd(window)).unwrap();
    }
    let mut walks = 0;
    for _ in 0..5 {
        let _ = vim.view(20);
        let cursor = |window| vim.window_view(Rd(window)).unwrap().cursor;
        assert_eq!([1, 2, 3].map(cursor), [199 * 7, 299 * 7, 399 * 7]);
        let now = vim.buffer_state.text.walks.get();
        assert!(walks == 0 || walks == now, "{walks} then {now}");
        walks = now;
    }
}

#[test]
fn a_count_of_chars_looks_for_the_ends_of_its_line_once() {
    let line = "ab cd ".repeat(1000);
    let walks = |count: &str, key| {
        let mut vim = Vim::default();
        vim.loaded(line.as_bytes());
        pressed(&mut vim, "3000l");
        pressed(&mut vim, count);
        let before = vim.buffer_state.text.walks.get();
        vim.key(crate::tapped(key, 0));
        assert_ne!((count, vim.position().1), (count, 3000));
        vim.buffer_state.text.walks.get() - before
    };
    for key in ['l', 'h', 'X', '~', 'w', 'b'].map(Key::Char) {
        assert_eq!(walks("2", key), walks("500", key), "{key:?}");
    }
    assert_eq!(walks("2", Key::Backspace), walks("500", Key::Backspace));
}
