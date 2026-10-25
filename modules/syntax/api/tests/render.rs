//! Committed host declarations track the public APIs.

#[test]
fn committed_renderings_match() {
    assert_eq!(
        include_str!("../syntax.syntax.fipe"),
        reovim_syntax_api::syntax::text("syntax"),
    );
    assert_eq!(
        include_str!("../syntax.view.fipe"),
        reovim_syntax_api::view::text("syntax"),
    );
}

#[test]
fn indent_answers_preserve_signed_advice() {
    use reovim_sdk::{decode, encode};
    use reovim_syntax_api::view::Indent;

    for columns in [-4, -2, -1, 0, 5] {
        let advice = Indent { generation: 7, columns };
        assert_eq!(decode::<Indent>(&encode(&advice)).unwrap(), advice);
    }
}
