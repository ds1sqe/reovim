use alloc::{string::String, vec::Vec};

use super::Change;

fn edits(old: &str, new: &str) -> Vec<(u64, u64, String)> {
    let change = Change::between(old.as_bytes(), new.as_bytes());
    let edits = change.edits().unwrap();
    edits.into_iter().map(|e| (e.at, e.len, e.text)).collect()
}

#[test]
fn a_change_is_sent_as_what_differs() {
    // A view of bytes has a space here that no edit can touch.
    assert_eq!(
        edits("0: 00ff 412e", "0: 0041 422e"),
        [(5, 2, "41".into()), (9, 1, "2".into())]
    );
    // Whole characters, though the first byte of both is the same.
    assert_eq!(edits("aéb", "aèb"), [(1, 2, "è".into())]);
    // The same with the last byte.
    assert_eq!(edits("aéb", "aĩb"), [(1, 2, "ĩ".into())]);
    assert_eq!(edits("aéb", "aèèb"), [(1, 2, "èè".into())]);
    assert_eq!(edits("abc", "ac"), [(1, 1, String::new())]);
    assert_eq!(edits("abc", "abc"), []);
}
