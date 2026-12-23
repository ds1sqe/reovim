use super::{Draft, corrected, history, readback, text};
use alloc::vec;
use reovim_kernel_interface::{Error, Handle, Rd};

fn tree(head: u64) -> history::Tree {
    history::Tree {
        nodes: (1..=head)
            .map(|id| history::Node {
                id,
                parent: id - 1,
                label: "replace".into(),
            })
            .collect(),
        head,
        published: 1,
    }
}

fn draft() -> Draft {
    Draft {
        flush: None,
        queued: alloc::collections::VecDeque::new(),
        freeze: super::super::Freeze::Idle,
        flush_error: None,
        refused: None,
        flush_notice: None,
        command: None,
        over: Rd(1),
        h: Handle(1),
        source: None,
        bytes: Rc::new("aλz\n".as_bytes().to_vec()),
        utf8: core::cell::RefCell::default(),
        generation: 7,
        byte_source: false,
        paging: None,
        inherited: None,
        whose: crate::buffers::Whose::Unknown,
        anchor: None,
        tree: Some(tree(1)),
        #[cfg(feature = "test-counters")]
        tree_copies: core::cell::Cell::new(0),
        working: None,
        pending: vec![text::Edit { at: 0, len: 1, text: "a".into() }],
        stale: None,
        automatic_eol: None,
        readback: true,
        raw: false,
        edits: reovim_text_api::seen::hash(),
        corrections: None,
        syntax: None,
    }
}

#[test]
fn malformed_later_patch_cannot_partially_install_corrections() {
    let mut draft = draft();
    let before = draft.bytes.clone();
    let pending = draft.pending.clone();
    let change = readback::Changed {
        revision: 2,
        length: before.len() as u64,
        edits: vec![
            readback::Patch { at: 0, text: "A".into() },
            readback::Patch { at: 2, text: "X".into() },
        ],
    };
    assert_eq!(corrected(&mut draft, 7, tree(2), change), Err(Error::Invalid));
    assert_eq!(draft.bytes, before);
    assert_eq!(draft.pending, pending);
    assert_eq!(draft.generation, 7);
    assert_eq!(draft.tree.as_ref().unwrap().head, 1);
}

#[test]
fn moved_tokens_and_aggregate_pressure_keep_the_candidate() {
    let mut draft = draft();
    let change = readback::Changed {
        revision: 2,
        length: draft.bytes.len() as u64,
        edits: vec![readback::Patch { at: 0, text: "A".into() }],
    };
    assert_eq!(
        corrected(&mut draft, 8, tree(2), change.clone()),
        Err(Error::Stale)
    );
    assert_eq!(corrected(&mut draft, 7, tree(3), change), Err(Error::Stale));
    assert_eq!(draft.bytes.as_slice(), "aλz\n".as_bytes());
    draft.bytes = Rc::new(vec![b'a'; 65_537]);
    let change = readback::Changed {
        revision: 2,
        length: 65_537,
        edits: vec![
            readback::Patch { at: 0, text: "A".repeat(32_768) },
            readback::Patch { at: 32_768, text: "B".repeat(32_769) },
        ],
    };
    assert_eq!(corrected(&mut draft, 7, tree(2), change), Err(Error::NoSpace));
    assert_eq!(draft.bytes.as_slice(), vec![b'a'; 65_537]);
    assert_eq!(draft.generation, 7);
}
use alloc::rc::Rc;

#[test]
fn paged_corrections_keep_global_offsets_and_refuse_row_damage() {
    use super::super::paging::Paging;
    use reovim_text_api::pages;
    let mut draft = draft();
    draft.bytes = Rc::new(b"aaa\nbbb\n".to_vec());
    draft.paging = Some(Paging {
        shape: pages::Shape {
            generation: 41,
            length: 400,
            rows: 100,
            stride: 4,
        },
        first: 50,
    });
    let change = readback::Changed {
        revision: 2,
        length: 400,
        edits: vec![readback::Patch { at: 204, text: "XYZ\n".into() }],
    };
    assert_eq!(corrected(&mut draft, 7, tree(2), change), Ok(true));
    assert_eq!(draft.bytes.as_slice(), b"aaa\nXYZ\n");
    assert_eq!(draft.corrections.as_ref().unwrap().1.edits[0].at, 204);
    let before = draft.bytes.clone();
    let damage = readback::Changed {
        revision: 3,
        length: 400,
        edits: vec![readback::Patch { at: 203, text: "!".into() }],
    };
    assert_eq!(corrected(&mut draft, 8, tree(3), damage), Err(Error::Invalid));
    assert_eq!(draft.bytes, before);
    assert_eq!(draft.tree.as_ref().unwrap().head, 2);
}

#[test]
fn refresh_invalidates_pages_when_only_distant_content_changed() {
    use super::super::paging::Paging;
    use reovim_text_api::pages;
    let mut draft = draft();
    let held = Paging {
        shape: pages::Shape {
            generation: 41,
            length: 400,
            rows: 100,
            stride: 4,
        },
        first: 50,
    };
    draft.paging = Some(held.clone());
    let mut changed = held;
    changed.shape.generation = 80;
    let unchanged_window = draft.bytes.as_ref().clone();
    draft.refreshed(unchanged_window.clone(), Some(changed.clone())).unwrap();
    assert_eq!(draft.generation, 8);
    draft.refreshed(unchanged_window, Some(changed)).unwrap();
    assert_eq!(draft.generation, 8);
}
