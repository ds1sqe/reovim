//! Identity rewriting follows the same declared value walk as validation.

use reovim_kernel_interface::{Error, Field, Rd, Ty, value};

fn nested() -> Ty {
    Ty::Record(
        "example.Value".into(),
        vec![
            Field { name: "opaque".into(), ty: Ty::U64 },
            Field {
                name: "items".into(),
                ty: Ty::Sequence(
                    2,
                    Box::new(Ty::Choice(
                        "example.Item".into(),
                        vec![Field {
                            name: "resources".into(),
                            ty: Ty::Array(2, Box::new(Ty::Rd)),
                        }],
                    )),
                ),
            },
            Field { name: "blob".into(), ty: Ty::Bytes(8) },
        ],
    )
}

fn encoded() -> Vec<u8> {
    let mut bytes = 7_u64.to_le_bytes().to_vec();
    bytes.extend(1_u32.to_le_bytes());
    bytes.push(0);
    bytes.extend(7_u64.to_le_bytes());
    bytes.extend(9_u64.to_le_bytes());
    bytes.extend(8_u32.to_le_bytes());
    bytes.extend(7_u64.to_le_bytes());
    bytes
}

#[test]
fn only_typed_identities_are_translated_through_nested_values() {
    let mut bytes = encoded();
    let mut seen = Vec::new();
    value::map_rds(&mut bytes, &nested(), |rd| {
        seen.push(rd);
        Ok(Rd(rd.0 + 100))
    })
    .unwrap();
    assert_eq!(seen, [Rd(7), Rd(9)]);
    let mut expected = encoded();
    expected[13..21].copy_from_slice(&107_u64.to_le_bytes());
    expected[21..29].copy_from_slice(&109_u64.to_le_bytes());
    assert_eq!(bytes, expected);
    assert!(value::fits(&bytes, &nested()));
}

#[test]
fn failed_mapping_preserves_the_original_value() {
    let mut bytes = encoded();
    let result = value::map_rds(&mut bytes, &nested(), |rd| {
        if rd == Rd(9) { Err(Error::Gone) } else { Ok(Rd(107)) }
    });
    assert_eq!(result, Err(Error::Gone));
    assert_eq!(bytes, encoded());
}

#[test]
fn malformed_values_never_invoke_the_translator() {
    let mut bytes = encoded();
    bytes.push(0);
    assert!(!value::fits(&bytes, &nested()));
    let result = value::map_rds(&mut bytes, &nested(), |_| {
        panic!("invalid bytes reached the identity translator")
    });
    assert_eq!(result, Err(Error::Invalid));
    assert_eq!(bytes.last(), Some(&0));
}

#[test]
fn an_absent_resource_never_enters_the_identity_translator() {
    let mut bytes = Rd::NONE.0.to_le_bytes();
    value::map_rds(&mut bytes, &Ty::Rd, |_| {
        panic!("absence is shared, not a resource to resolve")
    })
    .unwrap();
    assert_eq!(Rd(u64::from_le_bytes(bytes)), Rd::NONE);
}
