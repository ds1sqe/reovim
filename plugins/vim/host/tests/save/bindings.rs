//! A binding gets the same keys and clock while a write is held.

use super::{
    Host, Rc, Rig, SaveSource, Step, Tui, fixture, lines, saving, typed,
};
use std::cell::Cell;
use std::thread;

/// The queued keys are read as they are without a write before them.
fn quit_after_mismatch(binding: &str, keys: &str, code: u8) {
    let (_rig, source, host, mut tui) =
        fixture(thread::current().name().unwrap());
    typed(&mut tui, &format!(":bind {binding} set number<CR>ix<Esc>:w<CR>"));
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    assert!(!matches!(typed(&mut tui, keys), Step::Quit(_)), "{keys}");
    assert_eq!(saving(&host), running);
    source.complete(Ok(()));
    let step = reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(step, Step::Quit(code), "{binding} {keys}");
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn an_unmatched_z_binding_gives_back_zq() {
    quit_after_mismatch("Zx", "ZQ", 0);
}

#[test]
fn an_unmatched_colon_binding_gives_back_quit() {
    quit_after_mismatch(":x", ":q!<CR>", 0);
}

#[test]
fn an_unmatched_colon_binding_gives_back_quit_all() {
    quit_after_mismatch(":x", ":qa!<CR>", 0);
}

#[test]
fn an_unmatched_colon_binding_keeps_the_cquit_exit_code() {
    quit_after_mismatch(":x", ":cq<CR>", 1);
}

#[test]
fn an_unmatched_motion_binding_gives_back_the_start_of_zq() {
    quit_after_mismatch("jx", "jZQ", 0);
}

#[test]
fn two_motions_given_back_together_can_precede_a_quit() {
    quit_after_mismatch("jx", "jj:q!<CR>", 0);
}

#[test]
fn a_returned_z_bypasses_its_binding_but_a_fresh_z_uses_it() {
    for (keys, code) in [("jZQ", 0), ("jjZQ", 1)] {
        let (_rig, source, _host, mut tui) = fixture("save-returned-z");
        typed(&mut tui, ":bind jx set number<CR>:bind ZQ cq<CR>:w<CR>");
        assert!(!matches!(typed(&mut tui, keys), Step::Quit(_)), "{keys}");
        source.complete(Ok(()));
        assert_eq!(tui.tick().unwrap(), Step::Quit(code), "{keys}");
    }
}

#[test]
fn a_failed_long_binding_runs_its_longest_bound_head() {
    let (_rig, source, _host, mut tui) = clocked();
    typed(&mut tui, ":bind Z qa!<CR>:bind ZQ cq<CR>");
    typed(&mut tui, ":bind ZQhh set number<CR>:w<CR>");
    assert!(!matches!(typed(&mut tui, "ZQhl"), Step::Quit(_)));
    source.complete(Ok(()));
    assert_eq!(tui.tick().unwrap(), Step::Quit(1));
}

#[test]
fn a_shorter_binding_that_sets_an_option_stays_behind_the_write() {
    let (_rig, source, host, mut tui) = clocked();
    typed(&mut tui, ":bind ZQ set number<CR>:bind ZQhh qa!<CR>");
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert!(!matches!(typed(&mut tui, "ZQhl"), Step::Quit(_)));
    assert_eq!(saving(&host).phase, "running");
    assert_eq!(lines(&mut tui)[0], "xbefore");
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert!(lines(&mut tui)[0].trim_start().starts_with("1 xbefore"));
    assert_eq!(source.bytes(), b"xbefore\n");
}

const START: u64 = 1_000_000_000;
const DUE: u64 = START + 1_000_000_000;
thread_local! { static NOW: Cell<u64> = const { Cell::new(START) }; }

fn clocked() -> (Rig, Rc<SaveSource>, Rc<Host>, Tui) {
    NOW.set(START);
    super::with_host(thread::current().name().unwrap(), "", |rig| {
        let host = Rc::new(Host::over(rig.client(), || NOW.get()));
        for (name, plugin) in [
            ("term", reovim_sdk::env::surface()),
            ("fipe", reovim_plugin_fipe::boot()),
        ] {
            host.load(name, plugin.module, plugin.drivers).unwrap();
        }
        host
    })
}

#[test]
fn the_bar_says_writing_once_the_message_has_gone() {
    let (_rig, source, host, mut tui) = clocked();
    typed(&mut tui, "ix<Esc>:w<CR>");
    let gone = START + 3_000_000_000;
    for (now, word) in [(gone - 1, ""), (gone, "writing")] {
        NOW.set(now);
        tui.tick().unwrap();
        assert_eq!(super::stop::word(&host), word, "{now}");
    }
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(super::stop::word(&host), "");
}

/// A `:q` or a `:w` still meets the save that Ctrl-C let go.
#[test]
fn the_bar_says_writing_after_ctrl_c_too() {
    let (_rig, source, host, mut tui) = clocked();
    typed(&mut tui, "ix<Esc>:w<CR>");
    let gone = START + 6_000_000_000;
    NOW.set(gone - 3_000_000_000);
    typed(&mut tui, "<C-c>");
    assert_eq!(
        super::said(&mut tui),
        "Stopped waiting, still saving \"module/controlled/file\""
    );
    for (now, word) in [(gone - 1, ""), (gone, "writing")] {
        NOW.set(now);
        tui.tick().unwrap();
        assert_eq!(super::stop::word(&host), word, "{now}");
    }
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(super::stop::word(&host), "");
}

/// They are of more use than that a save still runs.
#[test]
fn the_bar_names_the_files_left_before_it_says_writing() {
    let (rig, source, host, mut tui) = clocked();
    let _second = super::second(&rig, &host);
    typed(&mut tui, ":b0<CR>ix<Esc>:wa<CR>");
    assert!(source.started());
    typed(&mut tui, "<C-c>");
    let left = "not written: \"module/second/file\"";
    for now in [START, START + 3_000_000_000] {
        NOW.set(now);
        tui.tick().unwrap();
        assert_eq!(super::stop::word(&host), left);
    }
}

fn waiting(motions: &str) -> (Rig, Rc<SaveSource>, Rc<Host>, Tui) {
    let (rig, source, host, mut tui) = clocked();
    typed(&mut tui, ":bind ZQ qa!<CR>:bind ZQx set number<CR>");
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert!(source.started());
    typed(&mut tui, motions);
    assert!(!matches!(typed(&mut tui, "ZQ"), Step::Quit(_)));
    assert_eq!(saving(&host).phase, "running");
    (rig, source, host, tui)
}

#[test]
fn a_shorter_quit_waits_for_the_write_and_then_for_its_deadline() {
    let (_rig, source, _host, mut tui) = waiting("");
    NOW.set(DUE);
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    NOW.set(DUE - 1);
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    NOW.set(DUE);
    assert_eq!(tui.tick().unwrap(), Step::Quit(0));
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn a_shorter_quit_precedes_a_late_or_a_mismatching_key() {
    for (now, key) in [(DUE, "x"), (START + 10, "y")] {
        let (_rig, source, _host, mut tui) = waiting("");
        NOW.set(now);
        assert!(!matches!(typed(&mut tui, key), Step::Quit(_)));
        source.complete(Ok(()));
        assert_eq!(tui.tick().unwrap(), Step::Quit(0), "{key}");
        assert_eq!(source.bytes(), b"xbefore\n");
    }
}

#[test]
fn a_timely_continuation_keeps_the_longer_binding_after_the_write() {
    let (_rig, source, host, mut tui) = waiting("l");
    NOW.set(DUE - 1);
    assert!(!matches!(typed(&mut tui, "x"), Step::Quit(_)));
    NOW.set(DUE);
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert_eq!(lines(&mut tui)[0], "xbefore");
    assert_eq!(saving(&host).phase, "running");
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert!(lines(&mut tui)[0].trim_start().starts_with("1 xbefore"));
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(saving(&host).phase, "done");
    typed(&mut tui, "rT");
    assert!(lines(&mut tui)[0].trim_start().starts_with("1 xTefore"));
}
