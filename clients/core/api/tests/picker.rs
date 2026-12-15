//! Declaration contracts; these tests install no runtime providers.

use core::fmt::Debug;

use reovim_client_api::chrome::{
    keymap, pick_owner, picker, rows, theme, view_options, whichkey,
};
use reovim_kernel_interface::{Decl, Rd, Rights, Ty};
use reovim_sdk::{Decode, Encode, Typed, decode, encode, look, sgr};

fn round_trip<T: Debug + Decode + Encode + PartialEq>(value: &T) {
    assert_eq!(decode::<T>(&encode(value)).as_ref(), Ok(value));
}

fn method(
    decl: &Decl,
    name: &str,
    number: u16,
    input: &Ty,
    output: &Ty,
    right: Rights,
) {
    let found = decl.methods.iter().find(|method| method.name == name);
    let found = found.expect("declared operation");
    assert_eq!(found.number, number);
    assert_eq!(&found.input, input);
    assert_eq!(&found.output, output);
    assert_eq!(found.right, right);
}

#[test]
fn picker_keeps_source_and_item_identities_out_of_labels() {
    round_trip(&picker::Open {
        owner: Rd(40),
        source: Rd(41),
        prompt: "Files".into(),
    });
    let first = picker::Item { id: 7, text: "same".into(), doc: "file".into() };
    let second = picker::Item { id: 8, ..first.clone() };
    let items = picker::Items {
        owner: Rd(40),
        prompt: "한글".into(),
        items: vec![first, second],
    };
    round_trip(&items);
    assert_eq!(items.items[0].text, items.items[1].text);
    assert_ne!(items.items[0].id, items.items[1].id);
    method(
        &picker::decl(),
        "children",
        0,
        &picker::Open::ty(),
        &Ty::U64,
        Rights::WRITE,
    );
    method(
        &picker::decl(),
        "items",
        1,
        &picker::Items::ty(),
        &Ty::U64,
        Rights::WRITE,
    );
    method(
        &pick_owner::decl(),
        "choose",
        0,
        &pick_owner::Choice::ty(),
        &Ty::Unit,
        Rights::WRITE,
    );
    method(
        &pick_owner::decl(),
        "cancel",
        1,
        &Ty::U64,
        &Ty::Unit,
        Rights::WRITE,
    );
}

#[test]
fn live_picker_keeps_epochs_on_every_callback_and_publication() {
    round_trip(&picker::Start {
        owner: Rd(40),
        prompt: "Grep> ".into(),
        live: true,
    });
    round_trip(&picker::Replacement {
        owner: Rd(40),
        epoch: 9,
        items: vec![],
        done: true,
        valid: false,
        status: "Incomplete pattern".into(),
    });
    round_trip(&picker::Batch {
        owner: Rd(40),
        epoch: 9,
        items: vec![],
        done: false,
        status: "Searching".into(),
    });
    round_trip(&picker::Cancel { owner: Rd(40), epoch: 9 });
    round_trip(&pick_owner::Query { epoch: 9, text: "한글".into() });
    round_trip(&pick_owner::Choice { epoch: 9, id: 7 });
    let preview = picker::Preview {
        owner: Rd(40),
        epoch: 9,
        id: 7,
        text: "x".repeat(4096),
    };
    round_trip(&preview);
    assert!(reovim_kernel_interface::value::fits(
        &encode(&preview),
        &picker::Preview::ty(),
    ));
    assert!(!reovim_kernel_interface::value::fits(
        &encode(&picker::Preview { text: "x".repeat(4097), ..preview }),
        &picker::Preview::ty(),
    ));
    for (name, number, input) in [
        ("start", 2, picker::Start::ty()),
        ("append", 3, picker::Batch::ty()),
        ("cancel", 4, picker::Cancel::ty()),
        ("replace", 5, picker::Replacement::ty()),
        ("preview", 6, picker::Preview::ty()),
    ] {
        let output = if name == "start" { Ty::U64 } else { Ty::Unit };
        method(&picker::decl(), name, number, &input, &output, Rights::WRITE);
    }
    for (name, number, input) in [
        ("query", 2, pick_owner::Query::ty()),
        ("preview", 3, pick_owner::Choice::ty()),
    ] {
        method(
            &pick_owner::decl(),
            name,
            number,
            &input,
            &Ty::Unit,
            Rights::WRITE,
        );
    }
}

#[test]
fn keymap_hints_keep_the_prefix_clock_and_binding_docs() {
    let hints = keymap::Hints {
        prefix: "\\".into(),
        since: 500_000_000,
        bindings: vec![keymap::Binding {
            enabled: true,
            keys: "f".into(),
            line: "pick files".into(),
            doc: "Choose a file".into(),
        }],
    };
    round_trip(&hints);
    method(
        &keymap::decl(),
        "current",
        0,
        &Ty::Unit,
        &keymap::Hints::ty(),
        Rights::READ,
    );
    method(&whichkey::decl(), "deadline", 0, &Ty::Unit, &Ty::U64, Rights::READ);
    assert!(keymap::decl().methods.iter().all(|m| m.right == Rights::READ));
}

fn blank(mode: u8, glyph: &str) -> view_options::Blank {
    view_options::Blank { mode, glyph: glyph.into(), style: sgr::WHITESPACE }
}

#[test]
fn option_values_keep_types_and_three_blank_presentations() {
    assert_eq!(view_options::decl().ver, 6);
    let value = view_options::Values {
        number: false,
        relativenumber: false,
        wrap: false,
        break_words: false,
        align_continuations: true,
        continuation_mark: "↪".into(),
        cursorline: false,
        indentguides: true,
        paint_brackets: true,
        hide_markers: false,
        syntax: true,
        colorcolumn: vec![80, 120],
        scrolloff: 0,
        side_margin: 8,
        list: false,
        listchars: view_options::Listchars {
            space: blank(0, "·"),
            trail: blank(0, "·"),
            tab: blank(1, ">-"),
            lf: blank(2, "$"),
            crlf: blank(1, "^M"),
        },
        signcolumn: "auto".into(),
        foldlevel: 99,
        foldcolumn: 0,
        tabstop: 4,
        shiftwidth: 2,
        foldmethod: "indent".into(),
        foldignore: "#".into(),
    };
    round_trip(&value);
    assert_eq!(value.listchars.space.mode, 0);
    assert_eq!(value.listchars.tab.mode, 1);
    assert_eq!(value.listchars.lf.mode, 2);
    method(
        &view_options::decl(),
        "snapshot",
        0,
        &Ty::Unit,
        &view_options::Values::ty(),
        Rights::READ,
    );
}

#[test]
fn rows_keep_signed_motion_revision_and_source_byte_positions() {
    let request = rows::Move {
        over: Rd(41),
        head: 7,
        at: 0,
        delta: 1,
        want: vec![u64::MAX],
    };
    round_trip(&request);
    round_trip(&rows::Move { delta: -1, ..request });
    round_trip(&rows::Position { cursor: 80, top: 0, want: 0 });
    method(
        &rows::decl(),
        "advance",
        0,
        &rows::Move::ty(),
        &rows::Position::ty(),
        Rights::READ,
    );
}

#[test]
fn theme_styles_are_look_bits_and_capture_names_are_data() {
    let value = theme::Theme {
        name: "alternate".into(),
        meanings: vec![theme::Entry {
            name: "selection".into(),
            style: look::INVERSE,
        }],
        captures: vec![theme::Entry {
            name: "keyword.function".into(),
            style: look::BOLD | look::fg(look::rgb(12, 34, 56)),
        }],
    };
    round_trip(&value);
    assert_ne!(value.meanings[0].style, sgr::SELECTION);
    method(
        &theme::decl(),
        "set",
        0,
        &theme::Theme::ty(),
        &Ty::Unit,
        Rights::WRITE,
    );
    method(
        &theme::decl(),
        "current",
        1,
        &Ty::Unit,
        &theme::Theme::ty(),
        Rights::READ,
    );
}

#[test]
fn declared_bounds_reject_oversized_candidate_labels() {
    let value =
        picker::Item { id: 1, text: "x".repeat(1025), doc: String::new() };
    assert!(!reovim_kernel_interface::value::fits(
        &encode(&value),
        &picker::Item::ty(),
    ));
    let accepted = picker::Item { text: "x".repeat(1024), ..value };
    assert!(reovim_kernel_interface::value::fits(
        &encode(&accepted),
        &picker::Item::ty(),
    ));
    let Ty::Record(_, fields) = picker::Items::ty() else {
        panic!("items record");
    };
    let items = fields.iter().find(|f| f.name == "items").unwrap();
    assert_eq!(items.ty, Ty::Sequence(16384, Box::new(picker::Item::ty())));
}

#[test]
fn committed_picker_renderings_match() {
    for (actual, rendered) in [
        (include_str!("../client.picker.fipe"), picker::text("client")),
        (include_str!("../client.pick_owner.fipe"), pick_owner::text("client")),
        (include_str!("../client.keymap.fipe"), keymap::text("client")),
        (include_str!("../client.whichkey.fipe"), whichkey::text("client")),
        (
            include_str!("../client.view_options.fipe"),
            view_options::text("client"),
        ),
        (include_str!("../client.rows.fipe"), rows::text("client")),
        (include_str!("../client.theme.fipe"), theme::text("client")),
    ] {
        assert_eq!(actual, rendered);
    }
}
