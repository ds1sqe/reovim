//! Source and query relations beyond the declared wire value bounds.
use reovim_kernel_interface::Error;
use reovim_syntax_api::view;

fn end(at: u64, len: u64, length: u64) -> Result<u64, Error> {
    at.checked_add(len).filter(|end| *end <= length).ok_or(Error::Invalid)
}

pub(in crate::buffers) fn spans(
    mut items: impl Iterator<Item = (u64, u64)>,
    range: &view::Range,
    length: u64,
) -> Result<(), Error> {
    if range.from > range.to || range.to > length {
        return Err(Error::Invalid);
    }
    items.try_for_each(|(at, len)| {
        let end = end(at, len, length)?;
        (range.from < range.to && at < end && at < range.to && end > range.from)
            .then_some(())
            .ok_or(Error::Invalid)
    })
}

pub(in crate::buffers) fn nodes(
    items: &[view::Node],
    at: u64,
    length: u64,
) -> Result<(), Error> {
    if at > length {
        return Err(Error::Invalid);
    }
    items.iter().try_for_each(|item| node(item, at, length))?;
    items.windows(2).try_for_each(|pair| {
        let inner_end = end(pair[0].at, pair[0].len, length)?;
        let outer_end = end(pair[1].at, pair[1].len, length)?;
        (pair[1].at <= pair[0].at && inner_end <= outer_end)
            .then_some(())
            .ok_or(Error::Invalid)
    })
}

fn node(item: &view::Node, at: u64, length: u64) -> Result<(), Error> {
    let stop = end(item.at, item.len, length)?;
    let contains = item.at <= at
        && (at < stop
            || at == stop && at == length
            || item.missing && item.len == 0 && item.at == at);
    if !contains {
        return Err(Error::Invalid);
    }
    item.children.iter().try_for_each(|child| {
        let stop_child = end(child.at, child.len, length)?;
        (child.at >= item.at && stop_child <= stop)
            .then_some(())
            .ok_or(Error::Invalid)
    })
}

#[test]
fn projected_spans_require_source_bounds_and_viewport_intersection() {
    let range = view::Range { from: 2, to: 4 };
    for (at, len) in [(u64::MAX, 2), (3, 6), (0, 1), (4, 1), (3, 0)] {
        assert_eq!(
            spans(core::iter::once((at, len)), &range, 8),
            Err(Error::Invalid)
        );
    }
    assert_eq!(spans(core::iter::once((0, 8)), &range, 8), Ok(()));
    let empty = view::Range { from: 2, to: 2 };
    assert_eq!(spans(core::iter::empty(), &empty, 8), Ok(()));
    assert_eq!(spans(core::iter::once((0, 8)), &empty, 8), Err(Error::Invalid));
}

#[cfg(test)]
fn candidate(at: u64, len: u64, missing: bool) -> view::Node {
    view::Node {
        at,
        len,
        missing,
        kind: "node".into(),
        children: alloc::vec::Vec::new(),
        before: view::Expected { available: false, symbols: alloc::vec![] },
        after: view::Expected { available: false, symbols: alloc::vec![] },
    }
}

#[test]
fn nodes_enclose_positions_with_eof_and_missing_node_semantics() {
    for (item, at, length) in [
        (candidate(0, 8, false), 2, 8),
        (candidate(0, 8, false), 8, 8),
        (candidate(0, 0, false), 0, 0),
        (candidate(3, 0, true), 3, 8),
    ] {
        assert_eq!(nodes(&[item], at, length), Ok(()));
    }
    for (item, at) in [
        (candidate(0, 2, false), 2),
        (candidate(3, 0, false), 3),
        (candidate(u64::MAX, 2, false), 2),
        (candidate(2, 7, false), 3),
        (candidate(0, 8, false), 9),
    ] {
        assert_eq!(nodes(&[item], at, 8), Err(Error::Invalid));
    }
}

#[test]
fn node_children_stay_within_their_parent_and_source() {
    let mut item = candidate(1, 6, false);
    for (at, len, result) in [
        (2, 2, Ok(())),
        (0, 1, Err(Error::Invalid)),
        (6, 2, Err(Error::Invalid)),
        (u64::MAX, 1, Err(Error::Invalid)),
    ] {
        item.children = alloc::vec![view::Child {
            at,
            len,
            missing: false,
            kind: "child".into(),
        }];
        assert_eq!(nodes(core::slice::from_ref(&item), 3, 8), result);
    }
}

#[test]
fn ancestry_is_nested_in_innermost_first_order_including_equal_spans() {
    let inner = candidate(1, 6, false);
    let outer = candidate(0, 8, false);
    assert_eq!(nodes(&[inner.clone(), inner.clone(), outer], 3, 8), Ok(()));
    assert_eq!(nodes(&[candidate(3, 0, true), inner], 3, 8), Ok(()));
    assert_eq!(
        nodes(&[candidate(0, 5, false), candidate(2, 6, false)], 3, 8),
        Err(Error::Invalid)
    );
}
