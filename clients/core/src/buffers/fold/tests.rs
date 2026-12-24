use super::{PART, Stretch, landing, take, text};
use alloc::{format, string::String, vec, vec::Vec};

fn edit(at: usize, len: usize, text: &str) -> text::Edit {
    text::Edit { at: at as u64, len: len as u64, text: text.into() }
}

fn put(text: &mut String, edits: &[text::Edit]) {
    for edit in edits {
        let at = usize::try_from(edit.at).unwrap();
        let end = at + usize::try_from(edit.len).unwrap();
        text.replace_range(at..end, &edit.text);
    }
}

fn folded(edits: &[text::Edit], now: &str) -> (Vec<Stretch>, Vec<text::Edit>) {
    let mut all = Vec::new();
    for edit in edits {
        take(&mut all, edit).unwrap();
    }
    let parts = landing(&all, now.as_bytes()).unwrap();
    (all, parts)
}

#[test]
fn what_is_put_where_text_was_taken_counts_once() {
    let edits = [edit(5, 2, ""), edit(1, 2, ""), edit(3, 0, "Q")];
    let edits = [&edits[..], &[edit(1, 0, "Q")]].concat();
    let mut now = String::from("abc\nabc\n");
    put(&mut now, &edits);
    assert_eq!(now, "aQ\naQ\n");
    let (all, parts) = folded(&edits, &now);
    assert_eq!(
        all,
        [Stretch { old: 1..3, new: 1..2 }, Stretch { old: 5..7, new: 4..5 }]
    );
    assert_eq!(parts, [edit(5, 2, "Q"), edit(1, 2, "Q")]);
}

#[test]
fn folded_edits_make_the_text_the_edits_made() {
    let mut seed = 7_u64;
    let mut below = |most: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(11);
        usize::try_from(seed >> 33).unwrap() % most
    };
    for round in 0..2_000 {
        let old: String = (0..40).map(|i| char::from(b'a' + i % 26)).collect();
        let (mut now, mut edits) = (old.clone(), vec![]);
        for _ in 0..=below(8) {
            let at = below(now.len() + 1);
            let len = below(6).min(now.len() - at);
            let one = edit(at, len, &"XYZW"[..below(5)]);
            put(&mut now, core::slice::from_ref(&one));
            edits.push(one);
        }
        let (all, parts) = folded(&edits, &now);
        let mut again = old;
        put(&mut again, &parts);
        assert_eq!(again, now, "{round}: {edits:?}");
        assert!(all.is_sorted_by(|a, b| a.new.end < b.new.start), "{all:?}");
    }
}

#[test]
fn a_long_stretch_goes_in_parts_of_whole_chars() {
    let text = format!("a{}", "é".repeat(PART / 2 + 1));
    let (_, parts) = folded(&[edit(3, 4, &text)], &format!("xyz{text}"));
    let sizes: Vec<_> = parts.iter().map(|one| one.text.len()).collect();
    assert_eq!(sizes, [PART - 1, 4]);
    assert_eq!((parts[1].at, parts[1].len), (3 + PART as u64 - 1, 0));
}
