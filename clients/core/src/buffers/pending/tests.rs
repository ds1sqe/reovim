use super::{Draft, checked, composed, text};
use alloc::{rc::Rc, vec};
use reovim_kernel_interface::{Error, Handle, Rd};
use reovim_text_api::{history, pages};

fn projected() -> Draft {
    Draft {
        over: Rd(1),
        h: Handle(1),
        source: None,
        bytes: Rc::new(b"aaa\nbbb\n".to_vec()),
        generation: 7,
        byte_source: false,
        paging: Some(super::super::paging::Paging {
            shape: pages::Shape {
                generation: 3,
                length: 400,
                rows: 100,
                stride: 4,
            },
            first: 50,
        }),
        inherited: None,
        anchor: None,
        tree: Some(history::Tree { nodes: vec![], head: 1, published: 1 }),
        #[cfg(feature = "test-counters")]
        tree_copies: core::cell::Cell::new(0),
        pending: vec![text::Edit {
            at: 200,
            len: 0,
            text: "aaa\nbbb\n".into(),
        }],
        working: None,
        flush: None,
        queued: alloc::collections::VecDeque::new(),
        freeze: super::super::Freeze::Idle,
        flush_error: None,
        flush_notice: None,
        command: None,
        raw: false,
        stale: None,
        automatic_eol: None,
        readback: true,
        corrections: None,
        syntax: None,
    }
}

#[test]
fn pending_validation_maps_global_bytes_and_compaction_preserves_fixed_rows() {
    let draft = projected();
    let edit = text::Edit { at: 204, len: 1, text: "X".into() };
    assert_eq!(checked(&draft, 7, &edit).unwrap(), b"aaa\nXbb\n");
    assert_eq!(composed(&draft, &edit).unwrap().unwrap(), "aaa\nXbb\n");
    let damage = text::Edit { at: 203, len: 1, text: "!".into() };
    assert_eq!(checked(&draft, 7, &damage), Err(Error::Invalid));
    let growth = text::Edit { at: 204, len: 0, text: "(".into() };
    assert_eq!(checked(&draft, 7, &growth), Err(Error::Invalid));
    assert_eq!(draft.bytes.as_slice(), b"aaa\nbbb\n");
    assert_eq!(draft.pending[0].text, "aaa\nbbb\n");
    assert_eq!(draft.generation, 7);
}

#[test]
fn pending_composition_refuses_byte_only_source_and_stale_generation() {
    let mut draft = projected();
    let edit = text::Edit { at: 204, len: 1, text: "X".into() };
    assert_eq!(checked(&draft, 6, &edit), Err(Error::Stale));
    draft.byte_source = true;
    assert_eq!(checked(&draft, 7, &edit), Err(Error::Denied));
    assert_eq!(draft.bytes.as_slice(), b"aaa\nbbb\n");
    assert_eq!(draft.pending[0].text, "aaa\nbbb\n");
}
