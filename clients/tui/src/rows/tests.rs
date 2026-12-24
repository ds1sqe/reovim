use super::*;

impl Row {
    /// All its cells as they are drawn.
    pub(crate) fn painted(&self) -> impl Iterator<Item = Glyph> + '_ {
        self.painted_from(0).1
    }
}

/// Every row, as if each place were near.
fn build(
    text: &str,
    width: usize,
    options: &Values,
    hidden: &[(usize, usize)],
    cursor: usize,
    range: (usize, usize),
    extra: (&[Virtual], &[reovim_client_api::folds::Closed]),
) -> Vec<Row> {
    let near = Near { cursor, top: cursor, reach: usize::MAX };
    let text = Rc::new(String::from(text));
    super::build(&text, width, options, hidden, near, range, extra)
}

#[test]
fn conceal_and_cursor_line_use_the_same_source_mapping() {
    let values = Values { wrap: true, ..Values::default() };
    let rows = build(
        "**abcd**\nnext\n",
        4,
        &values,
        &[(0, 2), (6, 8)],
        9,
        (0, 14),
        (&[], &[]),
    );
    assert_eq!(
        rows[0].glyphs().map(|g| g.c).collect::<alloc::string::String>(),
        "abcd"
    );
    assert_eq!(position(&rows[0], 2), 4);
    let rows = build(
        "**abcd**\nnext\n",
        4,
        &values,
        &[(0, 2), (6, 8)],
        0,
        (0, 14),
        (&[], &[]),
    );
    assert_eq!(
        rows[0].glyphs().map(|g| g.c).collect::<alloc::string::String>(),
        "**ab"
    );
}

#[test]
fn a_wide_scalar_advances_even_at_one_column() {
    let values = Values { wrap: true, ..Values::default() };
    let rows =
        build("界x\n", 1, &values, &[], 0, (0, "界x\n".len()), (&[], &[]));
    assert_eq!(position(&rows[0], 0), 0);
    assert_eq!(position(&rows[1], 0), "界".len());
}
#[test]
fn a_large_file_keeps_source_positions_within_the_requested_window() {
    let mut text = "line 0000001\n".repeat(645_000);
    text.push_str("tail\n");
    let values = Values::default();
    let range = super::surrounding(&text, 0, 0, 2);
    let rows = build(&text, 80, &values, &[], 0, range, (&[], &[]));
    assert_eq!(rows[0].line, 1);
    assert_eq!(rows[2].line, 3);
    assert!(rows.iter().all(|row| row.at >= range.0 && row.end < range.1));
    let range = super::surrounding(&text, text.len() - 2, 1, 0);
    let rows =
        build(&text, 80, &values, &[], text.len() - 2, range, (&[], &[]));
    assert_eq!(rows[0].line, 645_000);
    assert_eq!(rows[1].line, 645_001);
    assert_eq!(position(&rows[1], 0), text.len() - 5);
}
#[test]
fn end_markers_do_not_create_an_extra_motion_row() {
    let text = alloc::format!("{}\nnext\n", "a".repeat(80));
    let values = Values { wrap: true, list: true, ..Values::default() };
    let rows = build(&text, 80, &values, &[], 0, (0, text.len()), (&[], &[]));
    assert_eq!(rows[1].glyphs().next().unwrap().c, '$');
    let next = super::advanced(&rows, 0, 1);
    assert_eq!(position(&rows[next], 0), 81);
    assert_eq!(rows[next].line, 2);
    assert_eq!(position(&rows[super::advanced(&rows, 81, -1)], 0), 0);
}

#[test]
fn a_boundary_anchor_belongs_to_the_following_source_row_once() {
    let text = alloc::format!("{}\nnext\n", "a".repeat(160));
    let values = Values {
        wrap: true,
        continuation_mark: String::new(),
        ..Values::default()
    };
    let virtuals = [Virtual {
        column: 0,
        until: 0,
        placement: Virtual::BELOW,
        at: 80,
        priority: 0,
        text: "answer".into(),
        style: 0,
    }];
    let rows =
        build(&text, 80, &values, &[], 80, (0, text.len()), (&virtuals, &[]));
    let answer = rows.iter().position(|r| r.placement.is_some()).unwrap();
    assert_eq!(rows[answer - 1].at, 80);
    assert_eq!(rows[answer + 1].line, 2);
    assert_eq!(position(&rows[advanced(&rows, 0, 1)], 0), 80);
}

fn item(at: u64, placement: u8, text: &str) -> Virtual {
    Virtual {
        column: 0,
        until: 0,
        at,
        placement,
        text: text.into(),
        style: 0,
        priority: 0,
    }
}

fn rows_with_moved_marker(decoration: Virtual) -> Vec<String> {
    let text = "abcd\n";
    let mut values = Values {
        wrap: true,
        list: true,
        continuation_mark: String::new(),
        ..Values::default()
    };
    values.listchars.lf.glyph = "日".into();
    values.listchars.lf.mode = 1;
    let rows =
        build(text, 5, &values, &[], 0, (0, text.len()), (&[decoration], &[]));
    rows.iter().map(|row| row.painted().map(|g| g.c).collect()).collect()
}

#[test]
fn below_at_line_end_follows_the_moved_marker() {
    let rows = rows_with_moved_marker(item(4, Virtual::BELOW, "B"));
    assert_eq!(rows, ["abcd", "日", "B"]);
}

#[test]
fn overlay_leaves_the_end_cell_before_a_moved_marker_empty() {
    let overlay = Virtual { column: 4, ..item(0, Virtual::OVERLAY, "X") };
    assert_eq!(rows_with_moved_marker(overlay), ["abcd", "日"]);
}

#[test]
fn inline_and_source_tabs_share_display_stops_and_eol_is_not_source() {
    let text = "a\tb\n";
    for (tabstop, first, second) in [(4, 4, 8), (8, 8, 16)] {
        let rows = build(
            text,
            24,
            &Values { tabstop, ..Values::default() },
            &[],
            0,
            (0, text.len()),
            (
                &[item(1, Virtual::COL, "X\t"), item(1, Virtual::EOL, "tail")],
                &[],
            ),
        );
        assert_eq!(column(&rows[0], 1, false), first);
        assert_eq!(column(&rows[0], 2, false), second);
        assert_eq!(hit(&rows[0], 2), Some(1));
        assert_eq!(hit(&rows[0], first + 1), Some(1));
        assert_eq!(hit(&rows[0], second), Some(2));
        assert_eq!(hit(&rows[0], second + 1), None);
    }
}

#[test]
fn inline_wrap_keeps_the_anchor_after_cells_and_motion_on_source() {
    let text = "ab\n";
    let values = Values {
        wrap: true,
        continuation_mark: String::new(),
        ..Values::default()
    };
    let rows = build(
        text,
        3,
        &values,
        &[],
        0,
        (0, text.len()),
        (&[item(1, Virtual::COL, "HINT")], &[]),
    );
    let at = containing(&rows, 1);
    assert_eq!(column(&rows[at], 1, false), 2);
    assert_eq!(hit(&rows[0], 1), Some(1));
    assert_eq!(position(&rows[advanced(&rows, 1, -1)], 2), 0);
    assert_eq!(position(&rows[advanced(&rows, 0, 1)], 0), 1);
}

#[test]
fn virtual_blocks_count_height_but_only_source_is_a_motion_destination() {
    let text = "a\nb\n";
    let items: Vec<_> = (0..5)
        .map(|i| item(0, Virtual::ABOVE, &alloc::format!("A{i}")))
        .chain([item(0, Virtual::BELOW, "B0"), item(0, Virtual::BELOW, "B1")])
        .collect();
    let rows = build(
        text,
        8,
        &Values::default(),
        &[],
        0,
        (0, text.len()),
        (&items, &[]),
    );
    let first = top(&rows, 0, 0, 3, 0);
    assert_eq!(rows[first].glyphs().map(|g| g.c).collect::<String>(), "A3");
    assert_eq!(rows[first].at, 0);
    assert_eq!(hit(&rows[first], 0), None);
    assert_eq!(position(&rows[advanced(&rows, 0, 1)], 0), 2);
    assert_eq!(position(&rows[advanced(&rows, 2, -1)], 0), 0);
}

#[test]
fn inline_eof_at_a_wrapped_edge_keeps_an_addressable_cursor_after_it() {
    let text = "a\n";
    let values = Values {
        wrap: true,
        continuation_mark: String::new(),
        ..Values::default()
    };
    let rows = build(
        text,
        3,
        &values,
        &[],
        2,
        (0, text.len()),
        (&[item(2, Virtual::COL, "HINT!")], &[]),
    );
    let on = containing(&rows, 2);
    assert_eq!(column(&rows[on], 2, false), 0);
    assert_eq!(position(&rows[on], 0), 2);
    let previous = rows[on - 1].glyphs().last().unwrap();
    assert_eq!(previous.c, '!');
    assert_eq!(top_byte(text, &rows[on]), 1);
}

#[test]
fn source_end_markers_keep_their_existing_motion_count() {
    let text = alloc::format!("{}\n", "a".repeat(80)).repeat(4);
    let values = Values { wrap: true, list: true, ..Values::default() };
    let rows = build(&text, 80, &values, &[], 0, (0, text.len()), (&[], &[]));
    assert_eq!(position(&rows[advanced(&rows, 0, 2)], 0), 162);
}

#[test]
fn a_closed_fold_is_one_unwrapped_row_with_header_mapping_and_no_virtuals() {
    let text = "head {{{\ninside\nend }}}\ntail\n";
    let end = text.find("tail").unwrap();
    let fold = reovim_client_api::folds::Closed {
        from: 0,
        to: end as u64,
        line: 0,
        lines: 3,
    };
    let virtuals = [Virtual {
        column: 0,
        at: 10,
        placement: Virtual::ABOVE,
        priority: 0,
        text: "hidden".into(),
        style: 0,
        until: 0,
    }];
    let rows = build(
        text,
        8,
        &Values { wrap: true, ..Values::default() },
        &[],
        11,
        (0, text.len()),
        (&virtuals, &[fold]),
    );
    assert_eq!(rows[0].glyphs().map(|g| g.c).collect::<String>(), "+--3 line");
    let clip = super::horizontal::Clip::new(&rows[0], 0, 8, None);
    assert!(clip.last);
    assert_eq!(rows[0].folded, 3);
    assert!(
        rows[1].glyphs().map(|g| g.c).collect::<String>().starts_with("tail")
    );
    assert_eq!(position(&rows[0], 50), 0);
    assert_eq!(hit(&rows[0], 6), Some(0));
    assert_eq!(column(&rows[0], 11, false), 0);
    assert!(includes(&rows[0], 11));
    assert_eq!(position(&rows[advanced(&rows, 0, 1)], 0), end);
    assert_eq!(position(&rows[advanced(&rows, end, -1)], 0), 0);
    assert!(rows.iter().all(|row| row.placement.is_none()));
}

#[test]
fn a_large_closed_fold_fills_the_viewport_from_visible_source_blocks() {
    let text = alloc::format!(
        "head {{{{{{\n{}}}}}}}\ntail\nlast\n",
        "inside\n".repeat(10_000)
    );
    let end = text.find("tail").unwrap();
    let fold = reovim_client_api::folds::Closed {
        from: 0,
        to: end as u64,
        line: 0,
        lines: 10_002,
    };
    let folds = [fold];
    let range = crate::folds::surrounding(&text, 20_000, 0, 1, &folds);
    let rows =
        build(&text, 30, &Values::default(), &[], 20_000, range, (&[], &folds));
    assert_eq!(rows[0].folded, 10_002);
    assert!(
        rows[1].glyphs().map(|g| g.c).collect::<String>().starts_with("tail")
    );
    assert_eq!(top_byte(&text, &rows[0]), 0);
    assert_eq!(rows[1].line, 10_003);
}

#[test]
fn overlays_keep_tab_hits_wrap_and_source_cursor_geometry() {
    let text = " \t  text\n\n";
    let values = Values { wrap: true, tabstop: 4, ..Values::default() };
    let original = build(text, 5, &values, &[], 0, (0, text.len()), (&[], &[]));
    let items = [
        Virtual { column: 2, ..item(0, Virtual::OVERLAY, "│") },
        Virtual { column: 4, ..item(0, Virtual::OVERLAY, "│") },
        Virtual { column: 5, ..item(0, Virtual::OVERLAY, "│") },
        Virtual { column: 6, ..item(0, Virtual::OVERLAY, "X") },
    ];
    let shown = build(text, 5, &values, &[], 0, (0, text.len()), (&items, &[]));
    assert_eq!(shown[0].painted().map(|g| g.c).collect::<String>(), "  │ │");
    assert_eq!(
        shown[1..]
            .iter()
            .take_while(|row| row.line == shown[0].line)
            .flat_map(Row::painted)
            .map(|g| g.c)
            .collect::<String>(),
        "│text"
    );
    for (before, after) in original.iter().zip(&shown) {
        assert_eq!(
            (before.at, before.end, before.line),
            (after.at, after.end, after.line)
        );
        for col in 0..5 {
            assert_eq!(hit(before, col), hit(after, col));
        }
    }
    assert_eq!(column(&shown[0], 1, false), column(&original[0], 1, false));
}

#[test]
fn overlay_padding_does_not_wrap_or_replace_existing_text() {
    let text = "x\n\n";
    let values = Values { wrap: true, ..Values::default() };
    let items = [
        item(0, Virtual::OVERLAY, "BAD"),
        Virtual { column: 7, ..item(2, Virtual::OVERLAY, "│") },
    ];
    let rows = build(text, 4, &values, &[], 0, (0, text.len()), (&items, &[]));
    assert_eq!(rows[0].glyphs().next().unwrap().c, 'x');
    assert_eq!(rows[1].glyphs().count(), 0);
    assert_eq!(advanced(&rows, 0, 1), 1);
    assert_eq!(hit(&rows[1], 3), Some(2));
}

#[test]
fn an_overlay_space_at_higher_priority_replaces_a_lower_guide() {
    let text = "  value\n";
    let values = Values::default();
    let items = [
        Virtual { priority: 1, ..item(0, Virtual::OVERLAY, "│") },
        Virtual { priority: 9, ..item(0, Virtual::OVERLAY, " ") },
    ];
    let rows = build(text, 20, &values, &[], 0, (0, text.len()), (&items, &[]));
    assert_eq!(rows[0].painted().next().unwrap().c, ' ');
    assert_eq!(hit(&rows[0], 0), Some(0));
}

#[test]
fn overlays_use_display_columns_after_inline_cells_and_keep_eol_text() {
    let text = "    word\n";
    let items = [
        item(0, Virtual::COL, "V"),
        item(0, Virtual::EOL, "eol"),
        Virtual { column: 2, ..item(0, Virtual::OVERLAY, "│") },
        Virtual { column: 11, ..item(0, Virtual::OVERLAY, "X") },
    ];
    let rows = build(
        text,
        20,
        &Values::default(),
        &[],
        0,
        (0, text.len()),
        (&items, &[]),
    );
    let painted = rows[0].painted();
    assert_eq!(painted.map(|g| g.c).collect::<String>(), "V │  word eol");
    assert_eq!(hit(&rows[0], 2), Some(1));
    assert_eq!(column(&rows[0], 0, false), 1);
}

#[test]
fn prose_indent_hits_source_after_a_concealed_marker() {
    let text = "> - abc def ghi\nnext\n";
    let values = Values { wrap: true, break_words: true, ..Values::default() };
    let rows =
        build(text, 8, &values, &[(0, 2)], 16, (0, text.len()), (&[], &[]));
    assert_eq!(column(&rows[1], 8, false), 2);
    assert_eq!(hit(&rows[1], 0), Some(8));
    assert_eq!(hit(&rows[1], 3), Some(9));
}

/// The rows from `from` on that are in `all` too, one after another.
fn assert_run(all: &[Row], near: &[Row], from: usize, count: usize) {
    let at = |rows: &[Row]| containing(rows, from);
    assert_eq!(all[at(all)..][..count], near[at(near)..][..count]);
}

#[test]
fn a_long_wrapped_line_gives_the_rows_near_the_top_and_the_cursor() {
    let text = Rc::new("abc def ".repeat(100_000));
    let values = Values { wrap: true, ..Values::default() };
    let rows = |near| {
        let range = (0, text.len());
        super::build(&text, 80, &values, &[], near, range, (&[], &[]))
    };
    let (cursor, top_at) = (700_000, 40_000);
    let all = rows(Near { cursor, top: top_at, reach: usize::MAX });
    assert!(all.len() > 10_000);
    let near = rows(Near::new(cursor, top_at, 24, 10));
    assert!(near.len() < 1000, "{} rows", near.len());
    for at in [cursor, top_at] {
        assert_run(&all, &near, at, 24);
        for delta in [-10, 10] {
            let (a, b) =
                (advanced(&all, at, delta), advanced(&near, at, delta));
            assert_eq!(all[a], near[b]);
        }
    }
    let first = |rows: &[Row]| rows[top(rows, cursor, top_at, 24, 5)].clone();
    assert_eq!(first(&all), first(&near));
}

#[test]
fn a_window_reaches_from_a_short_line_or_a_fold_into_a_long_one() {
    let text = Rc::new(alloc::format!("a\nb\n{}\n", "x".repeat(100_000)));
    let values = Values { wrap: true, ..Values::default() };
    let fold =
        reovim_client_api::folds::Closed { from: 0, to: 4, line: 0, lines: 2 };
    for folds in [&[][..], &[fold]] {
        let rows = |near| {
            let range = (0, text.len());
            super::build(&text, 80, &values, &[], near, range, (&[], folds))
        };
        let all = rows(Near { cursor: 0, top: 0, reach: usize::MAX });
        let near = rows(Near::new(0, 0, 24, 0));
        assert!(near.len() < 200, "{} rows", near.len());
        assert_run(&all, &near, 0, 24);
    }
}

#[test]
fn a_look_far_into_a_row_finds_what_a_walk_from_its_start_does() {
    let text = "x".repeat(5000) + &"ab日\t cd ".repeat(2000);
    let items = [
        item(17_000, Virtual::COL, "HINT"),
        Virtual { column: 27_003, ..item(0, Virtual::OVERLAY, "X") },
    ];
    let options = Values::default();
    let range = (0, text.len());
    let rows = build(&text, 80, &options, &[], 0, range, (&items, &[]));
    let row = &rows[0];
    let (mut before, mut painted) = (0, 0);
    for (index, glyph) in row.painted().enumerate() {
        painted += usize::from(glyph.c == 'X');
        if index % 97 == 0 || index % 4096 < 3 || glyph.c == 'X' {
            let (end, mut far) = row.painted_from(glyph.cell);
            assert_eq!((end, far.next()), (before, Some(glyph.clone())));
            assert_eq!(hit(row, glyph.cell), Some(glyph.at));
        }
        before = glyph.cell + glyph.width;
    }
    assert_eq!((painted, before), (1, row.extent()));
    for at in (0..text.len()).step_by(10) {
        let cell = column(row, at, false);
        assert_eq!(position(row, cell), at);
    }
}

#[test]
fn a_place_in_concealed_text_at_the_end_is_behind_the_last_cell() {
    let text = "x".repeat(4096) + "hidden\nnext";
    let options = Values::default();
    let at = 4096 + 7;
    let rows =
        build(&text, 80, &options, &[(4096, 4102)], at, (0, at), (&[], &[]));
    assert_eq!(rows[0].glyphs().count(), 4096);
    assert_eq!(column(&rows[0], 4099, false), 4096);
}

#[test]
fn a_cell_far_into_a_last_inline_text_is_at_the_source_before_it() {
    let items = [item(8, Virtual::COL, &"h".repeat(6000))];
    let options = Values::default();
    let rows = build("abcdefgh", 80, &options, &[], 0, (0, 8), (&items, &[]));
    assert_eq!(position(&rows[0], 100), 7);
    assert_eq!(position(&rows[0], 5000), 7);
}

#[test]
fn an_inline_text_of_an_empty_buffer_wraps_without_an_indent() {
    let items = [item(0, Virtual::COL, "abcdef")];
    let mark = "↪".into();
    let options =
        Values { wrap: true, continuation_mark: mark, ..Values::default() };
    let rows = build("", 4, &options, &[], 0, (0, 0), (&items, &[]));
    let seen: Vec<_> =
        rows.iter().map(|row| (row.indent, row.glyphs().count())).collect();
    assert_eq!(seen, [(0, 4), (0, 2)]);
}

/// Neovim 0.13 with `:set wrap` in 10 and 9 columns: the form of a control
/// character is cut at the edge as any text is.
#[test]
fn a_control_character_is_shown_and_cut_as_in_neovim() {
    let text = "abcdefgh\u{1b}i\u{1}jk\u{9b}lm\u{7f}n\ro\nx\ty\u{85}z\n";
    let mark = String::new();
    let options =
        Values { wrap: true, continuation_mark: mark, ..Values::default() };
    let seen = |width, options: &Values| {
        let all = (0, text.len());
        build(text, width, options, &[], 0, all, (&[], &[]))
            .iter()
            .map(|row| row.glyphs().map(|g| g.c).collect())
            .collect::<Vec<String>>()
    };
    let ten = ["abcdefgh^[", "i^Ajk<9b>l", "m^?n^Mo", "x       y<", "85>z"];
    assert_eq!(seen(10, &options)[..5], ten);
    let nine = ["abcdefgh^", "[i^Ajk<9b", ">lm^?n^Mo", "x       y", "<85>z"];
    assert_eq!(seen(9, &options)[..5], nine);

    let one = seen(80, &Values::default());
    assert_eq!(one[0], "abcdefgh^[i^Ajk<9b>lm^?n^Mo");
    let rows = build(
        text,
        80,
        &Values::default(),
        &[],
        0,
        (0, text.len()),
        (&[], &[]),
    );
    for (at, cell) in [(8, 8), (9, 10), (10, 11), (11, 13), (13, 15), (15, 19)]
    {
        assert_eq!(column(&rows[0], at, false), cell, "{at}");
        assert_eq!(position(&rows[0], cell), at, "{cell}");
    }
    assert_eq!(position(&rows[0], 9), 8, "the second cell of ^[");
    assert_eq!(position(&rows[0], 18), 13, "the last cell of <9b>");
}

#[test]
fn the_return_of_a_line_end_stays_blank() {
    let text = "ab\r\nc\n";
    let all = (0, text.len());
    let options = Values::default();
    let rows = build(text, 80, &options, &[], 0, all, (&[], &[]));
    let seen: String = rows[0].glyphs().map(|g| g.c).collect();
    assert_eq!(seen, "ab  ");
}

#[test]
fn the_last_place_of_a_row_is_before_a_tab_that_goes_on_below() {
    let last = |text: &str, index| {
        let options = Values { wrap: true, ..Values::default() };
        let all = (0, text.len());
        let rows = build(text, 6, &options, &[], 0, all, (&[], &[]));
        last_place(&rows, index)
    };
    assert_eq!(last("abcd\tef\ngh\n", 0), 3);
    assert_eq!(last("abcd\tef\ngh\n", 1), 7);
    assert_eq!(last("abcdefgh\n", 0), 5);
}

/// The edge gives `<9b>` to two rows, or to three. The cursor is on the
/// first, but a tab keeps its last cell.
#[test]
fn the_cursor_on_a_cut_control_character_is_on_its_first_row() {
    let text = "abc\u{9b}d\n\tx\n";
    let options = Values { wrap: true, ..Values::default() };
    let on = |width, at| {
        let all = (0, text.len());
        let rows = build(text, width, &options, &[], 0, all, (&[], &[]));
        (drawn(&rows, at), containing(&rows, at))
    };
    assert_eq!(on(5, 3), (0, 1));
    assert_eq!(on(4, 3), (0, 1));
    assert_eq!(on(5, 5), (1, 1));
    assert_eq!(on(3, 3), (1, 2));
    let tab = on(5, 7);
    assert_eq!(tab.0, tab.1);
}

#[test]
fn the_first_place_of_a_row_is_behind_the_rest_of_a_control_character() {
    let first = |text: &str, width, index| {
        let options = Values { wrap: true, ..Values::default() };
        let all = (0, text.len());
        let rows = build(text, width, &options, &[], 0, all, (&[], &[]));
        first_place(&rows, index)
    };
    let text = "abc\u{9b}d\n\nx\n";
    assert_eq!(first(text, 5, 0), 0);
    assert_eq!(first(text, 5, 1), 5);
    // The rest of the character fills its row, so the next row has it.
    assert_eq!(first(text, 3, 2), 5);
    // Nothing is behind it in its line.
    assert_eq!(first("abc\u{9b}\n\nx\n", 5, 1), 6);
}
