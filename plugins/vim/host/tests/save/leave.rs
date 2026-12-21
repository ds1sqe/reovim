//! Ordered input, forced quits and the result of a write after a split closes.

use super::common::current_window;
use super::{Step, fixture, lines, saving, typed};

#[test]
fn a_force_can_pass_plain_motions_and_keep_its_exit_code() {
    for (keys, code) in [
        ("j:qa!<CR>", 0),
        ("klZQ", 0),
        (":q!<CR>", 0),
        (":q!<C-j>", 0),
        (":quit!<CR>", 0),
        (":qall!<CR>", 0),
        (":cq<CR>", 1),
        (":cquit<CR>", 1),
    ] {
        let (_rig, source, _host, mut tui) = fixture("quit-over-motion");
        typed(&mut tui, "ix<Esc>:w<CR>");
        assert_eq!(typed(&mut tui, keys), Step::Quit(code), "{keys}");
        assert!(source.started());
        assert_eq!(source.bytes(), b"before\n");
    }
}

#[test]
fn quit_text_keeps_its_place_in_queued_input() {
    for keys in [
        "xZQ",
        "iZQ:qa!<CR>",
        "A:q!<CR>",
        "/ZQ<CR>",
        ":echo :qa!<CR>",
        ":q! extra<CR>",
        "2ZQ",
        "dZQ",
        "fZQ",
        "tZQ",
        "mZQ",
        "\"aZQ",
        "<C-w>ZQ",
        "<Space>ZQ",
        "ZZ",
        ":wq<CR>",
        ":q<CR>",
    ] {
        let (_rig, source, host, mut tui) = fixture("save-keeps-order");
        typed(&mut tui, "ix<Esc>:w<CR>");
        assert!(!matches!(typed(&mut tui, keys), Step::Quit(_)), "{keys}");
        assert_eq!(saving(&host).phase, "running", "{keys}");
        assert_eq!(lines(&mut tui)[0], "xbefore", "{keys}");
        assert_eq!(source.bytes(), b"before\n");
    }
}

#[test]
fn a_queued_insert_really_inserts_the_quit_text() {
    let (_rig, source, _host, mut tui) = fixture("save-insert-quit");
    typed(&mut tui, ":w<CR>iZQ:qa!<Esc>");
    assert_eq!(lines(&mut tui)[0], "before");
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert_eq!(lines(&mut tui)[0], "ZQ:qa!before");
}

#[test]
fn a_mapping_decides_what_looks_like_a_quit() {
    for bind in [":bind ZQ set number<CR>", ":bind jZQ set number<CR>"] {
        let (_rig, source, host, mut tui) = fixture("save-bound-quit");
        typed(&mut tui, bind);
        typed(&mut tui, ":w<CR>");
        assert!(!matches!(typed(&mut tui, "jZQ"), Step::Quit(_)), "{bind}");
        assert_eq!(saving(&host).phase, "running");
        source.complete(Ok(()));
        assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
        assert!(lines(&mut tui)[0].trim_start().starts_with("1 before"));
    }
}

#[test]
fn a_complete_quit_binding_can_end_a_wait_for_a_write() {
    let (_rig, source, _host, mut tui) = fixture("save-bound-force");
    typed(&mut tui, ":bind <lt>Leader>k qa!<CR>:w<CR>");
    assert!(!matches!(typed(&mut tui, "<Space>"), Step::Quit(_)));
    assert_eq!(typed(&mut tui, "k"), Step::Quit(0));
    assert!(source.started());
}

#[test]
fn the_remaining_split_gets_the_real_result_of_a_whole_write() {
    use reovim_kernel_interface::Error;

    for (command, result) in [
        (":w<CR>", Ok(())),
        (":w<CR>", Err(Error::Denied)),
        (":wq<CR>", Ok(())),
        (":1w!<CR>", Ok(())),
    ] {
        let (_rig, source, host, mut tui) = fixture("split-whole-write");
        typed(&mut tui, "ix<Esc>:split<CR>");
        let before = current_window(&host);
        typed(&mut tui, command);
        let running = saving(&host);
        assert_eq!(running.phase, "running");
        assert!(!matches!(typed(&mut tui, "ZQ"), Step::Quit(_)));
        assert_ne!(current_window(&host), before);
        assert_eq!(saving(&host), running);
        source.complete(result);
        let step = reovim_rig::finish_write(&host, &mut tui);
        assert!(!matches!(step, Step::Quit(_)), "{command}");
        let observed = saving(&host);
        assert_eq!(observed.sequence, running.sequence);
        if result.is_ok() {
            assert_eq!(observed.phase, "done");
            assert_eq!(observed.error, "");
            assert_eq!(source.bytes(), b"xbefore\n");
        } else {
            assert_eq!(observed.phase, "failed");
            let failure = "E212: Can't open file for writing: Denied";
            assert_eq!(observed.error, failure);
            assert_eq!(source.bytes(), b"before\n");
        }
    }
}

#[test]
fn a_closed_split_does_not_continue_a_write_all_or_its_quit() {
    let (rig, source, host, mut tui) = fixture("split-write-all");
    let other = super::second(&rig, &host);
    typed(&mut tui, "ix<Esc>:split<CR>:wqa<CR>");
    let running = saving(&host);
    assert!(source.started());
    assert!(!matches!(typed(&mut tui, ":q!<CR>"), Step::Quit(_)));
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert!(!other.started());
    assert_eq!(other.bytes(), b"second\n");
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(saving(&host).sequence, running.sequence);
    assert_eq!(saving(&host).phase, "done");
}

#[test]
fn a_force_during_a_save_still_checks_another_modified_draft() {
    let (rig, source, host, mut tui) = fixture("quit-guard-other");
    let other = super::second(&rig, &host);
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert!(source.started());
    assert!(!matches!(typed(&mut tui, "ZQ"), Step::Quit(_)));
    assert_eq!(saving(&host).phase, "running");
    assert_eq!(lines(&mut tui)[0], "ysecond");
    let warning = super::said(&mut tui);
    assert!(warning.starts_with("E162:"), "{warning}");
    assert_eq!(other.bytes(), b"second\n");
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(lines(&mut tui)[0], "ysecond");
    assert_eq!(typed(&mut tui, ":qa!<CR>"), Step::Quit(0));
}

#[test]
fn a_closed_split_can_finish_writing_a_different_draft() {
    let (rig, source, host, mut tui) = fixture("quit-other-split");
    let other = super::second(&rig, &host);
    typed(&mut tui, ":split<CR>:b1<CR>:w<CR>");
    assert!(other.started());
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    let before = current_window(&host);
    assert!(!matches!(typed(&mut tui, ":q!<CR>"), Step::Quit(_)));
    assert_ne!(current_window(&host), before);
    assert_eq!(saving(&host), running);
    assert_eq!(lines(&mut tui)[0], "before");
    let during = super::said(&mut tui);
    assert!(!during.contains("Busy"), "{during}");
    other.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(saving(&host).sequence, running.sequence);
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(other.bytes(), b"ysecond\n");
    assert_eq!(source.bytes(), b"before\n");
}

#[test]
fn a_forced_exit_while_capture_replies_are_outstanding_keeps_its_code() {
    let (_rig, source, host, mut tui) = fixture("quit-held-capture");
    let _frame = host.wire().frame_scope();
    typed(&mut tui, "ix<Esc>:w<CR>");
    capture(&host, &source);
    assert_eq!(saving(&host).phase, "running");
    assert_eq!(typed(&mut tui, ":cq<CR>"), Step::Quit(1));
}

#[test]
fn a_split_can_close_without_waiting_for_the_capture_reply() {
    let (_rig, source, host, mut tui) = fixture("split-held-capture");
    typed(&mut tui, "ix<Esc>:split<CR>");
    let before = current_window(&host);
    let _frame = host.wire().frame_scope();
    typed(&mut tui, ":w<CR>");
    capture(&host, &source);
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    assert!(!matches!(typed(&mut tui, "ZQ"), Step::Quit(_)));
    assert_ne!(current_window(&host), before);
    assert_eq!(saving(&host), running);
    source.complete(Ok(()));
    for _ in 0..1024 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        if saving(&host).phase != "running" {
            break;
        }
    }
    let saved = saving(&host);
    assert_eq!(saved.sequence, running.sequence);
    assert_eq!(saved.phase, "done");
    assert_eq!(source.bytes(), b"xbefore\n");
}

fn capture(host: &super::Host, source: &super::SaveSource) {
    for _ in 0..128 {
        host.poll_owned();
        host.serve();
        if source.started() {
            break;
        }
    }
    assert!(source.started());
}
