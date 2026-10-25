use super::tokens::{opened, replace};
use super::{Error, Handle, Rd, Rig, decode, encode, view};

fn answer(
    rig: &Rig,
    h: Handle,
    from: u64,
    to: u64,
) -> Result<view::Folds, Error> {
    rig.exact(h, 5, &encode(&view::Range { from, to }))
        .map(|bytes| decode(&bytes).unwrap())
}

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd, all: bool) {
    for (stem, language, suffix) in [
        ("rust", "rust", "rs"),
        ("c", "c", "c"),
        ("lua", "lua", "lua"),
        ("python", "python", "py"),
        ("markdown", "markdown", "md"),
        ("markdown_inline", "markdown_inline", "md"),
        ("toml", "toml", "toml"),
        ("json", "json", "json"),
        ("fipe", "fipe", "fipe"),
        ("html", "html", "html"),
        ("injections", "markdown", "md"),
        ("folds", "markdown", "md"),
    ] {
        if all || stem == "rust" {
            corpus(rig, endpoint, source, stem, language, suffix);
        }
    }
    if all {
        limits(rig, endpoint, source);
        trim_and_gaps(rig, endpoint, source);
    }
}

fn corpus(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
    stem: &str,
    language: &str,
    suffix: &str,
) {
    let dir = super::root().join("kernel/abi/tests/syntax/corpus");
    let text =
        std::fs::read_to_string(dir.join(format!("{stem}.{suffix}"))).unwrap();
    let raw =
        std::fs::read_to_string(dir.join(format!("{stem}.folds.tsv"))).unwrap();
    let supported =
        std::fs::read_to_string(dir.join(format!("{stem}.fold-support.txt")))
            .unwrap();
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, language);
    let len = text.len() as u64;
    let full = answer(rig, h, 0, len);
    if supported == "absent\n" {
        assert_eq!(full, Err(Error::Unsupported));
    } else {
        let full = full.unwrap();
        assert_eq!(full.generation, 1);
        let expected: Vec<_> = raw
            .lines()
            .map(|line| {
                let (at, len) = line.split_once('\t').unwrap();
                view::Fold {
                    at: at.parse().unwrap(),
                    len: len.parse().unwrap(),
                }
            })
            .collect();
        assert_eq!(full.items, expected, "fold candidates: {stem}");
        ranges(rig, h, &expected, len);
        levels(
            &text,
            &full.items,
            &std::fs::read_to_string(
                dir.join(format!("{stem}.fold-levels.tsv")),
            )
            .unwrap(),
        );
    }
    assert_eq!(answer(rig, h, 1, 0), Err(Error::Invalid));
    assert_eq!(answer(rig, h, 0, len + 1), Err(Error::Invalid));
    rig.close(h);
    replace(rig, source, &text, "");
}

fn ranges(rig: &Rig, h: Handle, expected: &[view::Fold], len: u64) {
    let mut ranges = vec![(0, 0), (len, len), (1, 3), (len / 3, len / 2)];
    ranges.extend(expected.iter().step_by(30).take(10).map(|fold| {
        let at = fold.at + fold.len / 2;
        (at, at + 1)
    }));
    for (from, to) in ranges {
        let actual: view::Folds = decode(
            &rig.call(h, view::hash(), 5, encode(&view::Range { from, to }))
                .expect("a ready generation's cache must answer immediately"),
        )
        .unwrap();
        let wanted: Vec<_> = expected
            .iter()
            .filter(|fold| {
                from != to && fold.at < to && fold.at + fold.len > from
            })
            .cloned()
            .collect();
        assert_eq!(actual.items, wanted, "folds [{from},{to})");
    }
}

fn row_span(text: &str, fold: &view::Fold) -> (usize, usize) {
    let bytes = text.as_bytes();
    let from = usize::try_from(fold.at).unwrap();
    let to = usize::try_from(fold.at + fold.len).unwrap();
    assert!(from < to && to <= bytes.len());
    let row = |at| bytes[..at].split(|byte| *byte == b'\n').count() - 1;
    (row(from), row(to) - usize::from(bytes[to - 1] == b'\n'))
}

// Neovim v0.12.6 treesitter/_fold.lua derives window levels from candidates.
// This policy belongs to this oracle harness, never to the syntax Module.
fn derived(
    text: &str,
    items: &[view::Fold],
    minimum: usize,
    maximum: i64,
) -> Vec<String> {
    let rows = text.lines().count().max(1);
    let mut enter = vec![0i64; rows];
    let mut leave = vec![0i64; rows];
    let mut previous = None;
    for fold in items {
        let (from, to) = row_span(text, fold);
        if to - from + 1 > minimum && previous != Some((from, to)) {
            enter[from] += 1;
            leave[to] += 1;
            previous = Some((from, to));
        }
    }
    let (mut level, mut left) = (0, 0);
    (0..rows)
        .map(|row| {
            let mut open = enter[row] > 0;
            let mut adjusted = level - left + enter[row];
            let leaving = if open && leave[row] > 0 {
                adjusted -= leave[row];
                0
            } else {
                leave[row]
            };
            let clamped = if adjusted > maximum {
                open = false;
                maximum
            } else {
                adjusted
            };
            level = adjusted;
            left = leaving;
            format!("{}{clamped}", if open { ">" } else { "" })
        })
        .collect()
}

pub fn levels(text: &str, items: &[view::Fold], oracle: &str) {
    let expected: Vec<Vec<_>> =
        oracle.lines().map(|line| line.split('\t').collect()).collect();
    for (column, minimum, maximum) in [(1, 1, 20), (2, 0, 2)] {
        let wanted: Vec<_> = expected.iter().map(|line| line[column]).collect();
        assert_eq!(derived(text, items, minimum, maximum), wanted);
    }
}

fn limits(rig: &Rig, endpoint: Rd, source: Rd) {
    for (name, text, error) in [
        (
            "fold_many",
            format!("fn f() {{ let x = [{}0]; }}", "1,".repeat(4200)),
            Error::NoSpace,
        ),
        ("fold_work", "a".repeat(250_000), Error::NoSpace),
        (
            "fold_limit",
            format!("{}struct S;", "fn f() {}\n".repeat(1000)),
            Error::NoSpace,
        ),
        ("fold_unknown", "fn f() {}".into(), Error::Unsupported),
        ("fold_bad_trim", "fn f() {}".into(), Error::Unsupported),
        ("fold_group_trim", "fn a() {}\nfn b() {}".into(), Error::Unsupported),
    ] {
        let mut installed = text.as_str();
        replace(rig, source, "", &text);
        let h = opened(rig, endpoint, source, name);
        assert_eq!(answer(rig, h, 0, text.len() as u64), Err(error), "{name}");
        if name == "fold_many" {
            let at = text.find('1').unwrap() as u64;
            assert_eq!(answer(rig, h, at, at + 1), Err(Error::NoSpace));
            replace(rig, source, &text, "fn f() { let x = 1; }");
            let recovered = answer(rig, h, 0, 20).unwrap();
            assert!(recovered.generation > 1);
            assert_eq!(recovered.items, [view::Fold { at: 17, len: 1 }]);
            installed = "fn f() { let x = 1; }";
        }
        rig.close(h);
        replace(rig, source, installed, "");
    }
}

fn trim_and_gaps(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn café() {}\r\n \t\r\n\n";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "fold_trim");
    assert_eq!(
        answer(rig, h, 0, text.len() as u64).unwrap().items,
        [view::Fold { at: 0, len: "fn café() {}\r".len() as u64 }]
    );
    rig.close(h);
    replace(rig, source, text, "[1,2]\n");
    let h = opened(rig, endpoint, source, "fold_combined");
    assert_eq!(
        answer(rig, h, 2, 3).unwrap().items,
        [view::Fold { at: 1, len: 3 }],
        "whole candidate across an injection gap"
    );
    rig.close(h);
    replace(rig, source, "[1,2]\n", "");
}

pub fn fixtures(parser_dir: &std::path::Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    for (name, query) in [
        ("fold_many", "(integer_literal) @fold".into()),
        (
            "fold_work",
            format!(
                "((source_file) @fold (#contains? @fold \"{}b\"))",
                "a".repeat(4096)
            ),
        ),
        (
            "fold_limit",
            "(source_file (function_item) @fold (struct_item) @_last)".into(),
        ),
        ("fold_unknown", "((source_file) @fold (#unknown! @fold))".into()),
        (
            "fold_bad_trim",
            "((source_file) @fold (#trim! @fold 1 1 1 1))".into(),
        ),
        (
            "fold_group_trim",
            "(source_file (function_item)+ @fold (#trim! @fold))".into(),
        ),
        ("fold_trim", "((source_file) @fold (#trim! @fold))".into()),
        ("fold_raw", "(source_file) @fold".into()),
        ("fold_combined", String::new()),
    ] {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("folds.scm"), query).unwrap();
        std::fs::write(path.join("highlights.scm"), "").unwrap();
    }
    std::fs::write(queries.join("fold_combined/injections.scm"), concat!(
        "((number) @injection.content (#set! injection.language \"fold_raw\") ",
        "(#set! injection.combined))"
    )).unwrap();
}
