//! Syntax candidates share window controls, fences and edit anchors.
mod common;
use common::{Vim, typed};
use core::{ops::Range, slice::from_ref};
use reovim_kernel_interface::{Error, Rd};

const TEXT: &str =
    "fn outer() {\n  let f = || {\n    one();\n    two();\n  };\n}\ntail\n";

fn scene(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("fdm=syntax");
    vim
}

fn supply(vim: &mut Vim, answer: Result<&[Range<u64>], Error>) {
    let (epoch, _) = vim.syntax_fold_request(Rd(1)).unwrap().unwrap();
    vim.supply_syntax_folds(Rd(1), epoch, answer).unwrap();
}

fn settle(vim: &mut Vim) {
    for _ in 0..4096 {
        let step = vim.advance_folds(Rd(1)).unwrap();
        assert!(step.units <= 4096);
        assert!(step.bytes <= 64 * 1024);
        if !step.pending {
            return;
        }
    }
    panic!("normalization did not settle");
}

fn ranges() -> Vec<Range<u64>> {
    vec![0..(TEXT.find("tail").unwrap() as u64), 23..51]
}

#[test]
fn whole_lines_deduplicate_keep_nesting_and_drive_the_existing_controls() {
    let mut vim = scene(TEXT);
    let mut raw = ranges();
    raw.extend([0..12, 23..54, 0..TEXT.find("tail").unwrap() as u64]);
    supply(&mut vim, Ok(&raw));
    assert_eq!(vim.fold_candidates(Rd(1), 0, 0), Err(Error::Busy));
    settle(&mut vim);
    let found = vim.fold_candidates(Rd(1), 0, TEXT.len() as u64).unwrap();
    assert_eq!(found.iter().map(|v| v.level).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(found[0].range.line, 0);
    assert_eq!(found[0].range.lines, 6);
    assert_eq!(found[1].range.line, 1);
    assert_eq!(found[1].range.lines, 4);
    typed(&mut vim, "jzc");
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, [found[1].range.clone()]);
    typed(&mut vim, "za");
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
    typed(&mut vim, "zM");
    assert!(vim.window_folds(Rd(1)).unwrap().1.contains(&found[0].range));
    typed(&mut vim, "zR");
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
    assert_eq!(vim.text(), TEXT);
}

#[test]
fn crossing_ranges_drop_the_later_header_without_removing_other_folds() {
    let text = "a\nb\nc\nd\ne\nf\n";
    let mut vim = scene(text);
    supply(&mut vim, Ok(&[0..6, 2..8, 8..12]));
    settle(&mut vim);
    let found = vim.fold_candidates(Rd(1), 0, text.len() as u64).unwrap();
    assert_eq!(found.iter().map(|v| v.range.line).collect::<Vec<_>>(), [0, 4]);
    assert!(vim.notice().2.contains("Dropped 1 crossing"));
}

#[test]
fn busy_retains_closed_header_anchors_across_edits_until_exact_publication() {
    let mut vim = scene(TEXT);
    supply(&mut vim, Ok(&ranges()));
    settle(&mut vim);
    typed(&mut vim, "zc");
    let old = vim.syntax_fold_request(Rd(1)).unwrap();
    assert!(old.is_none());
    typed(&mut vim, "O// before<Esc>");
    let (epoch, _) = vim.syntax_fold_request(Rd(1)).unwrap().unwrap();
    supply(&mut vim, Err(Error::Busy));
    assert_eq!(vim.window_folds(Rd(1)), Err(Error::Busy));
    // Typed text would open the fold.
    let end = vim.text().find("fn outer").unwrap();
    let end = end + vim.text()[end..].find('\n').unwrap();
    vim.ran(|vim| vim.replace(end, 0, " // changed".into()));
    assert_eq!(
        vim.supply_syntax_folds(Rd(1), epoch, Ok(&ranges())),
        Err(Error::Stale)
    );
    let text = vim.text().to_owned();
    let from = text.find("fn outer").unwrap() as u64;
    let to = text.find("tail").unwrap() as u64;
    supply(&mut vim, Ok(core::slice::from_ref(&(from..to))));
    settle(&mut vim);
    let closed = vim.window_folds(Rd(1)).unwrap().1;
    assert_eq!(closed[0].line, 1);
    assert_eq!(closed[0].lines, 6);
    assert_eq!(closed[0].from, from);
}

#[test]
fn all_open_and_all_closed_intents_apply_during_busy_preparation() {
    let mut vim = scene(TEXT);
    supply(&mut vim, Err(Error::Busy));
    assert!(vim.advance_folds(Rd(1)).unwrap().pending);
    assert!(!vim.folds_proven_open(Rd(1)).unwrap());
    typed(&mut vim, "zR");
    assert!(vim.folds_proven_open(Rd(1)).unwrap());
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
    supply(&mut vim, Ok(&ranges()));
    settle(&mut vim);
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
    typed(&mut vim, "A // edit<Esc>zM");
    assert!(!vim.folds_proven_open(Rd(1)).unwrap());
    let end = vim.text().find("tail").unwrap() as u64;
    supply(&mut vim, Ok(core::slice::from_ref(&(0..end))));
    settle(&mut vim);
    assert_ne!(vim.window_folds(Rd(1)).unwrap().1, []);
}

/// No fold of the text before stays over lines a scan was refused for.
#[test]
fn a_refused_answer_opens_the_folds_kept_from_the_text_before() {
    let mut vim = scene(TEXT);
    supply(&mut vim, Ok(&ranges()));
    settle(&mut vim);
    typed(&mut vim, "zM");
    typed(&mut vim, "GAx<Esc>gg");
    supply(&mut vim, Err(Error::Denied));
    refused(&mut vim, "E: syntax folds failed");
    typed(&mut vim, "j");
    assert_eq!(vim.position().0, 1, "the next line, not the fold's end");
}

/// The window is shown without folds, the reason said and not a second
/// time in general words.
fn refused(vim: &mut Vim, said: &str) {
    assert_eq!(vim.fold_candidates(Rd(1), 0, 0), Ok(vec![]));
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
    vim.say_folds_left_out(Rd(1)).unwrap();
    assert_eq!(vim.notice().2, said);
}

#[test]
fn unsupported_is_empty_once_and_errors_never_fall_back_to_markers_or_indent() {
    let mut vim = scene("head {{{\n  body\nend }}}\n");
    supply(&mut vim, Err(Error::Unsupported));
    assert!(vim.notice().2.contains("No syntax folds query"));
    assert_eq!(vim.fold_candidates(Rd(1), 0, 0).unwrap(), []);
    typed(&mut vim, "A x<Esc>");
    supply(&mut vim, Err(Error::Unsupported));
    assert!(!vim.notice().2.contains("No syntax folds query"));
    for (error, said) in [
        (Error::Stale, "E: syntax folds changed; stale answer refused"),
        (Error::NoSpace, "E: syntax fold limit exceeded"),
        (Error::Denied, "E: syntax folds failed"),
    ] {
        typed(&mut vim, "A x<Esc>");
        supply(&mut vim, Err(error));
        refused(&mut vim, said);
    }
}

#[test]
fn malformed_answers_and_limits_refuse_atomically_and_cancel_retires_epochs() {
    let mut vim = scene("é\na\nb\n");
    supply(&mut vim, Ok(core::slice::from_ref(&(1..6))));
    settle(&mut vim);
    refused(&mut vim, "E: invalid syntax fold answer");
    typed(&mut vim, "A x<Esc>");
    supply(&mut vim, Ok(&vec![0..6; 4097]));
    refused(&mut vim, "E: syntax fold limit exceeded");
    typed(&mut vim, "A y<Esc>");
    let (epoch, _) = vim.syntax_fold_request(Rd(1)).unwrap().unwrap();
    vim.cancel_folds(Rd(1)).unwrap();
    assert_eq!(
        vim.supply_syntax_folds(Rd(1), epoch, Ok(&[])),
        Err(Error::Stale)
    );
    assert!(vim.syntax_fold_request(Rd(1)).unwrap().is_none());
    assert!(vim.advance_folds(Rd(1)).unwrap().pending);
    assert!(vim.syntax_fold_request(Rd(1)).unwrap().is_some());
}

#[test]
fn large_normalization_is_sliced_and_new_text_discards_old_partial_work() {
    let text = "line\n".repeat(100_000);
    let mut vim = scene(&text);
    supply(&mut vim, Ok(core::slice::from_ref(&(0..text.len() as u64))));
    assert!(vim.advance_folds(Rd(1)).unwrap().pending);
    typed(&mut vim, "zRAx<Esc>");
    let len = vim.text().len() as u64;
    supply(&mut vim, Ok(core::slice::from_ref(&(0..len))));
    settle(&mut vim);
    let found = vim.fold_candidates(Rd(1), 0, len).unwrap();
    assert_eq!(found[0].range.lines, 100_000);
    assert_eq!(found[0].range.to, len);
    let too_many = "\n".repeat(262_145);
    let mut over = scene(&too_many);
    supply(&mut over, Ok(&[]));
    settle(&mut over);
    refused(&mut over, "E: syntax fold limit exceeded");
}

/// No grammar reads a text that is not UTF-8, and the row says so.
#[test]
fn a_text_that_is_not_utf_8_names_its_own_reason() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, b"a\xff\nb\n", 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("fdm=syntax");
    supply(&mut vim, Err(Error::Invalid));
    let said = vim.saying();
    assert_eq!(said, "E: this text is not UTF-8 and is not folded");
}

/// What an edit leaves of an open fold is open, whatever node it is now.
#[test]
fn an_edit_closes_no_open_syntax_fold() {
    let mut vim = scene("fn a() {\n  one();\n  two();\n}\ntail\n");
    supply(&mut vim, Ok(from_ref(&(0..29))));
    settle(&mut vim);
    typed(&mut vim, "zMzodd");
    assert_eq!(vim.text(), "  one();\n  two();\n}\ntail\n");
    supply(&mut vim, Ok(from_ref(&(0..20))));
    settle(&mut vim);
    assert_eq!(vim.fold_candidates(Rd(1), 0, 20).unwrap().len(), 1);
    assert_eq!(vim.window_folds(Rd(1)).unwrap().1, []);
}
