use super::{Change, Lines, Range, Rd, looks};
use alloc::{vec, vec::Vec};
use reovim_sdk::sgr;

fn span(from: u64, to: u64) -> looks::Look {
    looks::Look { from, to, style: sgr::RED, priority: 5, until: 0 }
}

fn changed(old: &str, new: &str) -> (u64, u64, u64) {
    let edit = Change::between(old.as_bytes(), new.as_bytes()).unwrap();
    (edit.from, edit.old_end, edit.new_end)
}

#[test]
fn putting_or_deleting_a_copy_protects_every_possible_position() {
    let few = "a\n界\n界\nb\n";
    let many = "a\n界\n界\n界\nb\n";
    assert_eq!(changed(few, many), (2, 10, 14));
    assert_eq!(changed(many, few), (2, 14, 10));
    assert_eq!(changed("a\nlast", "a\nlast\nlast"), (2, 6, 11));
    assert_eq!(changed("a\nlast\nlast", "a\nlast"), (2, 11, 6));
}

#[test]
fn a_shared_prefix_keeps_the_distinct_neighbour_intact() {
    let before = "A\n# Right\nB";
    let after = "A\n# Right now\n# Right\nB";
    assert_eq!(changed(before, after), (2, 2, 14));
    assert_eq!(changed(after, before), (2, 14, 2));
    assert_eq!(changed("a\nxyz", "a\nxyzt\nxyz"), (2, 2, 7));
}

#[test]
fn splitting_a_full_reply_keeps_the_last_unchanged_run() {
    let items: Vec<_> = (0..4096).map(|i| span(i * 6, i * 6 + 5)).collect();
    let last = items.last().unwrap().clone();
    let (visible, full) =
        super::visible(&items, core::slice::from_ref(&(2..4)));
    assert!(!full);
    assert_eq!(visible[..2], [span(0, 2), span(4, 5)]);
    assert_eq!(visible.last(), Some(&last));
}

#[test]
fn separate_changes_move_with_utf8_lines_and_multiline_replacements() {
    let mut changes: Vec<Range<u64>> = Vec::new();
    let mut text = "é\nB\nC\nD\nE";
    for next in ["ê\nB\nC\nD\nE", "ê\nB\nC\nD\nF", "ê\nB\nXY\nZ\nD\nF"] {
        Change::between(text.as_bytes(), next.as_bytes())
            .unwrap()
            .shift(&mut changes);
        text = next;
    }
    assert_eq!(changes, [0..3, 5..10, 12..13]);
}

#[test]
fn settling_one_range_preserves_the_rest_for_each_provider() {
    let mut lines = Lines::default();
    let one = Rd(1);
    let two = Rd(2);
    for rd in [one, two] {
        lines.0.entry(rd).or_default().ranges.push(0..15);
    }
    let range = looks::Range { from: 5, to: 10, window: Rd(3) };
    let ready = looks::Runs { settled: true, items: vec![] };
    lines.present(one, Some(&range), ready);
    let pending = looks::Runs { settled: false, items: vec![span(0, 15)] };
    let (shown, _) = lines.present(one, None, pending.clone());
    let (hidden, _) = lines.present(two, None, pending);
    assert_eq!(shown.items, [span(5, 10)]);
    assert_eq!(hidden.items, Vec::new());
}

#[test]
fn many_changes_and_overlapping_runs_stop_at_the_local_limit() {
    let ranges: Vec<_> = (0..256).map(|i| 2 * i + 1..2 * i + 2).collect();
    let mut items = vec![span(0, 513); 4095];
    items.push(span(513, 514));
    let (visible, full) = super::visible(&items, &ranges);
    assert!(full);
    assert!(visible.len() <= 4096 + 256);
    assert_eq!(visible.last(), items.last());
    assert!(visible.iter().all(|v| v.to - v.from == 1));
}

fn remember(drafts: &mut super::Drafts, draft: Rd, before: u64, edit: &Change) {
    let providers = [(Rd(1), reovim_kernel_interface::Handle(0))];
    drafts.changed(draft, Some(before), before + 1, edit, &providers);
}

fn provisional(window: &mut super::Window) -> Vec<looks::Look> {
    let answer = looks::Runs { settled: false, items: vec![span(0, 10)] };
    window.lines.present(Rd(1), None, answer).0.items
}

#[test]
fn each_window_finishes_its_own_reply_and_later_reads_start_fresh() {
    let mut drafts = super::Drafts::default();
    let draft = Rd(10);
    let edit = Change { from: 0, old_end: 4, new_end: 4 };
    remember(&mut drafts, draft, 1, &edit);
    let mut first = super::Window::default();
    let mut second = super::Window::default();
    first.show(draft, Some(2), &mut drafts);
    second.show(draft, Some(2), &mut drafts);
    let range = looks::Range { from: 0, to: 5, window: Rd(3) };
    let ready = looks::Runs { settled: true, items: vec![] };
    first.lines.present(Rd(1), Some(&range), ready);
    drafts.settled(draft, 2, Rd(1), &range);
    assert!(!drafts.0.contains_key(&draft));
    assert_eq!(provisional(&mut first), [span(0, 10)]);
    assert_eq!(provisional(&mut second), [span(4, 10)]);
    second.switch(Rd(20));
    second.show(draft, Some(2), &mut drafts);
    assert_eq!(provisional(&mut second), [span(0, 10)]);
}

#[test]
fn an_unfinished_edit_moves_once_and_only_to_the_next_known_revision() {
    let mut drafts = super::Drafts::default();
    let draft = Rd(10);
    let mut window = super::Window::default();
    let first = Change { from: 5, old_end: 7, new_end: 7 };
    remember(&mut drafts, draft, 1, &first);
    let next = Change { from: 0, old_end: 2, new_end: 3 };
    remember(&mut drafts, draft, 2, &next);
    window.show(draft, Some(3), &mut drafts);
    assert_eq!(provisional(&mut window), [span(3, 6), span(8, 10)]);
    remember(&mut drafts, draft, 5, &first);
    window.show(draft, Some(6), &mut drafts);
    assert_eq!(provisional(&mut window), [span(0, 5), span(7, 10)]);
    window.show(draft, Some(7), &mut drafts);
    assert_eq!(provisional(&mut window), [span(0, 10)]);
    assert!(!drafts.0.contains_key(&draft));
}

#[test]
fn closing_an_unwatched_draft_releases_its_unfinished_intervals() {
    use reovim_client::dev::{self, Clip, Table};
    use reovim_client_api::buffers;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::ops;

    let rig = reovim_rig::Rig::new("closed-draft-intervals");
    let host = rig.host();
    let table: Table = alloc::boxed::Box::new(|_| None);
    let dev =
        dev::boot(&host, table, Clip::none(), "", None, None, "").unwrap();
    let mut tui = super::Tui::open(host.clone(), dev).unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = ops::lookup(ctx, dev, "buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let rd = buffers::Call(&mut ctx, h).scratch().unwrap();
    let edit = Change { from: 0, old_end: 0, new_end: 2 };
    remember(&mut tui.changes.borrow_mut(), rd, 1, &edit);
    assert!(tui.changes.borrow().0.contains_key(&rd));
    let cursor = host.events(0).1;
    buffers::Call(&mut ctx, h).close(rd).unwrap();
    let events = host.events(cursor).0;
    tui.mark_cached(&events);
    assert!(!tui.changes.borrow().0.contains_key(&rd));
    ops::close(ctx, h).unwrap();
}

#[test]
fn an_old_reply_cannot_retire_newer_intervals() {
    let mut drafts = super::Drafts::default();
    let draft = Rd(10);
    let mut window = super::Window::default();
    let change = Change { from: 0, old_end: 2, new_end: 2 };
    for previous in 1..=500 {
        remember(&mut drafts, draft, previous, &change);
    }
    let range = looks::Range { from: 0, to: 10, window: Rd(3) };
    drafts.settled(draft, 500, Rd(1), &range);
    assert_eq!(drafts.0.len(), 1);
    window.show(draft, Some(501), &mut drafts);
    assert_eq!(provisional(&mut window), [span(2, 10)]);
    drafts.settled(draft, 501, Rd(1), &range);
    assert!(!drafts.0.contains_key(&draft));
}
