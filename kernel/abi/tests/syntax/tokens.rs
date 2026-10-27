use super::{Error, Handle, Rd, Rig, Rights, decode, encode, syntax, view};

pub fn replace(rig: &Rig, source: Rd, old: &str, new: &str) {
    let h = rig.open(source, Rights::WRITE);
    let edit = reovim_module_text::text::Edit {
        at: 0,
        len: old.len() as u64,
        text: new.into(),
    };
    rig.call(h, reovim_module_text::text::hash(), 0, encode(&edit)).unwrap();
    rig.close(h);
}

pub fn opened(rig: &Rig, endpoint: Rd, source: Rd, lang: &str) -> Handle {
    let h = rig.open(endpoint, Rights::WRITE);
    let args = syntax::Open { source, language: lang.into() };
    let rd = decode(
        &rig.call(h, syntax::hash(), 0, encode(&args))
            .unwrap_or_else(|error| panic!("{lang} open: {error:?}")),
    )
    .unwrap();
    rig.close(h);
    rig.open(rd, Rights::READ | Rights::WRITE)
}

pub fn tokens(
    rig: &Rig,
    h: Handle,
    from: u64,
    to: u64,
) -> Result<view::Tokens, Error> {
    for _ in 0..1000 {
        let answer = token_slice(rig, h, from, to)?;
        if answer.settled {
            return Ok(answer);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("syntax did not settle");
}

pub fn token_slice(
    rig: &Rig,
    h: Handle,
    from: u64,
    to: u64,
) -> Result<view::Tokens, Error> {
    rig.call(h, view::hash(), 0, encode(&view::Range { from, to }))
        .map(|bytes| decode(&bytes).unwrap())
}

pub fn expected(tsv: &str) -> Vec<view::Capture> {
    tsv.lines()
        .map(|line| {
            let mut fields = line.split('\t');
            view::Capture {
                at: fields.next().unwrap().parse().unwrap(),
                len: fields.next().unwrap().parse().unwrap(),
                kind: fields.next().unwrap().into(),
                priority: fields.next().unwrap().parse().unwrap(),
            }
        })
        .collect()
}

fn corpus(rig: &Rig, endpoint: Rd, source: Rd, language: &str) {
    let suffix = match language {
        "rust" => "rs",
        "c" => "c",
        "markdown" | "markdown_inline" => "md",
        "python" => "py",
        "lua" => "lua",
        "toml" => "toml",
        "json" => "json",
        "fipe" => "fipe",
        "html" => "html",
        _ => unreachable!(),
    };
    let dir = super::root().join("kernel/abi/tests/syntax/corpus");
    let text =
        std::fs::read_to_string(dir.join(format!("{language}.{suffix}")))
            .unwrap();
    let expected = expected(
        &std::fs::read_to_string(dir.join(format!("{language}.tsv"))).unwrap(),
    );
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, language);
    let len = text.len() as u64;
    for (from, to) in [(0, len), (0, 0), (len, len), (3, 4), (len / 3, len / 2)]
    {
        let answer = tokens(rig, h, from, to).unwrap();
        assert_eq!(answer.generation, 1);
        let wanted: Vec<_> = expected
            .iter()
            .filter(|c| from != to && c.at < to && c.at + c.len > from)
            .cloned()
            .collect();
        assert_eq!(answer.items, wanted, "{language} [{from},{to})");
    }
    assert_eq!(tokens(rig, h, 1, 0), Err(Error::Invalid));
    assert_eq!(tokens(rig, h, 0, len + 1), Err(Error::Invalid));
    assert_eq!(rig.call(h, view::hash(), 0, vec![0; 8]), Err(Error::Invalid));
    rig.close(h);
    replace(rig, source, &text, "");
}

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd, all: bool) {
    corpus(rig, endpoint, source, "rust");
    if all {
        for lang in [
            "c",
            "markdown",
            "markdown_inline",
            "python",
            "lua",
            "toml",
            "json",
            "fipe",
            "html",
        ] {
            corpus(rig, endpoint, source, lang);
        }
        custom_queries(rig, endpoint, source);
    }
    overflow_and_generation(rig, endpoint, source);
    if std::env::var_os("REOVIM_SYNTAX_TIMING").is_some() {
        timing(rig, endpoint, source);
    }
}

fn overflow_and_generation(rig: &Rig, endpoint: Rd, source: Rd) {
    let large = "// a comment\n".repeat(2100);
    replace(rig, source, "", &large);
    let h = opened(rig, endpoint, source, "rust");
    assert_eq!(tokens(rig, h, 0, large.len() as u64), Err(Error::NoSpace));
    let viewport = tokens(rig, h, 0, 1).unwrap();
    assert!(viewport.items.iter().any(|c| c.kind == "spell"));
    assert!(viewport.items.iter().any(|c| c.kind == "comment"));
    let edit = view::Edit { base: 1, at: 3, len: 1, text: "new".into() };
    rig.call(h, view::hash(), 2, encode(&edit)).unwrap();
    let updated = tokens(rig, h, 0, 1).unwrap();
    assert_eq!(updated.generation, 2);
    assert!(updated.items.iter().any(|c| c.len > viewport.items[0].len));
    // A token answer followed by nodes must retain enough answer storage.
    let bytes = rig.call(h, view::hash(), 1, encode(&3u64)).unwrap();
    let nodes: view::Nodes = decode(&bytes).unwrap();
    assert_eq!(nodes.items[0].kind, "line_comment");
    rig.close(h);
    replace(rig, source, &large, "");
}

fn custom_queries(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn café() {}";
    replace(rig, source, "", text);
    for (lang, reason) in [
        ("query_unknown", "unknown-predicate?"),
        ("query_bad_directive", "gsub!"),
        ("query_bad_pattern", "unsupported Lua/Vim pattern"),
        ("query_bad_vim", "unsupported Lua/Vim pattern"),
        ("query_nul", "embedded NUL"),
        ("query_cycle", "cyclic query inheritance"),
        ("query_priority_bad", "invalid capture priority"),
        ("query_priority_negative", "invalid capture priority"),
        ("query_priority_overflow", "invalid capture priority"),
        ("query_priority_missing", "invalid capture priority"),
    ] {
        refused(rig, endpoint, source, lang, reason);
    }
    let h = opened(rig, endpoint, source, "query_inherited");
    let answer = tokens(rig, h, 0, text.len() as u64).unwrap();
    assert_eq!(
        answer.items,
        expected(concat!(
            "0\t2\tkeyword\t100\n3\t5\tnospell\t100\n",
            "3\t5\tspell\t100\n3\t5\tvariable\t100\n",
        ))
    );
    rig.close(h);
    let h = opened(rig, endpoint, source, "query_duplicate");
    assert_eq!(
        tokens(rig, h, 0, 1).unwrap().items,
        expected("0\t2\tkeyword\t100\n0\t2\tkeyword\t100\n")
    );
    rig.close(h);
    let h = opened(rig, endpoint, source, "query_offset");
    let answer = tokens(rig, h, 0, text.len() as u64).unwrap();
    assert_eq!(answer.items, expected("2\t7\tstring\t100\n"));
    assert_eq!(tokens(rig, h, 2, 3).unwrap().items, answer.items);
    assert_eq!(tokens(rig, h, 8, 9).unwrap().items, answer.items);
    rig.close(h);
    replace(rig, source, text, "");
    priorities(rig, endpoint, source);
    predicates(rig, endpoint, source);
    limits(rig, endpoint, source);
}

fn refused(rig: &Rig, endpoint: Rd, source: Rd, lang: &str, reason: &str) {
    let before = super::warnings(rig);
    let h = opened(rig, endpoint, source, lang);
    assert_eq!(tokens(rig, h, 0, 1), Err(Error::Unsupported));
    assert_eq!(tokens(rig, h, 0, 1), Err(Error::Unsupported));
    rig.close(h);
    let after = super::warnings(rig);
    let new = after.iter().filter(|e| !before.contains(e));
    let messages: Vec<_> = new.map(reovim_sdk::log::Entry::text).collect();
    assert_eq!(messages.len(), 1, "one warning per refused language");
    assert!(messages[0].contains(reason), "{}", messages[0]);
}

fn priorities(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn foo() {}";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "query_priority");
    let answer = tokens(rig, h, 0, text.len() as u64).unwrap();
    assert_eq!(
        answer.items,
        expected(concat!(
            "3\t3\tcapture\t200\n3\t3\tcombined\t99\n3\t3\tlast\t91\n",
            "3\t3\tmax\t65535\n3\t3\tmin\t0\n3\t3\tspecial\t101\n",
            "3\t3\tvariable\t100\n",
        ))
    );
    rig.close(h);
    replace(rig, source, text, "");
}

fn predicates(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = "fn foo() { let bar = 1; }";
    replace(rig, source, "", text);
    let h = opened(rig, endpoint, source, "query_predicates");
    let answer = tokens(rig, h, 0, text.len() as u64).unwrap();
    assert_eq!(
        answer.items,
        expected(concat!(
            "3\t3\tancestor\t100\n3\t3\tany\t100\n3\t3\teq\t100\n",
            "3\t3\thas\t100\n3\t3\tlua\t100\n",
            "3\t3\tnotancestor\t100\n3\t3\tparent\t100\n3\t3\tvim\t100\n",
            "15\t3\tancestor\t100\n15\t3\tlacks\t100\n",
            "15\t3\tne\t100\n15\t3\tnone\t100\n",
            "15\t3\tnotlua\t100\n15\t3\tnotparent\t100\n15\t3\tnotvim\t100\n",
        ))
    );
    rig.close(h);
    replace(rig, source, text, "");
}

fn limits(rig: &Rig, endpoint: Rd, source: Rd) {
    let text = format!("{}struct Last;", "fn f() {}\n".repeat(300));
    replace(rig, source, "", &text);
    let h = opened(rig, endpoint, source, "query_limit");
    assert_eq!(tokens(rig, h, 0, text.len() as u64), Err(Error::NoSpace));
    rig.close(h);
    let h = opened(rig, endpoint, source, "query_contains_budget");
    assert_eq!(tokens(rig, h, 0, text.len() as u64), Err(Error::NoSpace));
    rig.close(h);
    replace(rig, source, &text, &"a".repeat(40000));
    let h = opened(rig, endpoint, source, "query_work");
    assert_eq!(tokens(rig, h, 0, 1), Err(Error::NoSpace));
    rig.close(h);
    replace(rig, source, &"a".repeat(40000), "");
    let many = format!("[{}0]", "0,".repeat(21845));
    replace(rig, source, "", &many);
    let h = opened(rig, endpoint, source, "query_many");
    assert_eq!(tokens(rig, h, 0, many.len() as u64), Err(Error::NoSpace));
    rig.close(h);
    replace(rig, source, &many, "");
}

#[test]
fn pattern_subset_is_bounded() {
    let root = super::root();
    let binary = std::env::temp_dir()
        .join(format!("reovim-pattern-{}", std::process::id()));
    let status = std::process::Command::new("cc")
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
        .arg("-I")
        .arg(root.join("modules/syntax"))
        .arg(root.join("modules/syntax/tests/pattern.c"))
        .arg(root.join("modules/syntax/pattern.c"))
        .arg("-o")
        .arg(&binary)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(std::process::Command::new(&binary).status().unwrap().success());
    std::fs::remove_file(binary).unwrap();
}

fn timing(rig: &Rig, endpoint: Rd, source: Rd) {
    let path = super::root().join("plugins/vim/src/lib.rs");
    let text = std::fs::read_to_string(&path).unwrap();
    let writer = rig.open(source, Rights::WRITE);
    let mut at = 0;
    for chunk in text.as_bytes().chunks(32768) {
        let edit = reovim_module_text::text::Edit {
            at,
            len: 0,
            text: std::str::from_utf8(chunk).unwrap().into(),
        };
        rig.call(writer, reovim_module_text::text::hash(), 0, encode(&edit))
            .unwrap();
        at += chunk.len() as u64;
    }
    rig.close(writer);
    let h = opened(rig, endpoint, source, "rust");
    let from = text.find("fn key(").unwrap_or(text.len() / 2) as u64;
    let to = (from + 4000).min(text.len() as u64);
    let reference = tokens(rig, h, from, to).unwrap();
    assert_ne!(reference.items, [] as [view::Capture; 0]);
    eprintln!(
        "syntax_query_workload path={} bytes={at} range={from}..{to}",
        path.display()
    );
    for sample in 0..100 {
        let started = std::time::Instant::now();
        let answer = tokens(rig, h, from, to).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(answer, reference);
        eprintln!("syntax_query_sample {sample} {}", elapsed.as_nanos());
        assert!(elapsed < std::time::Duration::from_millis(16));
    }
    rig.close(h);
    replace(rig, source, &text, "");
}

pub fn capture_kind_bound(path: &std::path::Path, parser: &std::path::Path) {
    let root = super::root();
    let binary = path.with_file_name("token-bound");
    let status = std::process::Command::new("cc")
        .args(["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-pthread"])
        .args(["-Wall", "-Wextra", "-Werror"])
        .arg("-I")
        .arg(root.join("kernel/abi/include"))
        .arg("-I")
        .arg(root.join("modules/syntax/vendor/tree-sitter/include"))
        .arg(root.join("modules/syntax/tests/tokens.c"))
        .arg(path)
        .arg("-ldl")
        .arg("-o")
        .arg(&binary)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        std::process::Command::new(&binary)
            .arg(parser.join("rust.so"))
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_file(binary).unwrap();
}
