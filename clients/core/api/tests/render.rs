//! Committed host declarations track the public APIs.

use reovim_client_api::looks::{self, Range, Runs, Virtual};
use reovim_kernel_interface::{Rights, Ty};
use reovim_sdk::{Typed, decode, encode};

#[test]
fn virtual_rows_keep_anchor_order_text_and_meaning() {
    let rows = vec![
        Virtual {
            column: 0,
            until: 0,
            placement: Virtual::BELOW,
            at: 8,
            priority: 2,
            text: "2".into(),
            style: 4,
        },
        Virtual {
            column: 0,
            until: 0,
            placement: Virtual::BELOW,
            at: 8,
            priority: 2,
            text: "한글\tvalue".into(),
            style: 5,
        },
    ];
    assert_eq!(decode::<Vec<Virtual>>(&encode(&rows)), Ok(rows));

    for placement in
        [Virtual::BELOW, Virtual::COL, Virtual::EOL, Virtual::ABOVE]
    {
        let item = Virtual {
            column: 0,
            until: 0,
            at: 8,
            placement,
            priority: 2,
            text: "한글\tvalue".into(),
            style: 5,
        };
        assert_eq!(decode::<Virtual>(&encode(&item)), Ok(item));
    }

    let decl = looks::decl();
    assert_eq!(decl.ver, 7);
    let runs = &decl.methods[0];
    assert_eq!(runs.number, 0);
    assert_eq!(runs.name, "runs");
    assert_eq!(runs.input, Range::ty());
    assert_eq!(runs.output, Runs::ty());
    let lines = &decl.methods[1];
    assert_eq!(lines.number, 1);
    assert_eq!(lines.name, "lines");
    assert_eq!(lines.input, Range::ty());
    assert_eq!(lines.output, Ty::Sequence(4096, Box::new(Virtual::ty())));
    assert_eq!(lines.right, Rights::READ);
}

#[test]
fn committed_renderings_match() {
    assert_eq!(
        include_str!("../client.folds.fipe"),
        reovim_client_api::folds::text("client"),
    );
    assert_eq!(
        include_str!("../client.clipboard.fipe"),
        reovim_client_api::clipboard::text("client"),
    );
    assert_eq!(
        include_str!("../client.execution.fipe"),
        reovim_client_api::execution::text("client"),
    );
    assert_eq!(
        include_str!("../client.analysis.fipe"),
        reovim_client_api::analysis::text("client")
    );
    assert_eq!(
        include_str!("../client.jobs.fipe"),
        reovim_client_api::jobs::text("client")
    );
    assert_eq!(
        include_str!("../client.job.fipe"),
        reovim_client_api::job::text("client")
    );
    assert_eq!(
        include_str!("../client.saving.fipe"),
        reovim_client_api::saving::text("client")
    );
    assert_eq!(
        include_str!("../client.pairs.fipe"),
        reovim_client_api::pairs::text("client")
    );
    assert_eq!(
        include_str!("../client.exec.fipe"),
        reovim_client_api::exec::text("client"),
    );
    assert_eq!(
        include_str!("../client.notebook.fipe"),
        reovim_client_api::notebook::text("client"),
    );
    assert_eq!(
        include_str!("../client.keyboard.fipe"),
        reovim_client_api::keyboard::text("client"),
    );
    assert_eq!(
        include_str!("../client.keyboard_consumer.fipe"),
        reovim_client_api::keyboard_consumer::text("client"),
    );
    assert_eq!(
        include_str!("../client.window.fipe"),
        reovim_client_api::window::text("client"),
    );
    assert_eq!(
        include_str!("../client.display.fipe"),
        reovim_client_api::display::text("client"),
    );
    assert_eq!(
        include_str!("../client.looks.fipe"),
        reovim_client_api::looks::text("client"),
    );
    assert_eq!(
        include_str!("../client.open.fipe"),
        reovim_client_api::open::text("client"),
    );
    assert_eq!(
        include_str!("../client.buffers.fipe"),
        reovim_client_api::buffers::text("client"),
    );
    assert_eq!(
        include_str!("../client.draft.fipe"),
        reovim_client_api::draft::text("client"),
    );
    assert_eq!(
        include_str!("../client.resolver.fipe"),
        reovim_client_api::resolver::text("client"),
    );
}

#[test]
fn diagnostics_preserve_optional_codes_and_snapshot_version() {
    use reovim_client_api::diagnostics::{self, Diagnostic, Related, Snapshot};

    let absent = Diagnostic {
        source: "fipe".into(),
        from: 3,
        to: 6,
        code: vec![],
        severity: 1,
        message: "expected U64, found String".into(),
        related: vec![Related {
            source: "file:///project/types.fipe".into(),
            from: 0,
            to: 3,
            message: "type declared here".into(),
        }],
    };
    let present = Diagnostic {
        source: "rust-analyzer".into(),
        code: vec!["E0308".into()],
        ..absent.clone()
    };
    let snapshot = Snapshot { version: 7, records: vec![absent, present] };
    let encoded = encode(&snapshot);
    assert!(reovim_kernel_interface::value::fits(&encoded, &Snapshot::ty()));
    assert_eq!(decode::<Snapshot>(&encoded), Ok(snapshot.clone()));
    let mut invalid = snapshot;
    invalid.records[0].code = vec!["E1".into(), "E2".into()];
    assert!(!reovim_kernel_interface::value::fits(
        &encode(&invalid),
        &Snapshot::ty(),
    ));
    let decl = diagnostics::decl();
    decl.check().unwrap();
    let method = decl.method(0).unwrap();
    assert_eq!(method.name, "snapshot");
    assert_eq!(method.right, Rights::READ);
    assert_eq!(method.output, Snapshot::ty());
    assert_eq!(
        include_str!("../client.diagnostics.fipe"),
        diagnostics::text("client"),
    );
}

#[test]
fn signs_keep_source_line_glyph_meaning_and_priority() {
    let sign = looks::Sign {
        until: 0,
        line: 0,
        glyph: "_".into(),
        look: 7,
        priority: 9,
    };
    assert_eq!(decode::<looks::Sign>(&encode(&sign)), Ok(sign));
    let method = &looks::decl().methods[2];
    assert_eq!(method.name, "signs");
    assert_eq!(method.right, Rights::READ);
}

#[test]
fn timed_looks_keep_deadlines_and_requesting_window_identity() {
    let run = looks::Look {
        from: 1,
        to: 4,
        style: reovim_sdk::sgr::INCSEARCH,
        priority: 200,
        until: 150_000_001,
    };
    assert_eq!(decode::<looks::Look>(&encode(&run)), Ok(run));
    let sign = looks::Sign {
        line: 0,
        glyph: "+".into(),
        look: 4,
        priority: 10,
        until: 45,
    };
    assert_eq!(decode::<looks::Sign>(&encode(&sign)), Ok(sign));
    let line = Virtual {
        column: 0,
        at: 1,
        placement: Virtual::COL,
        priority: 10,
        text: "hint".into(),
        style: 4,
        until: 45,
    };
    assert_eq!(decode::<Virtual>(&encode(&line)), Ok(line));
    let query = looks::Range {
        from: 0,
        to: 4,
        window: reovim_kernel_interface::Rd(42),
    };
    assert_eq!(decode::<looks::Range>(&encode(&query)), Ok(query));
}

#[test]
fn git_presentation_rendering_and_actions_stay_public() {
    assert_eq!(
        include_str!("../client.git.fipe"),
        reovim_client_api::git::text("client")
    );
    let methods = reovim_client_api::git::decl().methods;
    assert_eq!(methods[0].right, Rights::READ);
    assert_eq!(methods[1].right, Rights::WRITE);
    assert_eq!(methods[2].right, Rights::WRITE);
    assert_eq!(methods[3].right, Rights::WRITE);
}

#[test]
fn draft_union_retains_refresh_and_pending_composition_methods() {
    let decl = reovim_client_api::draft::decl();
    assert_eq!(decl.ver, 4);
    assert_eq!(
        (decl.methods[4].number, decl.methods[4].name.as_str()),
        (4, "refresh")
    );
    assert_eq!(
        (decl.methods[5].number, decl.methods[5].name.as_str()),
        (5, "replace_pending")
    );
}
