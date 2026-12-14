use super::*;
use reovim_client::dev::{self, Clip};
use reovim_client_api::window::Span;
use reovim_rig::{Rig, Seen, Stub};

fn span_view(rig: &Rig, text: &str) -> Tui {
    rig.file("note", text.as_bytes());
    let host = rig.host();
    let table: dev::Table = alloc::boxed::Box::new(|_| {
        Some(("stub".into(), Stub::booted(&Seen::default(), "")))
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some("note"), None, "")
        .unwrap();
    let mut tui = Tui::open(host, dev).unwrap();
    tui.frame(12, 5).unwrap();
    tui
}

#[test]
fn multiline_style_stops_before_the_glyph_end_cell_and_padding() {
    let rig = Rig::new("span-line-end");
    let mut tui = span_view(&rig, "abc\ndef\n");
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

#[test]
fn style_reaches_wrap_gaps_but_stops_at_the_line_end() {
    let rig = Rig::new("span-wrap");
    let text = "abcdefghijk日\ntwo words here\nend\n";
    let mut tui = span_view(&rig, text);
    tui.pane.options.scrollbar = false;
    let values = &mut tui.pane.options.values;
    values.wrap = true;
    values.break_words = true;
    values.continuation_mark.clear();
    let blue = sgr::look(sgr::BLUE);
    let span = Span { from: 0, to: as64(text.len()), style: sgr::BLUE };
    for list in [false, true] {
        tui.pane.options.values.list = list;
        tui.pane.shown.as_mut().unwrap().spans.clear();
        let plain = tui.laid_out(12, 5, true).unwrap();
        tui.pane.shown.as_mut().unwrap().spans.push(span.clone());
        let styled = tui.laid_out(12, 5, true).unwrap();
        let words = if list { "two·words·" } else { "two words " };
        for (row, prefix) in [(0, "abcdefghijk"), (2, words)] {
            assert_eq!(styled.lines[row], prefix);
            let gap = as64(prefix.len());
            let cell = styled.runs[row]
                .iter()
                .find(|run| run.from <= gap && gap < run.to);
            assert_eq!(cell.map(|run| run.style), Some(blue));
        }
        let tail = if list { "日$" } else { "日" };
        assert_eq!(styled.lines[1], tail);
        let padded = |frame: &Frame| {
            crate::composition::pane_line(tail, &frame.runs[1], 12, 0)
        };
        let mut expected = padded(&plain);
        expected.runs.insert(
            0,
            display::Run { from: 0, to: as64("日".len()), style: blue },
        );
        assert_eq!(padded(&styled), expected);
    }
}
