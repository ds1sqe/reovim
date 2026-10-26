//! Public fold snapshot values and READ method fences.

use reovim_client_api::folds::{self, Closed, Fold, Query, Revision};
use reovim_kernel_interface::{Rd, Rights, Ty};
use reovim_sdk::{Typed, decode, encode};

#[test]
fn snapshot_preserves_window_revision_and_nested_intervals() {
    let revision = Revision { over: Rd(20), head: 7, generation: 3 };
    assert_eq!(decode::<Revision>(&encode(&revision)), Ok(revision.clone()));
    let query = Query {
        over: revision.over,
        head: revision.head,
        generation: revision.generation,
        from: 8,
        to: 16,
    };
    assert_eq!(decode::<Query>(&encode(&query)), Ok(query));
    let closed = vec![
        Closed { from: 0, to: 24, line: 0, lines: 4 },
        Closed { from: 6, to: 18, line: 1, lines: 2 },
    ];
    assert_eq!(decode::<Vec<Closed>>(&encode(&closed)), Ok(closed.clone()));
    assert!(closed[0].from < closed[1].from);
    assert!(closed[0].to > closed[1].to);
    assert!(closed.iter().all(|fold| fold.lines >= 2));
}

#[test]
fn folds_are_read_snapshots_with_a_bootstrap_revision() {
    let decl = folds::decl();
    assert_eq!(decl.ver, 1);
    let revision = &decl.methods[0];
    assert_eq!(revision.number, 0);
    assert_eq!(revision.name, "revision");
    assert_eq!(revision.input, Ty::Unit);
    assert_eq!(revision.output, Revision::ty());
    assert_eq!(revision.right, Rights::READ);
    let closed = &decl.methods[1];
    assert_eq!(closed.number, 1);
    assert_eq!(closed.name, "closed");
    assert_eq!(closed.input, Query::ty());
    assert_eq!(closed.output, Ty::Sequence(4096, Box::new(Closed::ty())));
    assert_eq!(closed.right, Rights::READ);
    let candidates = &decl.methods[2];
    assert_eq!(candidates.name, "candidates");
    assert_eq!(candidates.right, Rights::READ);
    assert_eq!(candidates.input, Query::ty());
    assert_eq!(candidates.output, Ty::Sequence(4096, Box::new(Fold::ty())));
    let fold = Fold {
        range: Closed { from: 0, to: 8, line: 0, lines: 2 },
        level: 3,
        closed: false,
    };
    assert_eq!(decode::<Fold>(&encode(&fold)), Ok(fold));
}
