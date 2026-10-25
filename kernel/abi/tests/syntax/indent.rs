use super::tokens::{opened, replace};
use super::{Error, Handle, Rd, Rig, decode, encode, view};

fn answer(
    rig: &Rig,
    h: Handle,
    line: u64,
    width: u32,
    tabstop: u32,
) -> Result<view::Indent, Error> {
    let args = view::IndentAt { line, width, tabstop };
    rig.exact(h, 6, &encode(&args)).map(|bytes| decode(&bytes).unwrap())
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
        ("indent-negative", "python", "py"),
        ("indent-auto", "rust", "rs"),
        ("indent-crlf", "rust", "txt"),
        ("indent-align", "c", "c"),
    ] {
        if all || stem == "rust" {
            corpus(rig, endpoint, source, stem, language, suffix);
        }
    }
    if all {
        cases(rig, endpoint, source);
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
    let raw = std::fs::read_to_string(dir.join(format!("{stem}.indents.tsv")))
        .unwrap();
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, language);
    for line in raw.lines() {
        check_line(rig, h, stem, line);
    }
    rig.close(h);
    replace(rig, source, &text, "");
}

pub fn check_line(rig: &Rig, h: Handle, stem: &str, line: &str) {
    let fields: Vec<_> = line.split('\t').collect();
    let row = fields[0].parse().unwrap();
    for (column, width, tabstop) in [(1, 4, 8), (2, 2, 4)] {
        let actual = answer(rig, h, row, width, tabstop);
        if fields[3] == "absent" {
            assert_eq!(actual, Err(Error::Unsupported));
            continue;
        }
        let actual = actual.unwrap_or_else(|error| {
            panic!("indent {stem} row={row} width={width}: {error:?}")
        });
        let wanted = fields[column].parse().unwrap();
        assert_eq!(actual.generation, 1);
        assert_eq!(
            actual.columns, wanted,
            "indent {stem} row={row} width={width} tabstop={tabstop}"
        );
    }
}

fn cases(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn f() {\n    x;\n}\n";
    read_case(
        rig,
        endpoint,
        source,
        "rust",
        text,
        &[
            (1, 4, 8, Ok(4)),
            (1, u32::MAX, u32::MAX, Ok(i64::from(u32::MAX))),
            (0, 0, 8, Err(Error::Invalid)),
            (0, 4, 0, Err(Error::Invalid)),
            (3, 4, 8, Err(Error::Invalid)),
            (u64::MAX, 4, 8, Err(Error::Invalid)),
        ],
    );
    read_case(
        rig,
        endpoint,
        source,
        "python",
        "break\n\n",
        &[(1, u32::MAX, 8, Ok(-i64::from(u32::MAX)))],
    );
    read_case(rig, endpoint, source, "rust", "", &[(0, 4, 8, Ok(0))]);
    metadata_cases(rig, endpoint, source, text);
    limits(rig, endpoint, source);
    selection(rig, endpoint, source);
}

fn metadata_cases(rig: &Rig, endpoint: Rd, source: Rd, text: &str) {
    read_case(rig, endpoint, source, "indent_empty", text, &[(1, 4, 8, Ok(0))]);
    read_case(
        rig,
        endpoint,
        source,
        "indent_kind_no",
        text,
        &[(1, 4, 8, Ok(0))],
    );
    read_case(
        rig,
        endpoint,
        source,
        "indent_kind_yes",
        text,
        &[(1, 4, 8, Ok(4))],
    );
    read_case(
        rig,
        endpoint,
        source,
        "indent_flags",
        "fn f() {}",
        &[(0, 4, 8, Ok(4))],
    );
    read_case(
        rig,
        endpoint,
        source,
        "indent_increment",
        "fn f() {\nfoo(a,\nb);\n}\n",
        &[(2, 4, 8, Ok(1))],
    );
    for name in ["indent_unknown", "indent_setting", "indent_bad_increment"] {
        read_case(
            rig,
            endpoint,
            source,
            name,
            text,
            &[(1, 4, 8, Err(Error::Unsupported))],
        );
    }
}

fn limits(rig: &Rig, endpoint: Rd, source: Rd) {
    let deep =
        format!("fn f() {{\n{}x\n{}}}\n", "(\n".repeat(300), ")\n".repeat(300));
    read_case(
        rig,
        endpoint,
        source,
        "rust",
        &deep,
        &[(301, 4, 8, Err(Error::NoSpace)), (0, 4, 8, Ok(0))],
    );
    read_case(
        rig,
        endpoint,
        source,
        "indent_work",
        &"a".repeat(250_000),
        &[(0, 4, 8, Err(Error::NoSpace))],
    );
    let matches = format!("{}struct S;", "fn f() {}\n".repeat(1000));
    read_case(
        rig,
        endpoint,
        source,
        "indent_limit",
        &matches,
        &[(0, 4, 8, Err(Error::NoSpace))],
    );
}

fn selection(rig: &Rig, endpoint: Rd, source: Rd) {
    let combined = "[\n1,\n\n2\n]\n";
    read_case(
        rig,
        endpoint,
        source,
        "indent_gap",
        combined,
        &[(2, 4, 8, Ok(0)), (3, 4, 8, Ok(4))],
    );
    replace(rig, source, "", combined);
    let h = opened(rig, endpoint, source, "indent_comments");
    let language: view::Language =
        decode(&rig.exact(h, 3, &encode(&2u64)).unwrap()).unwrap();
    assert_eq!(language.name, "jsdoc");
    assert_eq!(answer(rig, h, 1, 4, 8).unwrap().columns, 0);
    assert_eq!(answer(rig, h, 3, 4, 8).unwrap().columns, 0);
    rig.close(h);
    replace(rig, source, combined, "");
    read_case(
        rig,
        endpoint,
        source,
        "indent_missing",
        combined,
        &[(1, 4, 8, Err(Error::Unsupported)), (2, 4, 8, Ok(0))],
    );
}

fn read_case(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
    language: &str,
    text: &str,
    reads: &[(u64, u32, u32, Result<i64, Error>)],
) {
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, language);
    for &(row, width, tabstop, wanted) in reads {
        let actual = answer(rig, h, row, width, tabstop).map(|value| {
            assert_eq!(value.generation, 1);
            value.columns
        });
        assert_eq!(actual, wanted, "indent {language} row={row} width={width}");
    }
    rig.close(h);
    replace(rig, source, text, "");
}

pub fn fixtures(parser_dir: &std::path::Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    for (name, query) in [
        ("indent_empty", String::new()),
        (
            "indent_kind_no",
            concat!(
                "((function_item body: (block) @_body) @indent.begin ",
                "(#not-kind-eq? @_body \"block\"))"
            )
            .into(),
        ),
        (
            "indent_kind_yes",
            concat!(
                "((function_item body: (block) @_body) @indent.begin ",
                "(#kind-eq? @_body \"not_a_block\" \"block\"))"
            )
            .into(),
        ),
        (
            "indent_flags",
            concat!(
                "((function_item) @indent.begin ",
                "(#set! indent.immediate 0) ",
                "(#set! indent.start_at_same_line \"false\"))"
            )
            .into(),
        ),
        (
            "indent_increment",
            concat!(
                "((arguments) @indent.align ",
                "(#set! indent.open_delimiter \"(\") ",
                "(#set! indent.close_delimiter \")\") ",
                "(#set! indent.increment -2))"
            )
            .into(),
        ),
        ("indent_unknown", "(source_file) @indent.unknown".into()),
        (
            "indent_setting",
            "((source_file) @indent.begin (#set! indent.nope))".into(),
        ),
        (
            "indent_bad_increment",
            concat!(
                "((source_file) @indent.align ",
                "(#set! indent.increment \"bad\"))"
            )
            .into(),
        ),
        (
            "indent_work",
            format!(
                concat!(
                    "((source_file) @indent.begin ",
                    "(#contains? @indent.begin \"{}b\"))"
                ),
                "a".repeat(4096)
            ),
        ),
        (
            "indent_limit",
            concat!(
                "(source_file (function_item) @indent.begin ",
                "(struct_item) @_last)"
            )
            .into(),
        ),
        ("indent_gap", String::new()),
        ("indent_comments", String::new()),
        ("indent_missing", String::new()),
        ("indent_child", "(source_file) @indent.begin".into()),
        (
            "jsdoc",
            concat!(
                "((source_file) @indent.begin (#set! indent.immediate) ",
                "(#set! indent.start_at_same_line))"
            )
            .into(),
        ),
    ] {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("indents.scm"), query).unwrap();
        std::fs::write(path.join("highlights.scm"), "").unwrap();
    }
    injection_fixtures(&queries);
}

fn injection_fixtures(queries: &std::path::Path) {
    for (name, language) in [
        ("indent_gap", "indent_child"),
        ("indent_comments", "jsdoc"),
        ("indent_missing", "fipe"),
    ] {
        let query = format!(
            concat!(
                "((number) @injection.content ",
                "(#set! injection.language \"{language}\") ",
                "(#set! injection.combined))"
            ),
            language = language,
        );
        std::fs::write(queries.join(format!("{name}/injections.scm")), query)
            .unwrap();
    }
}
