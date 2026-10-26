use super::*;

#[test]
fn whitespace_depth_uses_tab_stops_and_preserves_actual_indent() {
    assert_eq!(indentation(" \t  value\n", 4), (6, false));
    assert_eq!(indentation(" \t  value\n", 8), (10, false));
    assert_eq!(indentation("\t \n", 4), (5, true));
    assert_eq!(indentation("\n", 8), (0, true));
    let mut items = Vec::new();
    append(&mut items, 7, 6, 2).unwrap();
    assert_eq!(
        items.iter().map(|v| v.column).collect::<Vec<_>>(),
        alloc::vec![0, 2, 4]
    );
    assert!(items.iter().all(|v| v.at == 7
        && v.text == "│"
        && v.placement == looks::Virtual::OVERLAY));
}

#[test]
fn named_depth_and_output_bounds_refuse_without_partial_append() {
    let mut items = Vec::new();
    assert_eq!(append(&mut items, 0, 66, 2), Err(Error::NoSpace));
    assert_eq!(items, Vec::new());
    for at in 0..8 {
        append(&mut items, at, 64, 2).unwrap();
    }
    let before = items.clone();
    assert_eq!(append(&mut items, 9, 2, 2), Err(Error::NoSpace));
    assert_eq!(items, before);
}
