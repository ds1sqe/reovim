//! Direct candidate selection uses parsed personal forms and real dictionaries.

use super::{EMPTY_DIC, PERSONAL_AFF, Personal};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use spellbook::Dictionary;

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|word| String::from(*word)).collect()
}

fn select(source: &str, raw: &[&str], region: &str) -> Vec<String> {
    let personal = Personal::parse(source.as_bytes()).unwrap();
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    personal.select_candidates(words(raw), region, &base)
}

#[test]
fn crlf_ends_the_line_once_for_words_and_region_headers() {
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    let list = Personal::parse(b"/regions=us\r\noddword/1\r\n").unwrap();
    let (kind, known) = list.classify("oddword", "us", &base);
    assert_eq!((kind.name(), known), ("good", true));
    assert_eq!(
        Personal::parse(b"oddword\r\r\n").err(),
        Some(reovim_kernel_interface::Error::Unsupported)
    );
    assert_eq!(
        Personal::parse(b"/regions=us\r\r\n").err(),
        Some(reovim_kernel_interface::Error::Invalid)
    );
}

#[test]
fn accepted_slots_stay_unchanged_and_groups_deduplicate_in_first_order() {
    let source = "trail\\/=\nTrail\\/=\n";
    assert_eq!(select(source, &["trail\\"], ""), words(&["trail\\"]));
    assert_eq!(
        select(source, &["TRAIL\\"], ""),
        words(&["Trail\\", "trail\\"])
    );
    assert_eq!(
        select(source, &["trail\\", "TRAIL\\", "Trail\\", "TRAIL\\"], ""),
        words(&["trail\\", "Trail\\"])
    );
    assert_eq!(
        select("trail\\/=\n", &["trail\\.."], ""),
        words(&["trail\\.."])
    );
}

#[test]
fn rejected_slots_recover_ambiguous_and_generic_stored_keys_in_map_order() {
    let source = "iPhone/=\niPHONE/=\nl'Word/=\n";
    assert_eq!(
        select(source, &["IPHONE", "L'WORD", "IPHONE"], ""),
        words(&["iPHONE", "iPhone", "l'Word"])
    );
    assert_eq!(
        select(source, &["iPhone", "IPHONE"], ""),
        words(&["iPhone", "iPHONE"])
    );
    assert_eq!(select(source, &[], ""), Vec::<String>::new());
    assert_eq!(select(source, &["ABSENT"], ""), Vec::<String>::new());
}

#[test]
fn final_metadata_controls_recovery_without_overriding_intrinsic_slots() {
    for source in
        ["obsolete\\/?\nobsolete\\/!\n", "obsolete\\/!\nobsolete\\/?\n"]
    {
        assert_eq!(select(source, &["OBSOLETE\\"], ""), Vec::<String>::new());
    }
    for source in ["winner\\/=\nwinner\\/=!\n", "winner\\/=!\nwinner\\/=\n"] {
        assert_eq!(select(source, &["WINNER\\"], ""), words(&["winner\\"]));
    }
    assert_eq!(
        select("123/!\n", &["123", "123.."], ""),
        words(&["123", "123.."])
    );
    assert_eq!(select("rare\\/=?\n", &["RARE\\"], ""), words(&["rare\\"]));
    assert_eq!(
        select("target\\/!\nTaRgEt\\/=\n", &["TARGET\\"], ""),
        words(&["TaRgEt\\"])
    );
}

#[test]
fn requested_region_and_base_fallback_filter_recovered_keys() {
    let source = "/regions=usca\nscoped\\/=?1\n";
    assert_eq!(select(source, &["SCOPED\\"], "us"), words(&["scoped\\"]));
    assert_eq!(select(source, &["SCOPED\\"], "ca"), Vec::<String>::new());
    assert_eq!(select(source, &["SCOPED\\"], "gb"), words(&["scoped\\"]));
    let source = "/regions=usca\nlocal\\/=1\nLoCaL\\/=2\n";
    assert_eq!(select(source, &["local\\"], "ca"), words(&["LoCaL\\"]));

    let source = "/regions=usca\nbase\\word/=1\nBASEWORD/=\n";
    let personal = Personal::parse(source.as_bytes()).unwrap();
    let base =
        Dictionary::new(PERSONAL_AFF, "2\nbase\\word/K\nbaseword/K\n").unwrap();
    assert!(base.check("base\\word"));
    assert_eq!(personal.classify("base\\word", "ca", &base).0.name(), "good");
    assert_eq!(
        personal.select_candidates(words(&["BASE\\WORD"]), "ca", &base),
        words(&["base\\word"])
    );
    assert_eq!(
        personal.select_candidates(words(&["baseword"]), "ca", &base),
        words(&["baseword"])
    );
    assert!(!personal.classify("base\\word", "gb", &base).1);
}

#[test]
fn recovery_uses_whole_string_unicode_projections_without_normalization() {
    let cases = [
        ("Straße\\/=\n", "STRASSE\\", "Straße\\"),
        ("İstanbul\\/=\n", "i\u{307}stanbul\\", "İstanbul\\"),
        ("i\u{307}ς\\/=\n", "İΣ\\", "i\u{307}ς\\"),
    ];
    for (source, raw, expected) in cases {
        assert_eq!(select(source, &[raw], ""), words(&[expected]));
    }
    assert_ne!("İΣ\\".to_uppercase(), "i\u{307}ς\\".to_uppercase());
    assert_eq!("İΣ\\".to_lowercase(), "i\u{307}ς\\".to_lowercase());
    assert_eq!(
        select("Élan\\/=\n", &["E\u{301}LAN\\"], ""),
        Vec::<String>::new()
    );
}

#[test]
fn punctuation_backslash_counts_and_period_order_stay_literal() {
    let source = "trail\\/!\ntrail\\./=\ntrail.\\/=\nlead\\\\word/=\n";
    let cases = [
        ("TRAIL\\", &[][..]),
        ("TRAIL\\.", &["trail\\."][..]),
        ("TRAIL.\\", &["trail.\\"][..]),
        ("TRAIL\\..", &[][..]),
        ("trail\\..", &["trail\\.."][..]),
        ("LEAD\\WORD", &[][..]),
        ("LEAD\\\\WORD", &["lead\\\\word"][..]),
    ];
    for (raw, expected) in cases {
        assert_eq!(select(source, &[raw], ""), words(expected), "{raw:?}");
    }
}

fn ambiguous_word(mask: usize) -> String {
    let mut bits = mask;
    "abcde"
        .chars()
        .map(|ch| {
            let ch = if bits & 1 == 0 { ch } else { ch.to_ascii_uppercase() };
            bits >>= 1;
            ch
        })
        .chain(core::iter::once('\\'))
        .collect()
}

fn ambiguous_source(count: usize) -> (String, Vec<String>) {
    let mut keys: Vec<_> = (0..count).map(ambiguous_word).collect();
    keys.sort();
    let mut source = String::new();
    for key in &keys {
        source.push_str(key);
        source.push_str("/=\n");
    }
    (source, keys)
}

#[test]
fn all_unique_recoveries_reach_the_existing_final_limit() {
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    for count in [16, 17] {
        let (source, keys) = ambiguous_source(count);
        let personal = Personal::parse(source.as_bytes()).unwrap();
        let selected =
            personal.select_candidates(words(&["ABCDE\\"]), "", &base);
        assert_eq!(selected, keys);
        let answer = crate::bounded_suggestions(selected);
        assert_eq!(answer.items, keys[..16].to_vec());
        assert_eq!(answer.truncated, count > 16);
    }
}

#[test]
fn rejects_and_duplicates_do_not_consume_the_final_limit() {
    let (source, keys) = ambiguous_source(16);
    let personal = Personal::parse(source.as_bytes()).unwrap();
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    let mut raw = vec![String::from("ABSENT"); 20];
    raw.extend(core::iter::repeat_n(String::from("ABCDE\\"), 20));
    let answer =
        crate::bounded_suggestions(personal.select_candidates(raw, "", &base));
    assert_eq!(answer.items, keys);
    assert!(!answer.truncated);
}

#[test]
fn accepted_overlong_raw_survives_until_final_output_bound_handling() {
    let word = format!("{}\\", "x".repeat(359));
    let source = format!("{word}/=\n");
    let personal = Personal::parse(source.as_bytes()).unwrap();
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    let overlong = format!("{word}.");
    let selected =
        personal.select_candidates(vec![overlong.clone()], "", &base);
    assert_eq!(selected, vec![overlong]);
    let answer = crate::bounded_suggestions(selected);
    assert_eq!(answer.items, Vec::<String>::new());
    assert!(answer.truncated);
}

fn assert_kinds(source: &str, region: &str, cases: &[(&str, &str)]) {
    let personal = Personal::parse(source.as_bytes()).unwrap();
    let base = Dictionary::new(PERSONAL_AFF, EMPTY_DIC).unwrap();
    for (word, expected) in cases {
        assert_eq!(personal.classify(word, region, &base).0.name(), *expected);
    }
}

fn reverse_source(source: &str) -> String {
    let mut reversed = String::new();
    for line in source.lines().rev() {
        reversed.push_str(line);
        reversed.push('\n');
    }
    reversed
}

#[test]
fn matching_passes_retain_annotations_in_both_source_orders() {
    let source = "florb/!\nflorb/=\nlanequux\nlanequux/=!\n\
                  rarequux\nrarequux/=?\nordinary\nordinary/!\nordinary/?\n";
    let reverse = reverse_source(source);
    let cases = [
        ("florb", "bad"),
        ("Florb", "bad"),
        ("FLORB", "bad"),
        ("lanequux", "bad"),
        ("Lanequux", "good"),
        ("LANEQUUX", "good"),
        ("rarequux", "rare"),
        ("Rarequux", "good"),
        ("RAREQUUX", "good"),
        ("ordinary", "good"),
    ];
    for source in [source, reverse.as_str()] {
        assert_kinds(source, "", &cases);
    }
}

#[test]
fn original_cap_flags_order_folded_aliases_without_changing_keep_membership() {
    let source = "iPhone\niphone/!\nTitlequux\ntitlequux/!\n\
                  miXeD/!\nmiXeD/=\nkeEpCaP\nkeEpCaP/=!\n";
    let reverse = reverse_source(source);
    let cases = [
        ("iPhone", "good"),
        ("IPHONE", "bad"),
        ("iphone", "bad"),
        ("Iphone", "bad"),
        ("Titlequux", "good"),
        ("TITLEQUUX", "good"),
        ("titlequux", "bad"),
        ("miXeD", "bad"),
        ("MIXED", "bad"),
        ("keEpCaP", "good"),
    ];
    for source in [source, reverse.as_str()] {
        assert_kinds(source, "", &cases);
    }
}

#[test]
fn scoped_alternatives_survive_until_selected_region_evaluation() {
    let source = "/regions=usca\noutsidegood/!\noutsidegood/1\n\
                  playingrare/?\nplayingrare/1\n\
                  outsideRare/?\noutsideRare/1\n";
    let reverse = reverse_source(source);
    let outside = [
        ("outsidegood", "bad"),
        ("playingrare", "rare"),
        ("outsideRare", "rare"),
    ];
    let inside = [
        ("outsidegood", "good"),
        ("playingrare", "good"),
        ("outsideRare", "good"),
    ];
    for source in [source, reverse.as_str()] {
        assert_kinds(source, "ca", &outside);
        assert_kinds(source, "us", &inside);
        assert_kinds(source, "", &inside);
        assert_kinds(source, "gb", &inside);
    }
}

#[test]
fn matching_record_masks_union_without_erasing_other_predicates() {
    let source = "/regions=uscaau\nscoped/1\nscoped/2\nscoped/!\n";
    let reverse = reverse_source(source);
    for source in [source, reverse.as_str()] {
        assert_kinds(source, "us", &[("scoped", "good")]);
        assert_kinds(source, "ca", &[("scoped", "good")]);
        assert_kinds(source, "au", &[("scoped", "bad")]);
    }
}

#[test]
fn base_acceptance_promotes_each_region_miss_before_pass_selection() {
    let personal =
        Personal::parse(b"/regions=usca\nplaying/1\nplaying/!\n").unwrap();
    let base = Dictionary::new(PERSONAL_AFF, "1\nplaying/K\n").unwrap();
    assert!(base.check("playing"));
    assert_eq!(personal.classify("playing", "ca", &base).0.name(), "good");
}

#[test]
fn nearest_word_key_is_selected_before_matching_passes() {
    let source = "dotquux\ndotquux./!\ndotquux../?\n\
                  exactdot/!\nexactdot./=\n";
    let reverse = reverse_source(source);
    let cases = [
        ("dotquux", "good"),
        ("dotquux.", "bad"),
        ("dotquux..", "rare"),
        ("dotquux...", "rare"),
        ("exactdot", "bad"),
        ("exactdot.", "good"),
        ("exactdot..", "good"),
    ];
    for source in [source, reverse.as_str()] {
        assert_kinds(source, "", &cases);
    }
}

#[test]
fn recovery_uses_final_pass_result_to_veto_positive_alternatives() {
    let source = "veto\\/!\nveto\\/=\nsurvivor\\/=\n";
    let reverse = reverse_source(source);
    for source in [source, reverse.as_str()] {
        assert_eq!(select(source, &["VETO\\"], ""), Vec::<String>::new());
        assert_eq!(
            select(source, &["VETO\\", "SURVIVOR\\"], ""),
            words(&["survivor\\"])
        );
    }
}
