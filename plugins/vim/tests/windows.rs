//! Window ownership within a single modal session.
mod common;

use common::{Vim, typed};
use reovim_client_api::chrome::rows::Position;
use reovim_kernel_interface::{Error, Rd};
use reovim_plugin_vim::Mode;

#[test]
fn pointer_positions_update_an_inactive_window_without_changing_focus() {
    let mut vim = shared();
    vim.pointed(Rd(2), Position { cursor: 6, top: 6, want: 0 }, false).unwrap();
    assert_eq!(vim.position(), (0, 0));
    assert_eq!(vim.window_view(Rd(2)).unwrap().cursor, 6);
    assert_eq!(vim.window_view(Rd(2)).unwrap().top, 6);
    assert_eq!(vim.text(), "alpha\nbeta\ngamma\ndelta\n");
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "i");
    vim.pointed(Rd(2), Position { cursor: 7, top: 6, want: 1 }, true).unwrap();
    assert_eq!(vim.mode(), Mode::Insert);
    typed(&mut vim, "X<Esc>");
    assert_eq!(vim.text(), "alpha\nbXeta\ngamma\ndelta\n");
}

#[test]
fn wrapped_viewport_top_belongs_to_the_window_across_focus_changes() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"abcdefghijklmnop\n", 3, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("wrap");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.pointed(Rd(2), Position { cursor: 8, top: 4, want: 0 }, false).unwrap();
    assert_eq!(vim.window_view(Rd(2)).unwrap().top, 4);
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.view(3).top, 4);
    vim.activate_window(Rd(1)).unwrap();
    assert_eq!(vim.view(3).top, 0);
}

#[test]
fn invalid_pointer_source_positions_leave_the_view_unchanged() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, "界a\n".as_bytes(), 3, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    let before = vim.window_view(Rd(1)).unwrap();
    assert_eq!(
        vim.pointed(Rd(1), Position { cursor: 1, top: 0, want: 0 }, true),
        Err(Error::Invalid)
    );
    assert_eq!(vim.window_view(Rd(1)).unwrap(), before);
}

fn shared() -> Vim {
    let mut vim = Vim::default();
    vim.opened(
        Rd(20),
        Some(Rd(30)),
        b"alpha\nbeta\ngamma\ndelta\n",
        10,
        0,
        None,
    );
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim
}

#[test]
fn split_shares_text_registers_and_marks_with_independent_views() {
    let mut vim = shared();
    typed(&mut vim, "jllmayy");
    assert_eq!(vim.position(), (1, 2));
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (0, 0));
    typed(&mut vim, "p");
    assert_eq!(vim.text(), "alpha\nbeta\nbeta\ngamma\ndelta\n");
    assert_eq!(vim.window_view(Rd(1)).unwrap().cursor, 13);
    typed(&mut vim, "`a");
    assert_eq!(vim.position(), (2, 2));
    vim.activate_window(Rd(1)).unwrap();
    assert_eq!(vim.position(), (2, 2));
}

#[test]
fn each_window_keeps_its_options_and_wanted_column() {
    let mut vim = shared();
    vim.set("wrap scrolloff=2");
    typed(&mut vim, "$j");
    let first = vim.position();
    vim.activate_window(Rd(2)).unwrap();
    assert!(!vim.view_options().wrap);
    vim.set("cursorline scrolloff=0");
    typed(&mut vim, "ll");
    vim.activate_window(Rd(1)).unwrap();
    assert!(vim.view_options().wrap);
    assert!(!vim.view_options().cursorline);
    assert_eq!(vim.view_options().scrolloff, 2);
    assert_eq!(vim.position(), first);
    typed(&mut vim, "j");
    assert_eq!(vim.position(), (2, 4));
}

#[test]
fn focus_ends_operator_and_visual_without_losing_session_state() {
    let mut vim = shared();
    typed(&mut vim, "d");
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "l");
    assert_eq!(vim.text(), "alpha\nbeta\ngamma\ndelta\n");
    typed(&mut vim, "vl");
    vim.activate_window(Rd(1)).unwrap();
    assert_eq!(vim.mode(), Mode::Normal);
    typed(&mut vim, "gv");
    assert!(matches!(vim.mode(), Mode::Visual(_)));
}

#[test]
fn deleting_through_an_inactive_cursor_matches_nvim_landing() {
    let mut vim = shared();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "jjlll");
    vim.activate_window(Rd(1)).unwrap();
    vim.ran(|vim| vim.replace(0, "alpha\nbeta\ngamma\n".len(), String::new()));
    let passive = vim.window_view(Rd(2)).unwrap();
    assert_eq!(passive.cursor, 0);
    assert_eq!(passive.over, Rd(20));
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (0, 0));
    assert_eq!(vim.text(), "delta\n");
}

#[test]
fn inactive_cursor_tracks_lines_without_following_same_line_inserts() {
    let mut vim = shared();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "jjlll");
    vim.activate_window(Rd(1)).unwrap();
    typed(&mut vim, "Onew<Esc>");
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (3, 3));
    vim.activate_window(Rd(1)).unwrap();
    typed(&mut vim, "jjj0iXX<Esc>");
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (3, 3));
}

#[test]
fn passive_reads_leave_pending_input_and_focus_untouched() {
    let mut vim = shared();
    typed(&mut vim, "d");
    assert_eq!(vim.window_view(Rd(2)).unwrap().cursor, 0);
    typed(&mut vim, "d");
    assert_eq!(vim.text(), "beta\ngamma\ndelta\n");
    assert_eq!(vim.close_window(Rd(1)), Err(Error::Busy));
    vim.close_window(Rd(2)).unwrap();
    assert_eq!(vim.activate_window(Rd(2)), Err(Error::Gone));
}

#[test]
fn buffer_switch_remembers_each_windows_view_and_shares_buffer_marks() {
    let mut vim = shared();
    typed(&mut vim, "jllma");
    vim.leave();
    vim.opened(Rd(21), Some(Rd(31)), b"other\n", 10, 0, None);
    typed(&mut vim, "l");
    vim.leave();
    vim.opened(
        Rd(20),
        Some(Rd(30)),
        b"alpha\nbeta\ngamma\ndelta\n",
        10,
        0,
        None,
    );
    assert_eq!(vim.position(), (1, 2));
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (0, 0));
    typed(&mut vim, "`a");
    assert_eq!(vim.position(), (1, 2));
}

#[test]
fn undo_lands_in_undoing_window_and_keeps_other_window_position() {
    let mut vim = shared();
    typed(&mut vim, "iX<Esc>jlll");
    let other = vim.window_view(Rd(1)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "jjlu");
    vim.loaded(b"alpha\nbeta\ngamma\ndelta\n");
    assert_eq!(vim.position(), (0, 0));
    assert_eq!(vim.window_view(Rd(1)).unwrap().cursor, other.cursor - 1);
    vim.activate_window(Rd(1)).unwrap();
    assert_eq!(vim.position(), (1, 3));
}

#[test]
fn leaving_retains_passive_buffer_and_exposes_an_empty_active_view() {
    let mut vim = shared();
    typed(&mut vim, "jjll");
    vim.leave();
    assert_eq!(vim.view(10).over, reovim_client_api::NONE);
    assert_eq!(vim.view(10).cursor, 0);
    assert_eq!(vim.window_view(Rd(2)).unwrap().over, Rd(20));
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.text(), "alpha\nbeta\ngamma\ndelta\n");
}

#[test]
fn a_multi_edit_block_uses_each_edits_intermediate_coordinate_space() {
    let mut vim = shared();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "jjlll");
    vim.activate_window(Rd(1)).unwrap();
    typed(&mut vim, "<C-v>jjx");
    assert_eq!(vim.text(), "lpha\neta\namma\ndelta\n");
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.position(), (2, 3));
}

#[test]
fn focus_finishes_replace_mode_before_selecting_another_window() {
    let mut vim = shared();
    typed(&mut vim, "RXY");
    let _ = vim.finish_window();
    vim.activate_window(Rd(2)).unwrap();
    assert_eq!(vim.mode(), Mode::Normal);
    assert_eq!(vim.text(), "XYpha\nbeta\ngamma\ndelta\n");
    typed(&mut vim, "l");
    assert_eq!(vim.position(), (0, 1));
    vim.activate_window(Rd(1)).unwrap();
    assert_eq!(vim.position(), (0, 1));
}

#[test]
fn paged_replacement_keeps_global_retained_positions_marks_and_jumps() {
    use reovim_plugin_vim::{PageWant, Paging, Pos};
    let mut vim = Vim::default();
    vim.opened(Rd(20), Some(Rd(30)), b"aaa\nbbb\n", 1, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    let want = PageWant { line: 101, want: 1, top: 101 };
    vim.loaded_page(
        Paging { first: 100, rows: 1000, stride: 4 },
        b"aaa\nbbb\n",
        &want,
    )
    .unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    let jumps = vim.window_jumps(Rd(1)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    vim.loaded_page(
        Paging { first: 900, rows: 1000, stride: 4 },
        b"ccc\nddd\n",
        &PageWant { line: 901, want: 1, top: 901 },
    )
    .unwrap();
    typed(&mut vim, "rZ");
    assert_eq!(vim.window_view(Rd(1)).unwrap().cursor, 405);
    assert_eq!(vim.window_view(Rd(1)).unwrap().top, 404);
    assert_eq!(vim.window_jumps(Rd(1)).unwrap(), jumps);
    assert!(
        vim.window_marks(Rd(1))
            .unwrap()
            .iter()
            .any(|(name, pos, _)| *name == '['
                && *pos == Pos { line: 901, column: 1 })
    );
    assert_eq!(vim.window_position(Rd(1)), Err(Error::Busy));
    assert_eq!(vim.activate_window(Rd(1)), Err(Error::Busy));
    assert_eq!(vim.position(), (901, 1));
}

#[test]
fn transient_pointer_page_updates_global_passive_position_without_recentering()
{
    use reovim_plugin_vim::{PageWant, Paging};
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"aaa\nbbb\n", 1, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.loaded_page(
        Paging { first: 100, rows: 1000, stride: 4 },
        b"aaa\nbbb\n",
        &PageWant { line: 101, want: 1, top: 101 },
    )
    .unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    let prepared = Paging { first: 900, rows: 1000, stride: 4 }
        .prepare(b"ccc\nddd\n", PageWant { line: 901, want: 2, top: 900 })
        .unwrap();
    vim.pointed_page(
        Rd(2),
        Position { cursor: 3606, top: 3600, want: 2 },
        false,
        prepared,
    )
    .unwrap();
    assert_eq!(vim.window_view(Rd(2)).unwrap().cursor, 3606);
    assert_eq!(vim.window_view(Rd(2)).unwrap().top, 3600);
    assert_eq!(vim.position(), (101, 1));
    assert_eq!(vim.origin(), 400);
    assert_eq!(vim.text(), "aaa\nbbb\n");
}

#[test]
fn paged_hints_keep_shared_commands_and_omit_whole_file_commands() {
    use reovim_plugin_vim::{PageWant, Paging};
    for (prefix, shared, whole) in [
        ("g", "First line", "Previous word end"),
        ("z", "Center cursor line", "Close fold"),
    ] {
        let mut vim = Vim::default();
        vim.loaded(b"aaa\nbbb\n");
        vim.bind_with_doc(&format!("{prefix}x"), "2", "Second");
        typed(&mut vim, prefix);
        assert!(vim.binding_hints(1).bindings.iter().any(|b| b.doc == whole));
        typed(&mut vim, "<Esc>");
        vim.loaded_page(
            Paging { first: 100, rows: 1000, stride: 4 },
            b"aaa\nbbb\n",
            &PageWant { line: 101, want: 1, top: 101 },
        )
        .unwrap();
        typed(&mut vim, prefix);
        let rows = vim.binding_hints(1).bindings;
        assert!(rows.iter().any(|b| b.doc == "Second"));
        assert!(rows.iter().any(|b| b.doc == shared));
        assert!(!rows.iter().any(|b| b.doc == whole));
    }
}

/// `<C-\>` takes the key after it in a paged view too.
#[test]
fn a_paged_view_runs_no_key_after_ctrl_backslash() {
    use reovim_plugin_vim::{PageWant, Paging};
    let mut vim = Vim::default();
    vim.opened(Rd(20), Some(Rd(30)), b"aaa\nbbb\n", 1, 0, None);
    vim.loaded_page(
        Paging { first: 100, rows: 1000, stride: 4 },
        b"aaa\nbbb\n",
        &PageWant { line: 101, want: 1, top: 101 },
    )
    .unwrap();
    let before = vim.position();
    for keys in ["<C-\\>G", "<C-\\>h", "<C-\\><C-n>", "<C-4>x"] {
        typed(&mut vim, keys);
        assert_eq!(vim.position(), before, "{keys}");
        assert_eq!(vim.text(), "aaa\nbbb\n", "{keys}");
    }
    typed(&mut vim, "h");
    assert_ne!(vim.position(), before);
}

/// The text may be read again, and shorter, before the window is put
/// back.
#[test]
fn a_window_put_back_over_a_shorter_text_stays_inside_it() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, &b"line\n".repeat(50), 5, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    typed(&mut vim, "40G");
    let _ = vim.view(5);
    let saved = vim.checkpoint_window();
    vim.loaded(b"line\nlast\n");
    vim.restore_window(saved).unwrap();
    let view = vim.window_view(Rd(1)).unwrap();
    assert!(view.top <= 5 && view.cursor <= 9, "{view:?}");
}

#[test]
fn a_paged_view_takes_an_update() {
    use reovim_plugin_vim::{PageWant, Paging};
    let mut vim = Vim::default();
    vim.loaded_page(
        Paging { first: 100, rows: 1000, stride: 4 },
        b"aaa\nbbb\n",
        &PageWant { line: 101, want: 1, top: 101 },
    )
    .unwrap();
    for (line, taken) in [(":up<CR>", true), (":sort<CR>", false)] {
        typed(&mut vim, line);
        assert_eq!(vim.notice().2.is_empty(), taken, "{line}");
    }
}
