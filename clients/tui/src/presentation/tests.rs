use super::*;
use reovim_client::dev::{self, Clip};
use reovim_client_api::window::Span;
use reovim_rig::{Rig, Seen, Stub};

#[test]
fn multiline_style_stops_before_the_glyph_end_cell_and_padding() {
    let rig = Rig::new("span-line-end");
    rig.file("note", b"abc\ndef\n");
    let host = rig.host();
    let table: dev::Table = alloc::boxed::Box::new(|_| {
        Some(("stub".into(), Stub::booted(&Seen::default(), "")))
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some("note"), None, "")
        .unwrap();
    let mut tui = Tui::open(host, dev).unwrap();
    tui.frame(12, 5).unwrap();
    let draw = |tui: &mut Tui, spans| {
        tui.pane.shown.as_mut().unwrap().spans = spans;
        tui.laid_out(12, 5, true).unwrap()
    };
    for list in [false, true] {
        tui.pane.options.values.list = list;
        let plain = draw(&mut tui, Vec::new());
        let colour = Span { from: 0, to: 7, style: sgr::BLUE };
        let styled = draw(&mut tui, alloc::vec![colour.clone()]);
        let text = if list { "abc$" } else { "abc" };
        assert_eq!(styled.lines[0], text);
        let padded = |frame: &Frame| {
            crate::composition::pane_line(text, &frame.runs[0], 12, 0)
        };
        let mut expected = padded(&plain);
        expected.runs.insert(
            0,
            display::Run { from: 0, to: 3, style: sgr::look(sgr::BLUE) },
        );
        assert_eq!(padded(&styled), expected);
        for style in [sgr::MATCH, sgr::SELECTION] {
            let mark = Span { from: 3, to: 4, style };
            let marked = draw(&mut tui, alloc::vec![mark.clone()]);
            let both = draw(&mut tui, alloc::vec![mark, colour.clone()]);
            assert_ne!(padded(&marked), padded(&plain));
            assert_eq!(both.runs[0][1..], marked.runs[0]);
        }
    }
}
