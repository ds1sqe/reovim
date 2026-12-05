//! Semantic controls; the root owns execution and full conformance hookup.

use super::{
    Caps, capitals, grapheme, is_word, permitted, spell_fold, title, upper,
};
use alloc::string::String;
use alloc::vec::Vec;

#[test]
fn whole_word_states_include_uncased_positions_and_clusters() {
    for (word, expected) in [
        ("a1", Caps::Lower),
        ("A1", Caps::OneCap),
        ("A1b", Caps::OneCap),
        ("A1B", Caps::KeepCap),
        ("FLORB1", Caps::KeepCap),
        ("FL漢ORB", Caps::KeepCap),
        ("FLORB漢", Caps::KeepCap),
        ("_FLORB", Caps::AllCap),
        ("\u{e000}FLORB", Caps::KeepCap),
        ("\u{301}FLORB", Caps::KeepCap),
        ("A\u{301}FLORB", Caps::AllCap),
        ("-\u{301}FLORB", Caps::AllCap),
        ("iPhone", Caps::KeepCap),
    ] {
        assert_eq!(capitals(word), expected, "{word:?}");
    }
}

#[test]
fn aliases_need_permitted_states_and_identical_spell_folds() {
    for (word, expected_title, expected_upper) in [
        ("a1", Some("A1"), Some("A1")),
        ("a1b", Some("A1b"), None),
        ("A1b", None, None),
        ("a1B", None, None),
        ("A1B", None, None),
        ("florb1", Some("Florb1"), None),
        ("1florb", None, None),
        ("fl漢orb", Some("Fl漢orb"), None),
        ("\\florb", Some("\\Florb"), Some("\\FLORB")),
        ("-\u{301}florb", Some("-\u{301}Florb"), Some("-\u{301}FLORB")),
        ("Straßequux", None, None),
        ("ᾀquux", None, None),
        ("ıflorb", None, None),
        ("iPhone", None, Some("IPHONE")),
        ("ALLCAP", None, None),
    ] {
        assert_eq!(title(word).as_deref(), expected_title, "{word:?}");
        assert_eq!(upper(word).as_deref(), expected_upper, "{word:?}");
    }
}

#[test]
fn source_and_candidate_state_relation_is_explicit() {
    use Caps::{AllCap, KeepCap, Lower, OneCap};
    for (source, candidate, expected) in [
        (Lower, Lower, false),
        (Lower, OneCap, true),
        (Lower, AllCap, true),
        (Lower, KeepCap, false),
        (OneCap, Lower, false),
        (OneCap, OneCap, false),
        (OneCap, AllCap, true),
        (OneCap, KeepCap, false),
        (AllCap, Lower, false),
        (AllCap, OneCap, false),
        (AllCap, AllCap, false),
        (AllCap, KeepCap, false),
        (KeepCap, Lower, false),
        (KeepCap, OneCap, false),
        (KeepCap, AllCap, true),
        (KeepCap, KeepCap, false),
    ] {
        assert_eq!(permitted(source, candidate), expected);
    }
}

#[test]
fn spelling_classes_are_not_identifier_or_alphabetic_classes() {
    for (ch, expected) in [
        ('1', true),
        ('_', false),
        ('\u{b5}', true),
        ('²', false),
        ('\u{301}', true),
        ('漢', true),
        ('\u{e000}', true),
        ('\u{203f}', false),
        ('😀', false),
        ('★', false),
    ] {
        assert_eq!(is_word(ch), expected, "{ch:?}");
    }
}

#[test]
fn spell_fold_scans_scalars_and_handles_sigma_context() {
    for (word, expected) in [
        ("Σ", "ς"),
        ("Σa", "σa"),
        ("Σ-a", "ς-a"),
        ("ςa", "σa"),
        ("Σ\u{301}", "σ\u{301}"),
        ("Σ漢", "σ漢"),
        ("ßİı", "ßİı"),
        ("ᾀ", "ᾀ"),
    ] {
        assert_eq!(spell_fold(word).collect::<String>(), expected, "{word:?}");
    }
}

fn cluster_heads(word: &str) -> String {
    grapheme::clusters(word).map(|(_, ch)| ch).collect()
}

#[test]
fn neovim_clusters_have_ascii_arabic_emoji_and_indic_adjustments() {
    for (word, expected) in [
        ("a\u{301}b", "ab"),
        ("-\u{301}florb", "-florb"),
        ("\u{600}a", "\u{600}a"),
        ("\u{644}\u{627}x", "\u{644}x"),
        ("🇰🇷🇺🇸", "🇰🇺"),
        ("👩\u{200d}👩\u{200d}👧", "👩"),
        ("\u{94d}\u{301}\u{915}", "\u{94d}"),
        ("\u{1100}\u{1161}\u{11a8}", "\u{1100}"),
    ] {
        assert_eq!(cluster_heads(word), expected, "{word:?}");
    }
}

#[test]
fn raw_break_state_keeps_linker_and_tracks_regional_pairs() {
    let mut indic = grapheme::Break::default();
    assert!(!indic.between('\u{94d}', '\u{301}'));
    assert!(!indic.between('\u{301}', '\u{915}'));
    let mut regional = grapheme::Break::default();
    assert!(!regional.between('🇰', '🇷'));
    assert!(regional.between('🇷', '🇺'));
    assert!(!regional.between('🇺', '🇸'));
    let mut crlf = grapheme::Break::default();
    assert!(!crlf.between('\r', '\n'));
}

fn check_grapheme_line(number: usize, raw: &str) {
    let line = raw.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return;
    }
    let mut tokens = line.split_whitespace();
    assert_eq!(tokens.next(), Some("÷"), "line {number}");
    let entries: Vec<_> = tokens.collect();
    assert!(entries.len().is_multiple_of(2), "line {number}");
    let mut chars = Vec::new();
    let mut boundaries = Vec::new();
    for pair in entries.as_chunks::<2>().0 {
        let code = u32::from_str_radix(pair[0], 16).unwrap();
        chars.push(char::from_u32(code).unwrap());
        assert!(matches!(pair[1], "÷" | "×"), "line {number}");
        boundaries.push(pair[1] == "÷");
    }
    assert_eq!(boundaries.last(), Some(&true), "line {number}");
    let mut state = grapheme::Break::default();
    for (index, pair) in chars.windows(2).enumerate() {
        assert_eq!(
            state.between(pair[0], pair[1]),
            boundaries[index],
            "line {number}: {pair:?}"
        );
    }
}

#[test]
fn pinned_unicode_18_grapheme_break_conformance() {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/GraphemeBreakTest-18.0.0.txt"
    ));
    for (index, line) in fixture.lines().enumerate() {
        check_grapheme_line(index + 1, line);
    }
}
