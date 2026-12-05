use super::{at, common, runs, scene, sgr, style, typed, window};
use reovim_client_api::windows::windows;
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

#[test]
fn clipping_rust_delimiters_preserves_their_depth() {
    let name = "clipped::clipping_rust_delimiters_preserves_their_depth";
    if common::parent(name) {
        return;
    }
    // The split is both a source line boundary and the new viewport top.
    let cases = [
        (
            "index_expression",
            "fn f() {\n let _ = values[\n",
            "   0 +\n   id(1)\n ];\n}\n",
            "(1)",
            sgr::RAINBOW3,
        ),
        (
            "index_receiver",
            "fn f() {\n let _ = make(\n",
            "   id(1)\n )[0];\n}\n",
            "(1)",
            sgr::RAINBOW3,
        ),
        (
            "macro_definition",
            "macro_rules! m {\n",
            " () => {};\n}\n",
            "()",
            sgr::RAINBOW2,
        ),
        (
            "token_tree_pattern",
            "macro_rules! m { (\n",
            "[tag]\n ) => {};\n}\n",
            "[tag]",
            sgr::RAINBOW3,
        ),
        (
            "token_repetition_pattern",
            "macro_rules! m { ($(\n",
            " [$x:ident]\n )*) => {}; }\n",
            "[$x:",
            sgr::RAINBOW4,
        ),
        (
            "token_repetition",
            "macro_rules! m { ($x:ident) => { $(\n",
            " [$x]\n )* }; }\n",
            "[$x]",
            sgr::RAINBOW4,
        ),
        (
            "visibility_modifier",
            "pub(\n",
            " crate\n) fn f() {}\n",
            ") fn",
            sgr::RAINBOW1,
        ),
        ("unit_type", "fn f(x: (\n", ")) {}\n", "))", sgr::RAINBOW2),
        (
            "unit_expression",
            "fn f() { let _ = (\n",
            "); }\n",
            ");",
            sgr::RAINBOW2,
        ),
    ];
    for (rule, prefix, body, mark, expected) in cases {
        let (full, clipped) = scroll(rule, prefix, body, mark);
        assert_eq!(full, Some(expected), "{rule}");
        assert_eq!(clipped, full, "{rule}");
    }
}

#[test]
fn clipped_matcher_whitespace_seeds_from_the_injected_tree() {
    let name = concat!(
        "clipped::",
        "clipped_matcher_whitespace_seeds_from_the_injected_tree"
    );
    if common::parent(name) {
        return;
    }
    let (full, clipped) = scroll(
        "matcher-injection",
        "macro_rules! m { (\n",
        " [tag]\n ) => {};\n}\n",
        "[tag]",
    );
    assert_eq!(full, Some(sgr::RAINBOW3));
    assert_eq!(clipped, Some(sgr::RAINBOW2));
}

fn scroll(
    rule: &str,
    prefix: &str,
    body: &str,
    mark: &str,
) -> (Option<u64>, Option<u64>) {
    let source = String::from(prefix) + body + &"// pad\n".repeat(35);
    let (_rig, host, mut tui) = scene(rule, "one.rs", &source);
    let position = at(&source, mark);
    let full = style(&runs(&host, &mut tui, 0, source.len()), position);
    typed(&mut tui, &format!("{}Gzt", prefix.lines().count() + 1));
    let clipped = style(&runs(&host, &mut tui, 0, source.len()), position);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let facts = windows::Call(&mut (&ctx as &dyn Calls), h)
        .facts(window(&host, 0))
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(facts.segments[0].from, prefix.len() as u64, "{rule}");
    (full, clipped)
}

#[test]
fn clipped_prefix_and_visible_brackets_share_one_budget() {
    let name = "clipped::clipped_prefix_and_visible_brackets_share_one_budget";
    if common::parent(name) {
        return;
    }
    let prefix = "g()+".repeat(255);
    let mut source =
        format!("fn f() {{\n let _ = values[{prefix}\n id(1)];\n}}\n");
    source.push_str(&"// pad\n".repeat(35));
    let (_rig, host, mut tui) = scene("clip-budget", "one.rs", &source);
    typed(&mut tui, "3Gzt");
    let items = runs(&host, &mut tui, 0, source.len());
    let opener = at(&source, "(1)");
    // The index opener and 255 pairs leave room for just this opener.
    assert_eq!(style(&items, opener), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, opener + 2), None);
}
