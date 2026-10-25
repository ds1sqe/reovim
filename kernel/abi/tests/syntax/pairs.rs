//! Pair consumers get structural and parser facts, never generated text.
use super::tokens::{opened, replace};
use super::{Rd, Rig, decode, encode, view};

const OLD_TOKEN_RESERVE: usize = 12 + 256 * (24 + 128);

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd) {
    answer_capacity(rig, endpoint, source);
    for (language, text, at, kind, expected) in [
        ("rust", "type X = Vec<", 12u64, "<", "type_arguments"),
        ("html", "<p", 2, "/>", ">"),
        ("python", "'''", 0, "string_start", "string_end"),
    ] {
        replace(rig, source, "", text);
        let h = opened(rig, endpoint, source, language);
        let bytes = rig.exact(h, 1, &encode(&at)).unwrap();
        let answer: view::Nodes = decode(&bytes).unwrap();
        let leaf = &answer.items[0];
        assert_eq!(leaf.kind, kind);
        assert_eq!(leaf.missing, language == "html");
        assert!(
            leaf.before
                .symbols
                .iter()
                .chain(&leaf.after.symbols)
                .any(|name| name == expected)
        );
        if language == "html" {
            let tag = answer
                .items
                .iter()
                .find(|n| n.kind == "self_closing_tag")
                .unwrap();
            let name =
                tag.children.iter().find(|n| n.kind == "tag_name").unwrap();
            assert_eq!(
                &text[usize::try_from(name.at).unwrap()
                    ..usize::try_from(name.at + name.len).unwrap()],
                "p"
            );
        }
        rig.close(h);
        replace(rig, source, text, "");
    }
    replace(rig, source, "", "a<");
    let h = opened(rig, endpoint, source, "rust");
    let answer: view::Nodes =
        decode(&rig.exact(h, 1, &encode(&1u64)).unwrap()).unwrap();
    assert!(!answer.items[0].after.available);
    assert_eq!(answer.items[0].after.symbols, [] as [String; 0]);
    rig.close(h);
    replace(rig, source, "a<", "");
}

fn answer_capacity(rig: &Rig, endpoint: Rd, source: Rd) {
    let text =
        format!("fn item() {{ {}0{}; }}", "(".repeat(20), ")".repeat(20));
    let at = text.find('0').unwrap() as u64;
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "rust");
    let range = view::Range { from: 0, to: 0 };
    let tokens: view::Tokens =
        decode(&rig.exact(h, 0, &encode(&range)).unwrap()).unwrap();
    assert_eq!(tokens.items, [] as [view::Capture; 0]);
    let bytes = rig.exact(h, 1, &encode(&at)).unwrap();
    assert!(
        bytes.len() > OLD_TOKEN_RESERVE,
        "fixture crosses the old allocation bound"
    );
    let answer: view::Nodes = decode(&bytes).unwrap();
    assert_eq!(answer.items[0].kind, "integer_literal");
    assert!(answer.items.iter().any(|n| n.kind == "parenthesized_expression"));
    let tokens: view::Tokens =
        decode(&rig.exact(h, 0, &encode(&range)).unwrap()).unwrap();
    assert_eq!(tokens.items, [] as [view::Capture; 0]);
    let again: view::Nodes =
        decode(&rig.exact(h, 1, &encode(&at)).unwrap()).unwrap();
    assert_eq!(again, answer);
    rig.close(h);
    replace(rig, source, &text, "");
}
