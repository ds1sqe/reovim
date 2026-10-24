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
