//! Window declarations describe Client contracts, not runtime support.

use reovim_client_api::{NONE, open, windows::*};
use reovim_kernel_interface::{Rd, Rights, Ty};
use reovim_sdk::{Typed, decode, encode};

#[test]
fn split_keeps_buffer_identity_separate_from_window_identity() {
    let split = windows::Split {
        window: Rd(10),
        ask: open::Ask {
            target: Rd(20),
            plugin: "vim".into(),
            name: "shared.md".into(),
            line: 0,
            locator: String::new(),
        },
        axis: 1,
        before: false,
        size: 0,
    };
    assert_eq!(decode::<windows::Split>(&encode(&split)), Ok(split));
    let decl = windows::decl();
    let split = &decl.methods[0];
    assert_eq!(split.name, "split");
    assert_eq!(split.input, windows::Split::ty());
    assert_eq!(split.output, Ty::Rd);
    assert_eq!(split.right, Rights::WRITE);
}

#[test]
fn stamped_branch_share_is_an_appended_write_operation() {
    let request =
        windows::Share { revision: 7, node: Rd(10), share: 37, total: 79 };
    assert_eq!(decode::<windows::Share>(&encode(&request)), Ok(request));
    let declaration = windows::decl();
    let method = &declaration.methods[17];
    assert_eq!(method.number, 17);
    assert_eq!(method.name, "share");
    assert_eq!(method.right, Rights::WRITE);
    assert_eq!(method.input, windows::Share::ty());
}

#[test]
fn floating_keyboard_and_pointer_eligibility_are_independent() {
    let floating = windows::Float {
        window: Rd(10),
        anchor: Rd(11),
        at: 1,
        corner: 2,
        row: -1,
        col: 2,
        width: 30,
        height: 8,
        z: 50,
        focusable: false,
        mouse: true,
    };
    assert_eq!(decode::<windows::Float>(&encode(&floating)), Ok(floating));
    for direction in ["previous", "recent"] {
        let focus =
            windows::Focus { window: NONE, direction: direction.into() };
        assert_eq!(decode::<windows::Focus>(&encode(&focus)), Ok(focus));
    }
}

#[test]
fn pointer_projection_retains_revision_and_signed_region_cells() {
    let event = pointer::Event {
        seq: 9,
        when: 123,
        source: Rd(2),
        window: Rd(10),
        mapping: 40,
        row: -1,
        col: 4,
        action: 3,
        button: 0,
        modifiers: 2,
        dy: -3,
        dx: 0,
        host_momentum: true,
    };
    assert_eq!(decode::<pointer::Event>(&encode(&event)), Ok(event));
    let hit = pointer_rows::Hit {
        stamp: pointer_rows::Stamp { over: Rd(20), head: 7, mapping: 40 },
        row: 3,
        col: 5,
    };
    assert_eq!(decode::<pointer_rows::Hit>(&encode(&hit)), Ok(hit));
    let decl = pointer_rows::decl();
    for method in &decl.methods {
        let right =
            if method.name == "pan" { Rights::WRITE } else { Rights::READ };
        assert_eq!(method.right, right, "{}", method.name);
    }
    assert_eq!(decl.methods[6].name, "pan");
    assert_eq!(decl.methods[6].input, pointer_rows::Pan::ty());
    assert_eq!(decl.methods[7].name, "painted");
    assert_eq!(decl.methods[7].output, pointer_rows::Metrics::ty());
    assert_eq!(
        decl.methods[0].output,
        reovim_client_api::chrome::rows::Position::ty()
    );
    assert_eq!(decl.methods[3].output, pointer_rows::Metrics::ty());
    assert_eq!(decl.methods[4].name, "fold");
    assert_eq!(decl.methods[4].right, Rights::READ);
    assert_eq!(decl.methods[4].output, reovim_client_api::folds::Closed::ty());
}

#[test]
fn layout_and_tab_resources_preserve_identity_across_order_changes() {
    let branch = windows::Node {
        revision: 3,
        axis: 1,
        window: NONE,
        first: Rd(50),
        second: Rd(51),
        share: 1,
        total: 2,
    };
    assert_eq!(decode::<windows::Node>(&encode(&branch)), Ok(branch));
    let tab =
        tabs::Tab { revision: 3, root: Rd(49), focused: Rd(10), zoomed: NONE };
    assert_eq!(decode::<tabs::Tab>(&encode(&tab)), Ok(tab));
    assert_eq!(tabs::decl().methods[0].output, Ty::Rd);
    assert_eq!(tabs::decl().methods[3].right, Rights::READ);
    let moved = &tabs::decl().methods[4];
    assert_eq!(moved.name, "move");
    assert_eq!(moved.number, 4);
    assert_eq!(moved.input, tabs::Move::ty());
    assert_eq!(moved.right, Rights::WRITE);
    assert_eq!(tabs::decl().methods[5].name, "only");
}

#[test]
fn canvas_and_kinetic_have_explicit_read_and_mutation_doors() {
    let canvas = canvas::decl();
    assert_eq!(canvas.methods[0].input, Ty::Rd);
    assert_eq!(canvas.methods[0].right, Rights::WRITE);
    assert_eq!(canvas.methods[1].output, Ty::Rd);
    assert_eq!(canvas.methods[1].right, Rights::READ);
    let scrolling = scrolling::decl();
    assert_eq!(scrolling.methods[0].input, Ty::Bool);
    assert_eq!(scrolling.methods[0].right, Rights::WRITE);
    assert_eq!(scrolling.methods[1].output, Ty::Bool);
    assert_eq!(scrolling.methods[1].right, Rights::READ);
}

#[test]
fn committed_window_declarations_render() {
    for (committed, rendered) in [
        (
            include_str!("../client.command_line.fipe"),
            command_line::text("client"),
        ),
        (
            include_str!("../client.directory.fipe"),
            reovim_client_api::directory::text("client"),
        ),
        (include_str!("../client.windows.fipe"), windows::text("client")),
        (
            include_str!("../client.window_owner.fipe"),
            window_owner::text("client"),
        ),
        (include_str!("../client.geometry.fipe"), geometry::text("client")),
        (
            include_str!("../client.window_looks.fipe"),
            window_looks::text("client"),
        ),
        (include_str!("../client.tabs.fipe"), tabs::text("client")),
        (include_str!("../client.pointer.fipe"), pointer::text("client")),
        (
            include_str!("../client.pointer_rows.fipe"),
            pointer_rows::text("client"),
        ),
        (include_str!("../client.canvas.fipe"), canvas::text("client")),
        (include_str!("../client.scrolling.fipe"), scrolling::text("client")),
    ] {
        assert_eq!(committed, rendered);
    }
}

#[test]
fn composition_and_geometry_have_distinct_mutation_rights() {
    let owner = window_owner::decl();
    for method in owner.methods.iter().take(4) {
        assert_eq!(method.right, Rights::WRITE);
    }
    assert_eq!(owner.methods[0].input, window_owner::Attach::ty());
    assert_eq!(owner.methods[0].output, Ty::Rd);
    assert_eq!(owner.methods[3].name, "show");
    assert_eq!(owner.methods[4].name, "check_detach");
    assert_eq!(owner.methods[4].number, 4);
    assert_eq!(owner.methods[4].right, Rights::READ);
    for method in &geometry::decl().methods {
        assert_eq!(method.right, Rights::READ);
    }
    let manager = windows::decl();
    assert_eq!(manager.methods[12].name, "fit");
    assert_eq!(manager.methods[13].name, "only");
    assert_eq!(manager.methods[14].name, "geometry");
    let layout = &manager.methods[23];
    assert_eq!(layout.name, "layout");
    assert_eq!(layout.right, Rights::READ);
    assert_eq!(layout.output, windows::Layout::ty());
}

#[test]
fn attachment_query_is_read_only_and_keeps_current_slot() {
    let declaration = windows::decl();
    assert_eq!(declaration.methods[9].name, "current");
    assert_eq!(declaration.methods[9].number, 9);
    assert_eq!(declaration.methods[15].name, "attachment");
    assert_eq!(declaration.methods[15].number, 15);
    assert_eq!(declaration.methods[15].right, Rights::READ);
    assert_eq!(declaration.methods[15].output, Ty::Rd);
}

#[test]
fn placement_and_decoration_keep_read_and_write_authority_explicit() {
    assert_eq!(windows::decl().ver, 7);
    assert_eq!(geometry::decl().ver, 2);
    let placement = &windows::decl().methods[16];
    assert_eq!(placement.name, "placement");
    assert_eq!(placement.number, 16);
    assert_eq!(placement.right, Rights::READ);
    assert_eq!(placement.output, windows::Placement::ty());
    let looks = window_looks::decl();
    assert_eq!(looks.methods[0].right, Rights::WRITE);
    assert_eq!(looks.methods[1].right, Rights::READ);
    let value = window_looks::Decoration {
        border: "┌─┐│┘─└│".chars().map(|c| c.to_string()).collect(),
        title: "Title".into(),
        look: 0,
    };
    assert_eq!(decode::<window_looks::Decoration>(&encode(&value)), Ok(value));
}

#[test]
fn window_facts_keep_generation_source_segments_and_read_authority() {
    let facts = windows::Facts {
        over: Rd(7),
        generation: 9,
        cursor: 5,
        line: 1,
        focused: true,
        indentguides: true,
        tabstop: 4,
        shiftwidth: 2,
        top: 4,
        segments: vec![windows::Segment { from: 4, to: 12, line: 1 }],
    };
    assert_eq!(decode::<windows::Facts>(&encode(&facts)), Ok(facts));
    let method = &windows::decl().methods[18];
    assert_eq!(method.name, "facts");
    assert_eq!(method.right, Rights::READ);
    assert_eq!(method.output, windows::Facts::ty());
    assert_eq!(pointer_rows::decl().methods[5].output, windows::Facts::ty());
}
