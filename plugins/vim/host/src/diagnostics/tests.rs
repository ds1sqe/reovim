use super::*;

fn snapshot() -> diagnostics::Snapshot {
    let record = |from| diagnostics::Diagnostic {
        source: "test".into(),
        from,
        to: from + 1,
        code: alloc::vec![],
        severity: 1,
        message: "error".into(),
        related: alloc::vec![],
    };
    diagnostics::Snapshot {
        version: 2,
        records: alloc::vec![record(3), record(8)],
    }
}

#[test]
fn next_and_previous_skip_current_start_and_wrap() {
    let snapshot = snapshot();
    assert_eq!(target(&snapshot, 0, false), Some(3));
    assert_eq!(target(&snapshot, 3, false), Some(8));
    assert_eq!(target(&snapshot, 8, false), Some(3));
    assert_eq!(target(&snapshot, 3, true), Some(8));
    assert_eq!(target(&snapshot, 8, true), Some(3));
    assert_eq!(
        target(
            &diagnostics::Snapshot { version: 2, records: alloc::vec![] },
            0,
            false
        ),
        None
    );
}
