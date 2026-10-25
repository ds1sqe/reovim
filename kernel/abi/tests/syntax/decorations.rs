use super::tokens::{opened, replace};
use super::{Error, Handle, Rd, Rig, decode, encode, view};

const TEXT: &str = "# Heading\n\n```rust\nfn f() {}\n```\n\n**bold**\n";

fn read(
    rig: &Rig,
    h: Handle,
    from: u64,
    to: u64,
) -> Result<view::Decorations, Error> {
    rig.call(h, view::hash(), 7, encode(&view::Range { from, to }))
        .map(|bytes| decode(&bytes).unwrap())
}

fn ready(
    answer: Result<view::Decorations, Error>,
) -> Option<Result<view::Decorations, Error>> {
    if answer == Err(Error::Busy)
        || answer.as_ref().is_ok_and(|value| !value.settled)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
        return None;
    }
    Some(answer)
}

fn answer(
    rig: &Rig,
    h: Handle,
    from: u64,
    to: u64,
) -> Result<view::Decorations, Error> {
    (0..1000)
        .find_map(|_| ready(read(rig, h, from, to)))
        .expect("decorations did not settle")
}

fn capture(at: usize, len: usize, kind: &str) -> view::Decoration {
    view::Decoration { at: at as u64, len: len as u64, kind: kind.into() }
}

fn expected(text: &str) -> Vec<view::Decoration> {
    let fence = text.find("```rust").unwrap();
    let closing = text.rfind("```").unwrap();
    let strong = text.find("**bold**").unwrap();
    vec![
        capture(0, "# Heading\n".len(), "heading"),
        capture(0, "# ".len(), "marker"),
        capture(fence, closing + "```\n".len() - fence, "fence"),
        capture(fence, "```".len(), "marker"),
        capture(closing, "```".len(), "marker"),
        capture(strong, "**bold**".len(), "strong"),
        capture(strong, 1, "marker"),
        capture(strong + 1, 1, "marker"),
        capture(strong + "**bold".len(), 1, "marker"),
        capture(strong + "**bold*".len(), 1, "marker"),
    ]
}

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd, all: bool) {
    if !all {
        return;
    }
    replace(rig, source, "", TEXT);
    let h = opened(rig, endpoint, source, "markdown");
    let len = TEXT.len() as u64;
    let cold = read(rig, h, 0, len);
    assert!(cold == Err(Error::Busy) || cold.is_ok_and(|a| a.settled));
    let full = answer(rig, h, 0, len).unwrap();
    assert_eq!(full.generation, 1);
    assert_eq!(full.items, expected(TEXT));
    assert_eq!(answer(rig, h, 0, 0).unwrap().items, []);
    assert_eq!(answer(rig, h, 1, 2).unwrap().items, expected(TEXT)[..2]);
    let at = TEXT.find("fn ").unwrap() as u64 + 2;
    let inside = answer(rig, h, at, at + 1).unwrap();
    assert_eq!(inside.items, [expected(TEXT)[2].clone()]);
    assert_eq!(read(rig, h, 2, 1), Err(Error::Invalid));
    assert_eq!(read(rig, h, 0, len + 1), Err(Error::Invalid));
    provisional(rig, h);
    rig.close(h);
    replace(rig, source, TEXT, "");
    repeated(rig, endpoint, source);
    errors(rig, endpoint, source);
}

fn repeated(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn a() {}\nfn b() {}\n";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "deco_repeat");
    let second = text.find("fn b").unwrap();
    let a = capture(0, "fn a() {}".len(), "function");
    let b = capture(second, "fn b() {}".len(), "function");
    assert_eq!(
        answer(rig, h, 0, text.len() as u64).unwrap().items,
        [a, b.clone()]
    );
    assert_eq!(
        answer(rig, h, second as u64 + 1, second as u64 + 2).unwrap().items,
        [b]
    );
    rig.close(h);
    replace(rig, source, text, "");
}

fn provisional(rig: &Rig, h: Handle) {
    let _ = answer(rig, h, 0, TEXT.len() as u64).unwrap();
    let at = TEXT.find("f()").unwrap() as u64;
    let mut base = 1;
    let mut before = TEXT.to_owned();
    let mut pending_seen = false;
    for index in 0..16 {
        let (old, new) =
            if index % 2 == 0 { ("f", "新") } else { ("新", "f") };
        let changed =
            before.replacen(&format!("{old}()"), &format!("{new}()"), 1);
        let edit =
            view::Edit { base, at, len: old.len() as u64, text: new.into() };
        base = decode(&rig.call(h, view::hash(), 2, encode(&edit)).unwrap())
            .unwrap();
        let first = read(rig, h, 0, changed.len() as u64).unwrap();
        assert_eq!(first.generation, base);
        assert_eq!(first.items, expected(&changed));
        pending_seen |= !first.settled;
        let final_value = answer(rig, h, 0, changed.len() as u64).unwrap();
        assert_eq!(final_value.items, expected(&changed));
        assert!(final_value.settled);
        before = changed;
    }
    assert!(pending_seen, "shifted captures must be observable while pending");
}

fn errors(rig: &Rig, endpoint: Rd, source: Rd) {
    for (language, text, error) in [
        ("deco_missing", "fn f() {}".into(), Error::Unsupported),
        ("deco_bad", "fn f() {}".into(), Error::Unsupported),
        (
            "deco_many",
            format!("fn f() {{ let x = [{}0]; }}", "1,".repeat(4200)),
            Error::NoSpace,
        ),
        ("deco_work", "a".repeat(250_000), Error::NoSpace),
        (
            "deco_limit",
            format!("{}struct S;", "fn f() {}\n".repeat(1000)),
            Error::NoSpace,
        ),
    ] {
        let mut installed = text.as_str();
        replace(rig, source, "", &text);
        let h = opened(rig, endpoint, source, language);
        assert_eq!(
            answer(rig, h, 0, text.len() as u64),
            Err(error),
            "{language}"
        );
        if language == "deco_many" {
            let small = "fn f() { let x = 1; }";
            replace(rig, source, &text, small);
            let recovered = answer(rig, h, 0, small.len() as u64).unwrap();
            assert!(recovered.generation > 1);
            assert_eq!(
                recovered.items,
                [capture(small.find('1').unwrap(), 1, "number")]
            );
            installed = small;
        }
        rig.close(h);
        replace(rig, source, installed, "");
    }
    replace(rig, source, "", "fn f() {}");
    let h = opened(rig, endpoint, source, "deco_empty");
    let empty = answer(rig, h, 0, 9).unwrap();
    assert!(empty.settled);
    assert_eq!(empty.items, []);
    rig.close(h);
    replace(rig, source, "fn f() {}", "");
}

pub fn fixtures(parser_dir: &std::path::Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    for (name, query) in [
        ("deco_missing", None),
        ("deco_empty", Some(String::new())),
        ("deco_bad", Some("(not_a_rust_node) @bad".into())),
        ("deco_many", Some("(integer_literal) @number".into())),
        (
            "deco_repeat",
            Some("(source_file (function_item)+ @function)".into()),
        ),
        (
            "deco_work",
            Some(format!(
                "((source_file) @word (#contains? @word \"{}b\"))",
                "a".repeat(4096)
            )),
        ),
        (
            "deco_limit",
            Some(
                "(source_file (function_item) @function (struct_item) @_last)"
                    .into(),
            ),
        ),
    ] {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("highlights.scm"), "").unwrap();
        if let Some(query) = query {
            std::fs::write(path.join("decorations.scm"), query).unwrap();
        }
    }
}
