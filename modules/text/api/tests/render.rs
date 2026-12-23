//! Committed host declarations track the public APIs.

#[test]
fn committed_renderings_match() {
    assert_eq!(
        include_str!("../text.open.fipe"),
        reovim_text_api::open::text("text"),
    );
    assert_eq!(
        include_str!("../text.text.fipe"),
        reovim_text_api::text::text("text"),
    );
    assert_eq!(
        include_str!("../text.history.fipe"),
        reovim_text_api::history::text("text"),
    );
    assert_eq!(
        include_str!("../text.publish.fipe"),
        reovim_text_api::publish::text("text"),
    );
}

#[test]
fn byte_and_view_renderings_match() {
    assert_eq!(
        include_str!("../text.bytes.fipe"),
        reovim_text_api::bytes::text("text"),
    );
    assert_eq!(
        include_str!("../text.source_view.fipe"),
        reovim_text_api::source_view::text("text"),
    );
}

#[test]
fn replacement_preserves_raw_values_and_order() {
    use reovim_sdk::{decode, encode};
    use reovim_text_api::bytes::{Edit, Replace};

    let request = Replace {
        expected: 9,
        edits: vec![
            Edit { at: 2, len: 1, bytes: vec![0, 255] },
            Edit { at: 3, len: 0, bytes: vec![128] },
        ],
    };
    assert_eq!(decode::<Replace>(&encode(&request)).unwrap(), request);
}

#[test]
fn full_raw_read_has_only_one_length_prefix() {
    use reovim_sdk::{dynamic, encode};
    use reovim_text_api::bytes;

    let source: Vec<u8> = (0..=255).cycle().take(65_536).collect();
    let wire = encode(&source);
    assert_eq!(&wire[..4], &65_536_u32.to_le_bytes());
    assert_eq!(&wire[4..], source);
    assert_eq!(wire.len(), 65_540, "64 KiB read wire size");
    let output = bytes::decl().methods[1].output.clone();
    assert!(dynamic::decode(&output, &wire).is_ok());
    let oversized = encode(&vec![255_u8; 65_537]);
    assert!(dynamic::decode(&output, &oversized).is_err());
}

#[test]
fn canonical_readback_rendering_matches() {
    assert_eq!(
        include_str!("../text.readback.fipe"),
        reovim_text_api::readback::text("text")
    );
}

#[test]
fn translate_rendering_matches() {
    assert_eq!(
        include_str!("../text.translate.fipe"),
        reovim_text_api::translate::text("text")
    );
}

#[test]
fn fixed_row_pages_rendering_matches() {
    assert_eq!(
        include_str!("../text.pages.fipe"),
        reovim_text_api::pages::text("text")
    );
}

#[test]
fn external_refresh_rendering_matches() {
    assert_eq!(
        include_str!("../text.refresh.fipe"),
        reovim_text_api::refresh::text("text")
    );
}

#[test]
fn leaving_rendering_matches() {
    assert_eq!(
        include_str!("../text.leaving.fipe"),
        reovim_text_api::leaving::text("text")
    );
}
