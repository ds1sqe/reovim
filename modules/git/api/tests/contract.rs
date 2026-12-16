//! Public declarations render, load and preserve byte identities.

use reovim_git_api::{git_memory, git_open, repository, result};
use reovim_sdk::{decode, dynamic, encode};

#[test]
fn renderings_load_and_check_buffer_hunk_calls() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .commands(include_str!("../../../../sdk/rust/resources.fipe"))
        .unwrap();
    for (name, committed, rendered) in [
        (
            "git.git_open",
            include_str!("../git.git_open.fipe"),
            git_open::text("git"),
        ),
        (
            "git.git_memory",
            include_str!("../git.git_memory.fipe"),
            git_memory::text("git"),
        ),
        (
            "git.repository",
            include_str!("../git.repository.fipe"),
            repository::text("git"),
        ),
        ("git.result", include_str!("../git.result.fipe"), result::text("git")),
    ] {
        assert_eq!(committed, rendered);
        declarations.module(name, committed).unwrap();
    }
    let mut session = fipe::session::Session::new(declarations);
    for call in [
        "use git.git_memory",
        "usage = path => git.git_memory.at path",
        "use git.repository",
        concat!(
            "capture = h p b e => git.repository.hunks h ",
            "-path p -buffer b -expected e",
        ),
        "stage = h r i => git.repository.stage h -result r -id i",
        "reset = h r i => git.repository.reset h -result r -id i",
        "checkout = h b => git.repository.checkout h -branch b",
        "commit_show = h a b => git.repository.show h -algorithm a -bytes b",
        "use git.result",
        "blocked = h f c => git.result.blocked h -first f -count c",
        "show_page = h a l => git.result.show h -at a -len l",
    ] {
        let fipe::embed::Outcome::Done(report) = session.line(call) else {
            panic!("Git declarations requested a filesystem module");
        };
        assert!(report.diagnostics.is_empty(), "{report:?}");
        assert!(report.accepted.is_some());
    }
}

#[test]
fn raw_paths_and_source_guards_survive_wire_roundtrip() {
    let file = repository::File {
        path: vec![b'a', b'/', 255],
        buffer: reovim_kernel_interface::Rd(42),
        expected: 9,
    };
    assert_eq!(decode::<repository::File>(&encode(&file)).unwrap(), file);
    let hunk =
        repository::Hunk { result: reovim_kernel_interface::Rd(73), id: 5 };
    assert_eq!(decode::<repository::Hunk>(&encode(&hunk)).unwrap(), hunk);
}

#[test]
fn deletion_anchor_and_raw_hash_identity_survive() {
    let hunk = result::Hunk {
        id: 7,
        index_line: 0,
        index_lines: 2,
        buffer_line: 0,
        buffer_lines: 0,
        index_at: 0,
        index_len: 5,
        buffer_at: 0,
        buffer_len: 0,
    };
    assert_eq!(decode::<result::Hunk>(&encode(&hunk)).unwrap(), hunk);
    let head = result::Head {
        reference: vec![b'r', 255],
        commit: result::Oid { algorithm: 2, bytes: vec![255; 32] },
    };
    assert_eq!(decode::<result::Head>(&encode(&head)).unwrap(), head);
}

#[test]
fn wire_rejects_oversized_path_and_page() {
    let file = repository::File {
        path: vec![b'x'; 4097],
        buffer: reovim_kernel_interface::Rd(42),
        expected: 9,
    };
    let method = &repository::decl().methods[1];
    assert!(dynamic::decode(&method.input, &encode(&file)).is_err());
    let page = result::Hunks {
        total: 257,
        items: vec![
            result::Hunk {
                id: 1,
                index_line: 0,
                index_lines: 0,
                buffer_line: 0,
                buffer_lines: 1,
                index_at: 0,
                index_len: 0,
                buffer_at: 0,
                buffer_len: 1,
            };
            257
        ],
    };
    let output = &result::decl().methods[4].output;
    assert!(dynamic::decode(output, &encode(&page)).is_err());
}
