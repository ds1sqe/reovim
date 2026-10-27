//! Cooperative indent preparation in the actual editing and display owners.
use super::*;
use std::time::Instant;

fn large() -> String {
    format!("root\n  head\n{}", "  body\n".repeat(48)).repeat(2000)
}

fn settled(tui: &mut Tui, editor: &Editor) {
    for _ in 0..4096 {
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if editor.waiting() {
            continue;
        }
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if !editor.waiting() {
            return;
        }
    }
    panic!("indent preparation did not settle");
}

fn candidates(
    host: &Host,
    window: Rd,
    old: &folds::Revision,
) -> Result<Vec<folds::Fold>, Error> {
    let ctx = host.own();
    let h = ctx.open(provider(host, window), Rights::READ)?;
    let result =
        folds::Call(&mut (&ctx as &dyn Calls), h).candidates(folds::Query {
            over: old.over,
            head: old.head,
            generation: old.generation,
            from: 0,
            to: 0,
        });
    ops::close(&ctx, h)?;
    result
}

#[test]
fn a_cold_open_window_paints_correct_rows_while_reads_remain_busy() {
    let text = large();
    let (_rig, host, editor, mut tui) = scene_text("indent-cold", &text);
    frame(&mut tui);
    batch(&host, &mut tui, ":set sw=2 ts=4 fdm=indent<CR>");
    let zero = window(&host, 0);
    assert!(editor.waiting());
    let current = revision(&host, zero);
    let wire = host.wire().link().messages;
    assert_eq!(candidates(&host, zero, &current), Err(Error::Busy));
    assert_eq!(query(&host, zero, &current, 0, 0), Ok(vec![]));
    assert_eq!(host.wire().link().messages, wire);
    assert!(editor.waiting());
    let shown = tui.frame(80, 24).unwrap();
    assert!(shown.lines[0].starts_with("root"));
    assert!(shown.lines[1].starts_with("  head"));
    assert!(shown.lines.iter().all(|line| !line.contains("+--")));
    settled(&mut tui, &editor);
    assert_eq!(candidates(&host, zero, &current), Err(Error::Stale));
    assert!(candidates(&host, zero, &revision(&host, zero)).is_ok());
    assert_eq!(editor.text(), text);
}

#[test]
fn queued_fold_commands_wait_for_complete_geometry_and_esc_consumes_the_chain()
{
    let text = large();
    let (rig, host, editor, mut tui) = scene_text("indent-queue", &text);
    rig.file("two", b"other\n  one\n  two\nend\n");
    typed(&mut tui, "j");
    let before = frame(&mut tui);
    let position = editor.position();
    batch(&host, &mut tui, ":set sw=2 ts=4 fdl=0 fdm=indent<CR>zMj");
    assert!(editor.waiting());
    assert_eq!(editor.position(), position);
    let held = tui.frame(80, 24).unwrap();
    assert_eq!(held.lines, before.lines);
    settled(&mut tui, &editor);
    assert_eq!(editor.position(), (50, 0));
    assert!(
        frame(&mut tui).lines.iter().any(|line| line.contains("+--49 lines:"))
    );
    typed(&mut tui, "gg");
    batch(&host, &mut tui, ":set ts=8<CR>zMj<Esc>:edit two<CR>");
    settled(&mut tui, &editor);
    assert_eq!(editor.text(), "other\n  one\n  two\nend\n");
    assert_eq!(editor.position(), (0, 0));
    typed(&mut tui, ":edit one<CR>");
    settled(&mut tui, &editor);
    assert_eq!(editor.text(), text);
}

#[test]
fn a_closed_override_at_level_ninety_nine_keeps_the_painted_frame_until_ready()
{
    let text = large();
    let (_rig, host, editor, mut tui) =
        scene_text("indent-closed-pending", &text);
    typed(&mut tui, ":set sw=2 ts=4 fdm=indent<CR>");
    settled(&mut tui, &editor);
    typed(&mut tui, "jzc");
    let shown = frame(&mut tui);
    assert!(shown.lines.iter().any(|line| line.contains("+--49 lines:")));
    let zero = window(&host, 0);
    let old = revision(&host, zero);
    batch(&host, &mut tui, ":set ts=8<CR>");
    assert!(editor.waiting());
    let current = revision(&host, zero);
    assert_eq!(query(&host, zero, &current, 0, 0), Err(Error::Busy));
    assert_eq!(candidates(&host, zero, &old), Err(Error::Stale));
    assert_eq!(tui.frame(80, 24).unwrap().lines, shown.lines);
    settled(&mut tui, &editor);
    assert!(
        frame(&mut tui).lines.iter().any(|line| line.contains("+--49 lines:"))
    );
    assert_eq!(editor.text(), text);
}

#[test]
fn a_hundred_thousand_line_indent_edit_has_bounded_work_and_real_frame_times() {
    let text = large();
    let (rig, host, editor, mut tui) = scene_text("indent-frame-100k", &text);
    typed(&mut tui, ":set sw=2 ts=4 fdm=indent<CR>");
    settled(&mut tui, &editor);
    typed(&mut tui, "50026G0");
    tui.frame(80, 24).unwrap();
    let mut samples = Vec::new();
    for cycle in 0..10 {
        for keys in [">>", "<lt><lt>"] {
            let start = Instant::now();
            batch(&host, &mut tui, keys);
            let shown = tui.frame(80, 24).unwrap();
            let elapsed = start.elapsed().as_nanos();
            assert!(!editor.waiting());
            assert_eq!(editor.position().0, 50_025);
            assert!(shown.lines[usize::from(shown.cursor.0)].contains("body"));
            samples.push(elapsed);
            println!(
                concat!(
                    "indent_frame100k cycle={} keys={} ",
                    "input_frame_ns={}"
                ),
                cycle, keys, elapsed
            );
        }
    }
    println!("indent_frame100k max_ns={}", samples.iter().max().unwrap());
    let clock = Instant::now();
    for _ in 0..10_000 {
        std::hint::black_box(Instant::now());
    }
    println!(
        "indent_frame100k clock_read_loop_ns={}",
        clock.elapsed().as_nanos()
    );
    assert_eq!(editor.text(), text);
    typed(&mut tui, ":w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("one"), text.as_bytes());
}

#[test]
fn indent_edits_real_undo_and_different_window_sources_preserve_saved_bytes() {
    let text = "root {{{\n  head\n  body\nend }}}\n";
    let (rig, host, editor, mut tui) = scene_text("indent-undo-split", text);
    typed(&mut tui, "zc<C-w>v:set sw=2 ts=4 fdm=indent<CR>");
    settled(&mut tui, &editor);
    typed(&mut tui, "jzM");
    let shown = frame(&mut tui);
    assert!(shown.lines.iter().any(|line| line.contains("+--4 lines:")));
    assert!(shown.lines.iter().any(|line| line.contains("+--2 lines:")));
    typed(&mut tui, "zR>>");
    settled(&mut tui, &editor);
    assert_eq!(editor.text(), "root {{{\n\thead\n  body\nend }}}\n");
    typed(&mut tui, "u");
    settled(&mut tui, &editor);
    assert_eq!(editor.text(), text);
    typed(&mut tui, ":wa<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("one"), text.as_bytes());
}
