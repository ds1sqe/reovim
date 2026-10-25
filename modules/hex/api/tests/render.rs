//! Public host declarations stay reproducible.

#[test]
fn committed_rendering_matches() {
    assert_eq!(
        include_str!("../hex.hex.fipe"),
        reovim_hex_api::hex::text("hex"),
    );
}

#[test]
fn rows_preserve_offsets_and_partial_raw_bytes() {
    use reovim_hex_api::hex::{Row, Rows};
    use reovim_sdk::{decode, encode};

    let page = Rows {
        revision: 7,
        length: (1_u64 << 32) + 3,
        items: vec![Row { at: 1_u64 << 32, bytes: vec![0, 128, 255] }],
    };
    assert_eq!(decode::<Rows>(&encode(&page)).unwrap(), page);
}

#[test]
fn row_wire_bound_refuses_synthetic_extra_bytes() {
    use reovim_hex_api::hex::Row;
    use reovim_sdk::{Typed, dynamic, encode};

    let row = Row { at: 0, bytes: vec![255; 17] };
    assert!(dynamic::decode(&Row::ty(), &encode(&row)).is_err());
}
