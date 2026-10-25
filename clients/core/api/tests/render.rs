//! Committed host declarations track the public APIs.

use reovim_client_api::looks::{self, Look, Range, Virtual};
use reovim_kernel_interface::{Rights, Ty};
use reovim_sdk::{Typed, decode, encode};

#[test]
fn virtual_rows_keep_anchor_order_text_and_meaning() {
    let rows = vec![
        Virtual { at: 8, priority: 2, text: "2".into(), style: 4 },
        Virtual { at: 8, priority: 2, text: "한글\tvalue".into(), style: 5 },
    ];
    assert_eq!(decode::<Vec<Virtual>>(&encode(&rows)), Ok(rows));

    let decl = looks::decl();
    assert_eq!(decl.ver, 2);
    let runs = &decl.methods[0];
    assert_eq!(runs.number, 0);
    assert_eq!(runs.name, "runs");
    assert_eq!(runs.input, Range::ty());
    assert_eq!(runs.output, Ty::Sequence(4096, Box::new(Look::ty())));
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
