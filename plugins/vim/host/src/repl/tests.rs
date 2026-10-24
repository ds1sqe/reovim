use super::*;

fn transcript() -> Repl {
    Repl::new(
        Rd(1),
        Binding {
            path: "/self/dev/buffers/0".into(),
            rd: Rd(2),
            shared: true,
            name: String::new(),
        },
        "[Fipe REPL 1]".into(),
    )
}

#[test]
fn edits_carry_entry_and_remove_affected_diagnostics() {
    let mut repl = transcript();
    repl.spans.push(Span { range: 6..13, style: sgr::RED, diagnostic: true });
    repl.moved(&crate::Edit { at: 0, len: 0, text: "λ".into(), join: false });
    assert_eq!(repl.entry, "λfipe> ".len());
    assert!(repl.spans.iter().any(|span| span.range == (8..15)));
    repl.moved(&crate::Edit { at: 8, len: 1, text: "x".into(), join: false });
    assert!(!repl.spans.iter().any(|span| span.diagnostic));
    assert_eq!(repl.entry, 8);
}

#[test]
fn typing_at_entry_start_belongs_to_the_entry() {
    let mut repl = transcript();
    repl.moved(&crate::Edit {
        at: 6,
        len: 0,
        text: "1 + 1".into(),
        join: true,
    });
    let text = "fipe> 1 + 1";
    assert_eq!(&text[repl.range(text)], "1 + 1");
    assert_eq!(repl.spans[0].range, 0..6);
}
