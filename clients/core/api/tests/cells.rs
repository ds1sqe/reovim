use reovim_client_api::{combining, width};

#[test]
fn block_marks_keep_their_scalar_layout_width() {
    for c in ['\u{300}', '\u{301}', '\u{36f}'] {
        assert!(combining(c));
        assert_eq!(width(c), 1);
    }
    for c in ['\u{2ff}', '\u{370}', 'é', '界', '\t'] {
        assert!(!combining(c));
    }
}
