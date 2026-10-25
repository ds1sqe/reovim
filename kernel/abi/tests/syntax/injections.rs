//! Injected trees remain source-relative, atomic and incremental.

use super::tokens::{expected, opened, replace, tokens};
use super::{Error, Handle, Rd, Rig, decode, encode, perf, view};

const DOCUMENT: &str = include_str!("corpus/injections.md");

fn language(rig: &Rig, h: Handle, at: usize) -> Result<view::Language, Error> {
    rig.exact(h, 3, &encode(&(at as u64))).map(|bytes| decode(&bytes).unwrap())
}

fn nodes(rig: &Rig, h: Handle, at: usize) -> view::Nodes {
    let bytes = rig.exact(h, 1, &encode(&(at as u64))).unwrap();
    let mut answer: view::Nodes = decode(&bytes).unwrap();
    // Incremental reuse may retain different valid parser states.
    for n in &mut answer.items {
        n.before = view::Expected { available: false, symbols: Vec::new() };
        n.after = view::Expected { available: false, symbols: Vec::new() };
    }
    answer
}

fn edit(
    rig: &Rig,
    h: Handle,
    generation: u64,
    at: usize,
    len: usize,
    text: &str,
) -> Result<u64, Error> {
    let args = view::Edit {
        base: generation,
        at: at as u64,
        len: len as u64,
        text: text.into(),
    };
    rig.call(h, view::hash(), 2, encode(&args))
        .map(|bytes| decode(&bytes).unwrap())
}

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd, fixtures: bool) {
    corpus(rig, endpoint, source);
    incremental(rig, endpoint, source);
    missing_and_macro(rig, endpoint, source);
    endpoints(rig, endpoint, source);
    resumed(rig, endpoint, source);
    continuous(rig, endpoint, source);
    if fixtures {
        custom(rig, endpoint, source);
    }
    if std::env::var_os("REOVIM_SYNTAX_TIMING").is_some() {
        timing(rig, endpoint, source);
    }
}

fn corpus(rig: &Rig, endpoint: Rd, source: Rd) {
    replace(rig, source, "", DOCUMENT);
    let h = opened(rig, endpoint, source, "markdown");
    for (text, wanted) in [
        ("Shared languages", "markdown_inline"),
        ("inline code", "markdown_inline"),
        ("café", "rust"),
        ("class=", "html"),
        ("imports", "json"),
        ("mime", "json"),
        ("[package]", "toml"),
        ("enabled", "json"),
        ("remains_host_text", "markdown"),
    ] {
        let answer = language(rig, h, DOCUMENT.find(text).unwrap()).unwrap();
        assert_eq!(answer.name, wanted, "{text}");
        assert_eq!(answer.generation, 1);
    }
    let rust = nodes(rig, h, DOCUMENT.find("café").unwrap());
    assert!(rust.items.iter().any(|n| n.kind == "function_item"));
    assert!(rust.items.iter().all(|n| n.kind != "fenced_code_block"));
    let wanted = expected(include_str!("corpus/injections.tsv"));
    for (from, to) in [(0, DOCUMENT.len()), (70, 160), (0, 0)] {
        let filtered: Vec<_> = wanted
            .iter()
            .filter(|c| {
                from != to && c.at < to as u64 && c.at + c.len > from as u64
            })
            .cloned()
            .collect();
        assert_eq!(
            tokens(rig, h, from as u64, to as u64).unwrap().items,
            filtered
        );
    }
    assert_eq!(language(rig, h, DOCUMENT.len() + 1), Err(Error::Invalid));
    rig.close(h);
    replace(rig, source, DOCUMENT, "");
}

fn same_tree(rig: &Rig, endpoint: Rd, source: Rd, h: Handle, text: &str) {
    let fresh = opened(rig, endpoint, source, "markdown");
    for at in 0..=text.len() {
        assert_eq!(nodes(rig, h, at).items, nodes(rig, fresh, at).items);
        assert_eq!(
            language(rig, h, at).unwrap().name,
            language(rig, fresh, at).unwrap().name,
        );
    }
    assert_eq!(
        tokens(rig, h, 0, text.len() as u64).unwrap().items,
        tokens(rig, fresh, 0, text.len() as u64).unwrap().items,
    );
    rig.close(fresh);
}

fn incremental(rig: &Rig, endpoint: Rd, source: Rd) {
    replace(rig, source, "", DOCUMENT);
    let h = opened(rig, endpoint, source, "markdown");
    tokens(rig, h, 0, 0).unwrap();
    let before = perf::snapshot(rig);
    let mut text = DOCUMENT.to_owned();
    let at = text.find("= 3").unwrap() + 2;
    let mut generation = edit(rig, h, 1, at, 1, "42").unwrap();
    nodes(rig, h, at);
    let after = perf::snapshot(rig);
    assert_eq!(after["fresh_parse.attempts"], before["fresh_parse.attempts"]);
    // The host tree and the Rust child reparse; every sibling is reused.
    assert_eq!(
        after["incremental_parse.attempts"],
        before["incremental_parse.attempts"] + 2,
    );
    text.replace_range(at..=at, "42");
    replace(rig, source, DOCUMENT, &text);
    same_tree(rig, endpoint, source, h, &text);
    for (find, replacement) in [
        ("not_installed", "json"),
        ("```rust", "rust"),
        ("rust\nfn", "```rust\nfn"),
        ("café", "变量"),
        ("\n```\n\n```html", "\n~~~\n\n```html"),
    ] {
        let at = text.find(find).unwrap();
        let old = text.clone();
        generation =
            edit(rig, h, generation, at, find.len(), replacement).unwrap();
        text.replace_range(at..at + find.len(), replacement);
        replace(rig, source, &old, &text);
        same_tree(rig, endpoint, source, h, &text);
    }
    rig.close(h);
    replace(rig, source, &text, "");
}

fn missing_and_macro(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "```not_installed\nplain\n```\n";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "markdown");
    let before = super::warnings(rig);
    let at = text.find("plain").unwrap();
    assert_eq!(language(rig, h, at).unwrap().name, "markdown");
    assert_eq!(language(rig, h, at).unwrap().name, "markdown");
    assert_eq!(super::warnings(rig), before);
    assert!(
        tokens(rig, h, 0, text.len() as u64)
            .unwrap()
            .items
            .iter()
            .any(|c| c.kind == "markup.raw.block")
    );
    rig.close(h);
    replace(rig, source, text, "fn main() { println!(\"hi\"); }\n");
    let h = opened(rig, endpoint, source, "rust");
    assert_eq!(language(rig, h, 20).unwrap().name, "rust");
    assert!(
        tokens(rig, h, 0, 30).unwrap().items.iter().any(|c| c.kind == "string")
    );
    rig.close(h);
    replace(rig, source, "fn main() { println!(\"hi\"); }\n", "");
}

fn endpoints(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "```rust\nfn f() {}";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "markdown");
    assert_eq!(language(rig, h, text.len()).unwrap().name, "rust");
    let closing = "\n```\n";
    edit(rig, h, 1, text.len(), 0, closing).unwrap();
    assert_eq!(language(rig, h, text.len() + 1).unwrap().name, "markdown");
    assert_eq!(
        language(rig, h, text.len() + closing.len()).unwrap().name,
        "markdown"
    );
    rig.close(h);
    replace(rig, source, text, "");
}

fn resumed(rig: &Rig, endpoint: Rd, source: Rd) {
    let mut text = String::from("```rust\nf\n");
    while text.len() < 80 * 1024 {
        text.push_str(include_str!("corpus/rust.rs"));
    }
    text.push_str("```\n");
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "markdown");
    let at = text.find("f\n").unwrap() + 1;
    edit(rig, h, 1, at, 0, "n").unwrap();
    let before = super::perf::snapshot(rig);
    let first = super::tokens::token_slice(rig, h, 0, 2000).unwrap();
    let range = view::Range { from: 0, to: 1 };
    assert_eq!(rig.call(h, view::hash(), 4, encode(&range)), Err(Error::Busy));
    assert_eq!(rig.call(h, view::hash(), 1, encode(&0u64)), Err(Error::Busy));
    let after = super::perf::snapshot(rig);
    assert_eq!(
        after["slice.attempts"] - before["slice.attempts"],
        1,
        "tokens, objects and node must share one slice window"
    );
    assert_eq!(first.generation, 2);
    assert!(!first.settled, "80 KiB parse must cross a slice");
    // Edit during a suspended parser; all later answers use the new generation.
    edit(rig, h, 2, at + 1, 0, "x").unwrap();
    text.insert_str(at, "nx");
    let mut frames = 0;
    loop {
        let answer = super::tokens::token_slice(rig, h, 0, 2000).unwrap();
        frames += 1;
        assert_eq!(answer.generation, 3);
        assert!(answer.items.iter().all(|c| c.at + c.len <= text.len() as u64));
        if answer.settled {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(frames < 1000, "snapshot parser did not resume");
    }
    println!("resumed forest settled_frames={frames} bytes={}", text.len());
    replace(rig, source, &text.replace("fnx\n", "f\n"), &text);
    let fresh = opened(rig, endpoint, source, "markdown");
    assert_eq!(
        tokens(rig, h, 0, 2000).unwrap().items,
        tokens(rig, fresh, 0, 2000).unwrap().items
    );
    for at in 0..=text.len() {
        assert_eq!(nodes(rig, h, at).items, nodes(rig, fresh, at).items);
    }
    rig.close(fresh);
    // Exact reads alone advance the same bounded parser slices.
    edit(rig, h, 3, at, 1, "m").unwrap();
    let range = view::Range { from: 0, to: 1 };
    let objects: view::Objects =
        decode(&rig.exact(h, 4, &encode(&range)).unwrap()).unwrap();
    assert_eq!(objects.generation, 4);
    edit(rig, h, 4, at, 1, "n").unwrap();
    assert_eq!(language(rig, h, at).unwrap().generation, 5);
    edit(rig, h, 5, at, 1, "x").unwrap();
    let mut calls = 0;
    loop {
        let began = std::time::Instant::now();
        let answer = rig.call(h, view::hash(), 1, encode(&(at as u64)));
        println!("exact_node_slice,{calls},{}", began.elapsed().as_nanos());
        calls += 1;
        assert!(calls < 1000);
        if answer == Err(Error::Busy) {
            std::thread::sleep(std::time::Duration::from_millis(1));
            continue;
        }
        let answer: view::Nodes = decode(&answer.unwrap()).unwrap();
        assert_eq!(answer.generation, 6);
        break;
    }
    rig.close(h);
    replace(rig, source, &text, "");
}

fn continuous(rig: &Rig, endpoint: Rd, source: Rd) {
    let mut text = String::from("```rust\n");
    while text.len() < 80 * 1024 {
        text.push_str(include_str!("corpus/rust.rs"));
    }
    text.push_str("```\n");
    let baseline = text.clone();
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "markdown");
    let cold = super::tokens::token_slice(rig, h, 0, 2000).unwrap();
    assert!(!cold.settled);
    assert_eq!(cold.items, [] as [view::Capture; 0]);
    let mut first_colour = None;
    for i in 0..200 {
        let (at, len, added) = if i % 4 == 3 {
            (text.find("// α\n").unwrap(), "// α\n".len(), "")
        } else {
            let probe = match i % 3 {
                0 => 8,
                1 => text.len() / 2,
                _ => text.len() - 4,
            };
            let probe = text.floor_char_boundary(probe);
            let at = text[..probe].rfind('\n').map_or(8, |at| at + 1);
            (at, 0, "// α\n")
        };
        edit(rig, h, i + 1, at, len, added).unwrap();
        text.replace_range(at..at + len, added);
        let start = std::time::Instant::now();
        let answer = super::tokens::token_slice(rig, h, 0, 2000).unwrap();
        println!("continuous_frame,{i},{}", start.elapsed().as_nanos());
        std::thread::sleep(std::time::Duration::from_millis(4));
        assert_eq!(answer.generation, i + 2);
        if !answer.items.is_empty() && first_colour.is_none() {
            first_colour = Some(i);
        }
        assert!(
            answer
                .items
                .iter()
                .all(|capture| capture.at + capture.len <= text.len() as u64)
        );
    }
    assert!(first_colour.is_some(), "continuous typing starved the cold parse");
    let mut settled_frames = 0;
    while !super::tokens::token_slice(rig, h, 0, 2000).unwrap().settled {
        settled_frames += 1;
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(settled_frames < 1000);
    }
    println!(
        "continuous_bound,colour={},settled={settled_frames}",
        first_colour.unwrap()
    );
    replace(rig, source, &baseline, &text);
    let fresh = opened(rig, endpoint, source, "markdown");
    assert_eq!(
        tokens(rig, h, 0, 2000).unwrap().items,
        tokens(rig, fresh, 0, 2000).unwrap().items
    );
    for at in [0, 8, text.len() / 2, text.len() - 5, text.len()] {
        assert_eq!(nodes(rig, h, at).items, nodes(rig, fresh, at).items);
        assert_eq!(
            language(rig, h, at).unwrap().name,
            language(rig, fresh, at).unwrap().name
        );
    }
    rig.close(h);
    rig.close(fresh);
    replace(rig, source, &text, "");
}

fn custom(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn f() {}";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "inject_self");
    assert_eq!(language(rig, h, 3).unwrap().name, "inject_self");
    assert_eq!(nodes(rig, h, 3).items[0].kind, "identifier");
    assert_eq!(
        tokens(rig, h, 0, text.len() as u64).unwrap().items,
        expected("3\t1\tvariable\t100\n")
    );
    rig.close(h);
    for name in ["inject_bad", "inject_bad_gsub"] {
        let h = opened(rig, endpoint, source, name);
        for _ in 0..2 {
            assert_eq!(tokens(rig, h, 0, 0), Err(Error::Unsupported));
        }
        rig.close(h);
    }
    replace(rig, source, text, "");
    late_parser(rig, endpoint, source);
    viewport_ignores_unrelated_queries(rig, endpoint, source);
    combined_gaps(rig, endpoint, source);
    bound(rig, endpoint, source, "inject_trees", &array(256), &array(257));
    bound(rig, endpoint, source, "inject_ranges", &array(4096), &array(4097));
    let nested = |depth| format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
    bound(rig, endpoint, source, "inject_depth", &nested(16), &nested(17));
    bound(rig, endpoint, source, "inject_work", "", &"a".repeat(40000));
}

fn viewport_ignores_unrelated_queries(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "```rust\nfn first() {}\n```\n\n```query_unknown\nbad\n```\n";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "markdown");
    let first = text.find("fn").unwrap() as u64;
    assert!(
        tokens(rig, h, first, first + 2)
            .unwrap()
            .items
            .iter()
            .any(|c| c.at == first
                && c.len == 2
                && c.kind == "keyword.function")
    );
    let bad = text.find("bad").unwrap();
    assert_eq!(language(rig, h, bad).unwrap().name, "query_unknown");
    assert_eq!(
        tokens(rig, h, bad as u64, (bad + 3) as u64),
        Err(Error::Unsupported)
    );
    rig.close(h);
    replace(rig, source, text, "");
}

fn late_parser(rig: &Rig, endpoint: Rd, source: Rd) {
    let parser_dir = std::path::PathBuf::from(
        std::env::var_os("REOVIM_SYNTAX_PARSER_DIR").unwrap(),
    );
    let path = parser_dir.join("late.so");
    if path.exists() {
        std::fs::remove_file(&path).unwrap();
    }
    replace(rig, source, "", "f");
    let h = opened(rig, endpoint, source, "inject_late");
    assert_eq!(language(rig, h, 0).unwrap().name, "inject_late");
    edit(rig, h, 1, 0, 1, "g").unwrap();
    assert_eq!(language(rig, h, 0).unwrap().name, "inject_late");
    std::fs::copy(parser_dir.join("fixture9.so"), &path).unwrap();
    let installed = opened(rig, endpoint, source, "late");
    rig.close(installed);
    edit(rig, h, 2, 0, 1, "h").unwrap();
    assert_eq!(language(rig, h, 0).unwrap().name, "late");
    assert_eq!(tokens(rig, h, 0, 1).unwrap().generation, 3);
    rig.close(h);
    replace(rig, source, "f", "");
}

fn combined_gaps(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = include_str!("corpus/combined.json");
    replace(rig, source, "", text);
    for (name, captures) in [
        ("inject_ranges", include_str!("corpus/combined.tsv")),
        ("inject_siblings", include_str!("corpus/combined_siblings.tsv")),
    ] {
        let h = opened(rig, endpoint, source, name);
        assert_eq!(language(rig, h, 1).unwrap().name, "rust");
        assert_eq!(language(rig, h, 2).unwrap().name, name);
        assert_eq!(tokens(rig, h, 2, 3).unwrap().items, []);
        assert_eq!(
            tokens(rig, h, 0, text.len() as u64).unwrap().items,
            expected(captures)
        );
        rig.close(h);
    }
    replace(rig, source, text, "");
}

fn array(count: usize) -> String {
    format!("[{}0]", "0,".repeat(count - 1))
}

fn bound(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
    name: &str,
    valid: &str,
    invalid: &str,
) {
    replace(rig, source, "", valid);
    let h = opened(rig, endpoint, source, name);
    let before = nodes(rig, h, 0);
    assert_eq!(edit(rig, h, 1, 0, valid.len(), invalid), Ok(2), "{name}");
    assert_eq!(tokens(rig, h, 0, 0), Err(Error::NoSpace), "{name}");
    assert_eq!(
        rig.call(h, view::hash(), 1, encode(&0_u64)),
        Err(Error::NoSpace),
        "sticky failure for {name}"
    );
    assert_eq!(language(rig, h, 0), Err(Error::NoSpace));
    assert_eq!(edit(rig, h, 2, 0, invalid.len(), valid), Ok(3));
    let recovered = nodes(rig, h, 0);
    assert_eq!(recovered.items, before.items, "recover {name}");
    assert_eq!(recovered.generation, 3);
    rig.close(h);
    replace(rig, source, valid, "");
}

pub fn fixtures(parser_dir: &std::path::Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    for (name, query) in [
        (
            "inject_late",
            concat!(
                "((identifier) @injection.content ",
                "(#set! injection.language \"late\"))"
            ),
        ),
        ("late", ""),
        (
            "inject_self",
            concat!(
                "((source_file) @injection.content ",
                "(#set! injection.self) (#set! injection.language \"json\") ",
                "(#set! injection.include-children))"
            ),
        ),
        ("inject_bad", "((identifier) @injection.content (#unknown!))"),
        (
            "inject_bad_gsub",
            concat!(
                "((identifier) @injection.language ",
                "(#gsub! @injection.language \"(.+)/(.+)\" \"%1\"))"
            ),
        ),
        (
            "inject_trees",
            concat!(
                "((number) @injection.content ",
                "(#set! injection.language \"rust\"))"
            ),
        ),
        ("inject_ranges", include_str!("corpus/combined.scm")),
        ("inject_siblings", include_str!("corpus/combined-siblings.scm")),
        (
            "inject_depth",
            concat!(
                "((document (array (_) @injection.content)) ",
                "(#set! injection.self) (#set! injection.include-children))"
            ),
        ),
        (
            "inject_work",
            concat!(
                "((source_file) @injection.content ",
                "(#lua-match? @injection.content \"^a*a*a*a*a*a*a*a*a*a*",
                "a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*b$\") ",
                "(#set! injection.language \"rust\"))"
            ),
        ),
    ] {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let highlight = if matches!(
            name,
            "inject_trees"
                | "inject_ranges"
                | "inject_depth"
                | "inject_siblings"
        ) {
            "(number) @number"
        } else {
            "(identifier) @variable"
        };
        std::fs::write(path.join("highlights.scm"), highlight).unwrap();
        std::fs::write(path.join("injections.scm"), query).unwrap();
    }
}

fn timing(rig: &Rig, endpoint: Rd, source: Rd) {
    let mut text =
        String::from("# README\n\n```rust\nfn timed() { let value = 1; }\n");
    let corpus = include_str!("corpus/rust.rs");
    while text.len() + corpus.len() + 4 < 40 * 1024 {
        text.push_str(corpus);
    }
    text.push_str("```\n");
    text.extend(std::iter::repeat_n(' ', 40 * 1024 - text.len()));
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "markdown");
    let at = text.find("= 1").unwrap() + 2;
    let reference = tokens(rig, h, 0, 4000).unwrap().items;
    let before = perf::snapshot(rig);
    let mut generation = 1;
    let mut edits = Vec::new();
    let mut queries = Vec::new();
    let mut combined = Vec::new();
    for i in 0..100 {
        let start = std::time::Instant::now();
        generation =
            edit(rig, h, generation, at, 1, if i % 2 == 0 { "2" } else { "1" })
                .unwrap();
        let edited = start.elapsed().as_nanos();
        if i == 0 {
            let after = perf::snapshot(rig);
            println!(
                concat!(
                    "injection_edit_stage incremental_ns={} fresh_ns={} ",
                    "query_ns={} queries={}"
                ),
                after["incremental_parse.total_ns"]
                    - before["incremental_parse.total_ns"],
                after["fresh_parse.total_ns"] - before["fresh_parse.total_ns"],
                after["query.total_ns"] - before["query.total_ns"],
                after["query.attempts"] - before["query.attempts"]
            );
        }
        let start = std::time::Instant::now();
        let answer = tokens(rig, h, 0, 4000).unwrap();
        let duration = start.elapsed().as_nanos();
        assert_eq!(answer.items, reference);
        assert_eq!(answer.generation, generation);
        assert_eq!(language(rig, h, at).unwrap().name, "rust");
        println!("injection_abi_sample,{i},{edited},{duration}");
        combined.push(edited + duration);
        edits.push(edited);
        queries.push(duration);
    }
    edits.sort_unstable();
    queries.sort_unstable();
    combined.sort_unstable();
    println!(
        "injection ABI edit ns p50={} p99={} max={}",
        edits[49], edits[98], edits[99]
    );
    println!(
        "injection ABI query ns p50={} p99={} max={}",
        queries[49], queries[98], queries[99]
    );
    println!(
        "injection ABI combined ns p50={} p99={} max={}",
        combined[49], combined[98], combined[99]
    );
    assert!(combined[99] < 16_000_000, "combined edit/query budget");
    assert!(edits[99] < 16_000_000);
    assert!(queries[99] < 16_000_000);
    rig.close(h);
    replace(rig, source, &text, "");
}
