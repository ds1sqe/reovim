use super::{COMMIT, TRACKED, reconstruct};
use std::collections::BTreeSet;

fn message(body: &[u8]) -> Vec<u8> {
    [TRACKED, body, COMMIT, b"Aborting\n"].concat()
}

#[test]
fn raw_tab_newline_and_non_utf8_path_has_one_exact_reconstruction() {
    let path = b"weird\t\nx-\xff".to_vec();
    let paths = BTreeSet::from([path.clone()]);
    let detail = message(&[b"\t".as_slice(), &path, b"\n"].concat());
    assert_eq!(reconstruct(&detail, &paths), Some(vec![path]));
}

#[test]
fn two_possible_path_sets_refuse_instead_of_splitting_lines() {
    let paths =
        BTreeSet::from([b"a".to_vec(), b"b".to_vec(), b"a\n\tb".to_vec()]);
    assert_eq!(reconstruct(&message(b"\ta\n\tb\n"), &paths), None);
}

#[test]
fn missing_or_truncated_framing_never_invents_a_path() {
    let paths = BTreeSet::from([b"file".to_vec()]);
    assert_eq!(reconstruct(&message(b"\tother\n"), &paths), None);
    assert_eq!(reconstruct(&message(b"\tfile\n")[..40], &paths), None);
}
