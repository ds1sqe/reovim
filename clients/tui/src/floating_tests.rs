use super::{overlay, styled};

#[test]
fn float_covers_cells_and_clears_both_halves_of_wide_boundaries() {
    let mut line = styled("a界b界c".into(), 1);
    overlay(&mut line, &styled("XY".into(), 2), 2);
    assert_eq!(line.text, "a XY界c");
    let mut line = styled("a界b界c".into(), 1);
    overlay(&mut line, &styled("X".into(), 2), 4);
    assert_eq!(line.text, "a界bX c");
    assert!(line.runs.iter().any(|run| run.style == 2));
}

#[test]
fn later_float_wins_and_preserves_utf8_run_positions() {
    let mut line = styled("abcdefgh".into(), 1);
    overlay(&mut line, &styled("界xy".into(), 2), 1);
    overlay(&mut line, &styled("Z".into(), 3), 3);
    assert_eq!(line.text, "a界Zyfgh");
    assert!(
        line.runs
            .iter()
            .any(|run| run.from == 4 && run.to == 5 && run.style == 3)
    );
}
