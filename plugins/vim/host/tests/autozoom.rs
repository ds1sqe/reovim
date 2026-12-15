//! Rest time and drawn widths through a real Client with a controlled clock.
use reovim_client::{Host, dev};
use reovim_client_api::{
    NONE, open, window,
    windows::{pointer, windows},
};
use reovim_client_tui::{Frame, Step, Tui};
use reovim_kernel_interface::{Calls, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, typed};
use reovim_sdk::{cell, decode, ops};
use std::cell::Cell;
use std::rc::Rc;

thread_local! { static NOW: Cell<u64> = const { Cell::new(0) }; }

struct Scene {
    _rig: Rig,
    host: Rc<Host>,
    tui: Tui,
    dev: Rd,
}

impl Scene {
    fn new(name: &str, file: &str, text: &str) -> Self {
        NOW.set(1_000_000_000);
        let rig = Rig::new(name);
        rig.file(file, text.as_bytes());
        let host = Rc::new(Host::over(rig.client(), || NOW.get()));
        for (name, plugin) in [
            ("term", reovim_sdk::env::surface()),
            ("fipe", reovim_plugin_fipe::boot()),
        ] {
            host.load(name, plugin.module, plugin.drivers).unwrap();
        }
        let editor = Editor::new();
        let dev = dev::boot(
            &host,
            Box::new(move |_| Some(("vim".into(), editor.booted()))),
            dev::Clip::none(),
            "",
            Some(file),
            None,
            "",
        )
        .unwrap();
        let prompt = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", prompt.module, prompt.drivers).unwrap();
        let mut tui = Tui::open(host.clone(), dev).unwrap();
        tui.frame(200, 40).unwrap();
        Self { _rig: rig, host, tui, dev }
    }

    fn split(name: &str) -> Self {
        let text = format!("{}\nshort\n{}\n", "x".repeat(139), "y".repeat(170));
        let mut s = Self::new(name, "log", &text);
        s.keys(":vs<CR>");
        assert_eq!(s.cols(), 124);
        s
    }

    fn keys(&mut self, keys: &str) -> Frame {
        typed(&mut self.tui, keys);
        self.tui.frame(200, 40).unwrap()
    }

    fn windows<T>(
        &self,
        run: impl FnOnce(&mut windows::Call<'_, &dyn Calls>) -> T,
    ) -> T {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, self.dev, "windows").unwrap();
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
        let mut call: &dyn Calls = &ctx;
        let value = run(&mut windows::Call(&mut call, h));
        ops::close(&ctx, h).unwrap();
        value
    }

    fn place(&mut self, name: &str) -> Rd {
        let origin = self.windows(|w| w.current().unwrap().window);
        let tool = self.windows(|w| {
            w.place(windows::Place {
                origin,
                ask: open::Ask {
                    target: NONE,
                    plugin: "vim".into(),
                    name: name.into(),
                    line: 0,
                    locator: String::new(),
                },
                place: name.into(),
                content_lines: 2,
                retain: false,
            })
            .unwrap()
        });
        self.rest(0);
        self.windows(|w| {
            w.focus(windows::Focus { window: origin, direction: String::new() })
                .unwrap()
        });
        self.rest(0);
        tool
    }

    fn cols(&self) -> u64 {
        let ctx = self.host.own();
        let w = self.windows(|c| c.current().unwrap().window);
        let size = cell::resolve(&ctx, w, "size").unwrap();
        let value: window::Size =
            decode(&ops::bytes(&ctx, size).unwrap()).unwrap();
        value.cols
    }

    fn rest(&mut self, ms: u64) -> Frame {
        NOW.set(NOW.get() + ms * 1_000_000);
        self.tui.tick().unwrap();
        self.tui.frame(200, 40).unwrap()
    }
}

#[test]
fn rest_fits_exactly_then_short_text_restores_focus_growth() {
    let mut s = Scene::split("rest");
    assert_eq!(s.tui.wait_ms(500).unwrap(), 150);
    s.rest(149);
    assert_eq!(s.cols(), 124);
    NOW.set(NOW.get() + 1_000_000);
    assert_eq!(s.tui.tick().unwrap(), Step::Changed);
    let frame = s.keys("");
    assert_eq!(s.cols(), 140);
    assert!(frame.status.starts_with("zoom  "));
    assert!(frame.lines[0].starts_with(&"x".repeat(139)));
    s.keys("j");
    s.rest(149);
    assert_eq!(s.cols(), 140);
    assert!(!s.rest(1).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 124);
    s.keys("j");
    s.rest(150);
    assert_eq!(s.cols(), 200);
    s.keys("<C-l>");
    assert_eq!(s.cols(), 124);
}

#[test]
fn a_hand_change_lasts_until_rest_on_a_different_line() {
    let mut s = Scene::split("hand");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.keys("<C-w><lt><C-w><lt><C-w><lt>");
    assert_eq!(s.cols(), 137);
    s.keys("l");
    assert!(!s.rest(1000).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 137);
    s.keys("2j");
    s.rest(150);
    assert_eq!(s.cols(), 200);
    s.keys("k");
    s.rest(150);
    assert_eq!(s.cols(), 137);
}

#[test]
fn toggle_and_wrap_restore_immediately_and_full_width_stays_unmarked() {
    let mut s = Scene::split("toggle");
    s.rest(150);
    s.keys("<Space>tz");
    assert_eq!(s.cols(), 124);
    s.rest(1000);
    assert_eq!(s.cols(), 124);
    s.keys("<Space>tz");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.keys(":set wrap<CR>");
    assert_eq!(s.cols(), 124);
    s.rest(500);
    assert_eq!(s.cols(), 124);
    s.keys(":set nowrap<CR>:only<CR>");
    assert!(!s.rest(500).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 200);
}

#[test]
fn a_table_uses_its_widest_row_even_beyond_the_screen() {
    let table = format!(
        "| h |\n|---|\n{}|{}|\n\nshort\n",
        "| a |\n".repeat(50),
        "界".repeat(70)
    );
    let mut s = Scene::new("table", "plan.md", &table);
    s.keys(":vs<CR>");
    s.rest(500);
    assert_eq!(s.cols(), 124);
    s.keys(":set nowrap<CR>");
    s.rest(150);
    assert_eq!(s.cols(), 143);
    s.keys("<C-w>=");
    s.keys("5j");
    s.rest(1000);
    assert_eq!(s.cols(), 100);
    s.keys("G");
    s.rest(150);
    s.keys("gg");
    s.rest(150);
    assert_eq!(s.cols(), 143);
}

#[test]
fn fifty_mixed_rows_and_repeated_keys_wait_for_one_rest() {
    let text = format!("short\n{}\n", "a".repeat(139)).repeat(26);
    let mut s = Scene::new("mixed", "log", &text);
    s.keys(":vs<CR>");
    for _ in 0..50 {
        s.rest(149);
        assert_eq!(s.cols(), 124);
        s.keys("j");
    }
    s.keys("j");
    s.rest(149);
    s.keys("0");
    s.rest(149);
    assert_eq!(s.cols(), 124);
    s.rest(1);
    assert_eq!(s.cols(), 140);
    s.rest(1000);
    assert_eq!(s.cols(), 140);
}

#[test]
fn hidden_side_stays_open_bottom_stays_visible_and_close_is_final() {
    let text = format!("{}\nshort\n", "z".repeat(175));
    let mut s = Scene::new("side", "log", &text);
    let side = s.place("side");
    let bottom = s.place("bottom");
    assert_eq!(s.cols(), 160);
    let frame = s.rest(150);
    assert_eq!(s.cols(), 200);
    assert!(!frame.lines.iter().any(|l| l.starts_with("side")));
    assert!(frame.lines.iter().any(|l| l.trim_end() == "bottom"));
    s.keys("j");
    let frame = s.rest(150);
    assert!(frame.lines.iter().any(|l| l.starts_with("side")));
    assert_eq!(s.cols(), 160);
    s.keys("k");
    s.rest(150);
    s.windows(|w| w.close(side).unwrap());
    s.rest(0);
    s.keys("j");
    assert!(!s.rest(150).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 200);
    assert!(s.windows(|w| w.inspect(side)).is_err());
    assert_eq!(s.windows(|w| w.inspect(bottom).unwrap()).place, "bottom");
}

#[test]
fn equalizing_a_single_tile_is_still_a_manual_command() {
    let mut s = Scene::new("equal", "log", &"a".repeat(190));
    s.place("side");
    s.rest(150);
    assert_eq!(s.cols(), 200);
    let before = s.windows(|w| w.current().unwrap());
    s.windows(|w| w.equalize(NONE).unwrap());
    assert_eq!(before, s.windows(|w| w.current().unwrap()));
    s.rest(0);
    assert!(!s.rest(1000).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 160);
    let ctx = s.host.own();
    let rd = cell::resolve(&ctx, s.dev, "display/0/info/manualsize").unwrap();
    assert_eq!(ops::bytes(&ctx, rd).unwrap(), b"1\n");
    assert!(ctx.open(rd, Rights::WRITE).is_err());
}

#[test]
fn new_side_and_new_split_survive_the_end_of_zoom() {
    let mut s = Scene::split("open");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    let side = s.place("side");
    let frame = s.rest(150);
    assert_eq!(s.cols(), 160);
    assert!(frame.lines.iter().any(|line| line.starts_with("side")));
    s.keys("j");
    s.rest(150);
    assert_eq!(s.cols(), 100);
    s.windows(|w| w.close(side).unwrap());
    s.rest(0);
    s.keys("k");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.keys(":50vs<CR>");
    assert_eq!(s.cols(), 50);
    s.keys("j");
    s.rest(150);
    assert_eq!(s.cols(), 50);
}

#[test]
fn terminal_resize_and_close_do_not_reinstall_old_weights() {
    let mut s = Scene::split("resize");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.tui.frame(300, 40).unwrap();
    assert_eq!(s.cols(), 187);
    NOW.set(NOW.get() + 1_000_000_000);
    s.tui.tick().unwrap();
    assert!(!s.tui.frame(300, 40).unwrap().status.starts_with("zoom  "));
    s.keys("");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.keys(":only<CR>");
    s.keys("j");
    assert!(!s.rest(500).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 200);
}

#[test]
fn dragging_the_displayed_divider_keeps_the_chosen_size() {
    let mut s = Scene::split("drag");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    for (action, col) in [(1, 140), (0, 132), (2, 132)] {
        point(&mut s.tui, 2, col, action);
        s.rest(0);
    }
    assert_eq!(s.cols(), 132);
    assert!(!s.rest(1000).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 132);
}

#[test]
fn manual_maximize_wins_and_the_gutter_counts() {
    let mut s = Scene::split("manual");
    s.keys(":set number scl=yes noscrollbar<CR>$");
    let f = s.rest(150);
    assert_eq!(s.cols(), 144);
    assert!(f.lines[0].contains(&"x".repeat(139)));
    let focus = s.windows(|w| w.current().unwrap().window);
    s.windows(|w| w.zoom(focus).unwrap());
    s.rest(0);
    s.keys("j");
    assert!(!s.rest(500).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 200);
    s.windows(|w| w.zoom(focus).unwrap());
    s.rest(0);
    assert_eq!(s.cols(), 124);
}

#[test]
fn already_full_width_keeps_horizontal_scrolling_without_a_label() {
    let mut s = Scene::new("full", "log", &"b".repeat(251));
    let frame = s.rest(1000);
    assert!(!frame.status.starts_with("zoom  "));
    assert!(frame.lines[0].contains('›'));
    s.keys("$");
    let frame = s.rest(1000);
    assert!(!frame.status.starts_with("zoom  "));
    assert!(frame.lines[0].contains('‹'));
}

#[test]
fn a_hand_size_on_one_tile_does_not_suppress_another_tile() {
    let mut s = Scene::split("other");
    s.rest(150);
    s.keys("<C-w>=");
    s.rest(500);
    assert_eq!(s.cols(), 100);
    s.keys("<C-l>");
    assert_eq!(s.cols(), 124);
    s.rest(150);
    assert_eq!(s.cols(), 140);
}

#[test]
fn enabling_through_the_tree_schedules_rest_without_a_key() {
    let mut s = Scene::split("enable");
    let rd = cell::resolve(&s.host.own(), s.dev, "display/0/options/autozoom")
        .unwrap();
    ops::put(&s.host.own(), rd, b"0".to_vec()).unwrap();
    s.rest(0);
    s.rest(500);
    assert_eq!(s.cols(), 124);
    ops::put(&s.host.own(), rd, b"1".to_vec()).unwrap();
    assert_eq!(s.tui.tick().unwrap(), Step::Changed);
    s.keys("");
    s.rest(150);
    assert_eq!(s.cols(), 140);
}

#[test]
fn shrinking_from_full_width_starts_at_the_visible_edge() {
    let mut s = Scene::split("from-full");
    s.keys("2j");
    s.rest(150);
    assert_eq!(s.cols(), 200);
    s.keys("<C-w><lt>");
    assert_eq!(s.cols(), 198);
    s.keys("<C-w><lt><C-w><lt>");
    assert!(!s.rest(1000).status.starts_with("zoom  "));
    assert_eq!(s.cols(), 196);
}

#[test]
fn resizing_before_the_next_rest_keeps_the_size_on_the_new_line() {
    let mut s = Scene::split("move-shrink");
    s.rest(150);
    assert_eq!(s.cols(), 140);
    s.keys("2j");
    s.rest(149);
    s.keys("<C-w><lt><C-w><lt><C-w><lt>");
    assert_eq!(s.cols(), 137);
    s.rest(1000);
    assert_eq!(s.cols(), 137);
    s.keys("2k");
    s.rest(150);
    assert_eq!(s.cols(), 140);
}

#[test]
fn redrawing_the_scrollbar_does_not_restart_cursor_rest() {
    let mut s = Scene::split("rest-redraw");
    s.rest(149);
    let rd = cell::resolve(&s.host.own(), s.dev, "display/0/options/scrollbar")
        .unwrap();
    ops::put(&s.host.own(), rd, b"0".to_vec()).unwrap();
    s.rest(0);
    assert_eq!(s.cols(), 124);
    assert_eq!(s.tui.wait_ms(500).unwrap(), 1);
    s.rest(1);
    assert_eq!(s.cols(), 139);
}

#[test]
fn a_terminal_resize_during_rest_uses_the_new_width_at_the_deadline() {
    let mut s = Scene::split("rest-resize");
    s.rest(149);
    s.tui.frame(201, 40).unwrap();
    assert_eq!(s.tui.wait_ms(500).unwrap(), 1);
    NOW.set(NOW.get() + 1_000_000);
    s.tui.tick().unwrap();
    assert!(s.tui.frame(201, 40).unwrap().status.starts_with("zoom  "));
    assert_eq!(s.cols(), 140);
}

#[test]
fn a_notice_at_the_deadline_does_not_delay_zoom() {
    let mut s = Scene::split("rest-notice");
    s.rest(149);
    assert_eq!(s.cols(), 124);
    NOW.set(NOW.get() + 1_000_000);
    s.tui.notice("background work finished".into());
    assert_eq!(s.tui.tick().unwrap(), Step::Changed);
    assert_eq!(s.cols(), 140);
}

#[test]
fn a_width_change_at_the_deadline_uses_the_next_frame() {
    let mut s = Scene::split("rest-new-width");
    s.rest(149);
    let rd = cell::resolve(&s.host.own(), s.dev, "display/0/options/scrollbar")
        .unwrap();
    NOW.set(NOW.get() + 1_000_000);
    ops::put(&s.host.own(), rd, b"0".to_vec()).unwrap();
    assert_eq!(s.tui.tick().unwrap(), Step::Changed);
    assert_eq!(s.cols(), 124);
    s.keys("");
    assert_eq!(s.tui.wait_ms(500).unwrap(), 0);
    s.rest(0);
    assert_eq!(s.cols(), 139);
}

fn point(tui: &mut Tui, row: i64, col: i64, action: u8) {
    tui.pointer(pointer::Event {
        seq: 0,
        when: 0,
        source: NONE,
        window: NONE,
        mapping: 0,
        row,
        col,
        action,
        button: u8::from(action == 1),
        modifiers: 0,
        dy: 0,
        dx: 0,
        host_momentum: false,
    })
    .unwrap();
}

#[test]
fn press_on_a_long_line_survives_growth_and_zoom() {
    for grow in [false, true] {
        let text = format!("short\n{}\n", "x".repeat(139));
        let mut s = Scene::new("press-zoom", "log", &text);
        if !grow {
            s.keys(":set noautoresize<CR>");
        }
        s.keys(":vs<CR>");
        let start = i64::try_from(s.cols()).unwrap() + 1;
        point(&mut s.tui, 1, start + 17, 1);
        let clicked = s.rest(0);
        assert_eq!(s.cols(), if grow { 124 } else { 99 });
        assert_eq!(
            clicked.cursor,
            (1, 200 - u16::try_from(s.cols()).unwrap() + 17)
        );
        let zoomed = s.rest(150);
        assert_eq!(s.cols(), 140);
        assert_eq!(zoomed.cursor, (1, 77));
    }
}
