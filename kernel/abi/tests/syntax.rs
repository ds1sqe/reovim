#![allow(unsafe_code)]
//! The real cc-only syntax payload, driven through the native ABI.

use std::cell::Cell;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Weak};

use reovim_host::native;
use reovim_kernel_abi::{RvModule, boot_with_jobs};
use reovim_kernel_interface::{
    Caller, Error, Handle, Hash, Op, Out, Rd, Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use reovim_module_text::open;
use reovim_sdk::{decode, encode};
use reovim_syntax_api::{syntax, view};

#[path = "syntax/corpus.rs"]
mod corpus;
#[path = "syntax/decorations.rs"]
mod decorations;
#[path = "syntax/folds.rs"]
mod folds;
#[path = "syntax/indent.rs"]
mod indent;
#[path = "syntax/injections.rs"]
mod injections;
#[path = "syntax/lifetime.rs"]
mod lifetime;
#[path = "syntax/objects.rs"]
mod objects;
#[path = "syntax/pairs.rs"]
mod pairs;
#[path = "syntax/perf.rs"]
mod perf;
#[path = "syntax/tokens.rs"]
mod tokens;
#[path = "syntax/views.rs"]
mod views;

type Entry = unsafe extern "C" fn() -> *const RvModule;

struct Rig {
    kernel: Kernel,
    caller: Caller,
    seq: Cell<u64>,
}

impl Rig {
    fn submit(&self, op: Op) -> Result<Out, Error> {
        self.seq.set(self.seq.get() + 1);
        match self.kernel.submit(self.caller, self.seq.get(), op) {
            Reply::Ready(result) => result,
            other @ Reply::Pending(_) => panic!("unexpected {other:?}"),
        }
    }

    fn resolve(&self, path: &str) -> Result<Rd, Error> {
        path.split('/').filter(|n| !n.is_empty()).try_fold(ROOT, |rd, n| {
            match self.submit(Op::Lookup { rd, name: n.into() })? {
                Out::Rd(rd) => Ok(rd),
                other => panic!("{other:?}"),
            }
        })
    }

    fn open(&self, rd: Rd, rights: Rights) -> Handle {
        let Out::Handle(h) = self.submit(Op::Open { rd, rights }).unwrap()
        else {
            panic!("open")
        };
        h
    }

    fn call(
        &self,
        h: Handle,
        api: Hash,
        method: u16,
        input: Vec<u8>,
    ) -> Result<Vec<u8>, Error> {
        match self.submit(Op::Call { h, api, method, input })? {
            Out::Bytes(bytes) => Ok(bytes),
            other => panic!("{other:?}"),
        }
    }

    fn exact(
        &self,
        h: Handle,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        (0..1000)
            .find_map(|_| {
                let answer =
                    self.call(h, view::hash(), method, input.to_owned());
                exact_answer(answer)
            })
            .expect("exact syntax read did not settle")
    }

    fn close(&self, h: Handle) {
        assert_eq!(self.submit(Op::Close { h }), Ok(Out::Unit));
    }
}

fn exact_answer(
    answer: Result<Vec<u8>, Error>,
) -> Option<Result<Vec<u8>, Error>> {
    if answer == Err(Error::Busy) {
        std::thread::sleep(std::time::Duration::from_millis(1));
        return None;
    }
    Some(answer)
}

fn build(path: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let status = Command::new(root.join("modules/syntax/build"))
        .arg(path)
        .status()
        .expect("syntax build");
    assert!(status.success());
}

fn empty_buffer(rig: &Rig) -> Rd {
    let booted = reovim_module_text::boot("");
    rig.kernel.load("text", booted.module, booted.drivers).unwrap();
    let h = rig.open(rig.resolve("/module/text/open").unwrap(), Rights::WRITE);
    let rd = decode(&rig.call(h, open::hash(), 1, vec![]).unwrap()).unwrap();
    rig.close(h);
    rd
}

fn check_view(rig: &Rig, rd: Rd, language: &str) {
    let Out::Info(info) = rig.submit(Op::Info { rd }).unwrap() else {
        panic!("view metadata")
    };
    assert!(info.apis.contains(&view::hash()));
    let rights = Rights::READ | Rights::WRITE;
    let h = rig.open(rd, rights);
    let second = rig.open(rd, rights);
    let hash = view::hash();
    let range = view::Range { from: 0, to: 0 };
    let edit = view::Edit { base: 1, at: 0, len: 0, text: String::new() };
    let result = tokens::tokens(rig, h, 0, 0);
    if language == "fixture9" {
        assert_eq!(result, Err(Error::Unsupported));
    } else {
        let empty = result.unwrap();
        assert_eq!(empty.generation, 1);
        assert_eq!(empty.items, [] as [view::Capture; 0]);
    }
    let nodes: view::Nodes =
        decode(&rig.call(h, hash, 1, encode(&0u64)).unwrap()).unwrap();
    assert_eq!(nodes.generation, 1);
    let actual: view::Language =
        decode(&rig.call(h, hash, 3, encode(&0u64)).unwrap()).unwrap();
    assert_eq!(actual.generation, 1);
    assert_eq!(actual.name, language);
    assert_eq!(rig.call(h, hash, 3, encode(&1u64)), Err(Error::Invalid));
    let objects = rig.exact(h, 4, &encode(&range));
    if matches!(language, "fipe" | "markdown_inline" | "fixture9") {
        assert_eq!(objects, Err(Error::Unsupported));
    } else {
        let objects: view::Objects = decode(&objects.unwrap()).unwrap();
        assert_eq!(objects.items, [] as [view::Object; 0]);
    }
    let folds = rig.exact(h, 5, &encode(&range));
    if matches!(language, "fipe" | "markdown_inline" | "fixture9") {
        assert_eq!(folds, Err(Error::Unsupported));
    } else {
        let folds: view::Folds = decode(&folds.unwrap()).unwrap();
        assert_eq!(folds.generation, 1);
        assert_eq!(folds.items, [] as [view::Fold; 0]);
    }
    let indent = view::IndentAt { line: 0, width: 4, tabstop: 8 };
    let advice = rig.exact(h, 6, &encode(&indent));
    if matches!(language, "fipe" | "markdown_inline" | "fixture9") {
        assert_eq!(advice, Err(Error::Unsupported));
    } else {
        let advice: view::Indent = decode(&advice.unwrap()).unwrap();
        assert_eq!(advice, view::Indent { generation: 1, columns: 0 });
    }
    assert_eq!(rig.call(h, hash, 2, encode(&edit)), Ok(encode(&1u64)));
    assert_eq!(
        rig.submit(Op::Read { h, at: 0, len: 1 }),
        Err(Error::Unsupported)
    );
    assert_eq!(
        rig.submit(Op::Write { h, at: 0, bytes: vec![] }),
        Err(Error::Unsupported)
    );
    assert_eq!(rig.kernel.unload("syntax"), Err(Error::Busy));
    rig.close(h);
    assert_eq!(rig.call(second, hash, 1, encode(&0u64)), Ok(encode(&nodes)));
    rig.close(second);
    assert_eq!(rig.submit(Op::Info { rd }), Err(Error::Invalid));
}

fn native_module(
    path: &Path,
) -> (String, reovim_kernel_interface::Booted, Weak<native::Library>) {
    let library = Arc::new(native::load(path.to_str().unwrap()).unwrap());
    let entry = native::entry(&library).unwrap();
    let binder = native::symbol(&library, c"rv_module_bind_jobs").unwrap();
    // SAFETY: this test built both exports from the in-tree C payload.
    let entry: Entry = unsafe { std::mem::transmute(entry) };
    let binder: reovim_kernel_abi::work::BindJobs =
        unsafe { std::mem::transmute(binder) };
    let weak = Arc::downgrade(&library);
    let (name, booted) =
        unsafe { boot_with_jobs(entry(), library, binder, None) }.unwrap();
    (name, booted, weak)
}

fn released(weak: &Weak<native::Library>) {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    while weak.upgrade().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "native jobs must eventually release the library"
        );
        std::thread::yield_now();
    }
}

fn loaded_round(rig: &Rig, path: &Path, source: Rd, missing: bool) {
    let (name, booted, weak) = native_module(path);
    assert_eq!(name, "syntax");
    rig.kernel.load(&name, booted.module, booted.drivers).unwrap();
    perf::reset(rig);
    let endpoint = rig.resolve("/module/syntax/open").unwrap();
    if missing {
        missing_parser(rig, endpoint, source);
        assert_eq!(rig.kernel.unload("syntax"), Ok(()));
        released(&weak);
        return;
    }
    if std::env::var_os("REOVIM_SYNTAX_CORPUS_CHECK").is_some() {
        corpus::journey(rig, endpoint, source);
        assert_eq!(rig.kernel.unload("syntax"), Ok(()));
        released(&weak);
        return;
    }
    let selected = std::env::var("REOVIM_SYNTAX_TEST_LANGUAGE").ok();
    let names = selected.as_deref().map_or_else(
        || {
            vec![
                "rust",
                "c",
                "markdown",
                "markdown_inline",
                "python",
                "lua",
                "toml",
                "json",
                "fipe",
                "html",
                "fixture9",
            ]
        },
        |name| vec![name],
    );
    let mut previous = None;
    for language in names {
        let h = rig.open(endpoint, Rights::WRITE);
        let args = syntax::Open { source, language: language.into() };
        let bytes = rig.call(h, syntax::hash(), 0, encode(&args)).unwrap();
        let rd: Rd = decode(&bytes).unwrap();
        assert_ne!(Some(rd), previous, "each open is independent");
        previous = Some(rd);
        rig.close(h);
        check_view(rig, rd, language);
    }
    if selected.as_deref().is_none_or(|name| name == "rust") {
        if selected.is_none() {
            corpus::journey(rig, endpoint, source);
        }
        indent::journeys(rig, endpoint, source, selected.is_none());
        folds::journeys(rig, endpoint, source, selected.is_none());
        decorations::journeys(rig, endpoint, source, selected.is_none());
        views::journeys(rig, endpoint, source);
        if selected.is_none() {
            pairs::journeys(rig, endpoint, source);
        }
        tokens::journeys(rig, endpoint, source, selected.is_none());
        objects::journeys(rig, endpoint, source, selected.is_none());
        perf::journey(rig, endpoint, source);
        injections::journeys(rig, endpoint, source, selected.is_none());
    }
    let h = rig.open(endpoint, Rights::WRITE);
    invalid_names(rig, h, source);
    let args = syntax::Open { source, language: "unknown".into() };
    assert_eq!(
        rig.call(h, syntax::hash(), 0, encode(&args)),
        Err(Error::Unsupported)
    );
    assert_eq!(rig.call(h, syntax::hash(), 0, vec![]), Err(Error::Invalid));
    // Leave one view unopened to exercise module-stop cleanup.
    let args = syntax::Open {
        source,
        language: selected.as_deref().unwrap_or("rust").into(),
    };
    rig.call(h, syntax::hash(), 0, encode(&args)).unwrap();
    rig.close(h);
    assert_eq!(rig.kernel.unload("syntax"), Ok(()));
    assert_eq!(rig.resolve("/module/syntax"), Err(Error::Invalid));
    released(&weak);
}

fn log_entries(rig: &Rig) -> Vec<reovim_sdk::log::Entry> {
    let h = rig.open(rig.resolve("/sys/log").unwrap(), Rights::READ);
    let Out::Bytes(bytes) =
        rig.submit(Op::Read { h, at: 1, len: 1 << 20 }).unwrap()
    else {
        panic!("dmesg bytes")
    };
    rig.close(h);
    reovim_sdk::log::parse(&bytes)
}

fn warnings(rig: &Rig) -> Vec<reovim_sdk::log::Entry> {
    log_entries(rig).into_iter().filter(|entry| entry.level == 4).collect()
}

fn invalid_names(rig: &Rig, h: Handle, source: Rd) {
    let before = log_entries(rig);
    for language in ["../x", "A", "rust/x", "Rust", "rust\0", "", "rust "] {
        let args = syntax::Open { source, language: language.into() };
        assert_eq!(
            rig.call(h, syntax::hash(), 0, encode(&args)),
            Err(Error::Invalid)
        );
    }
    assert_eq!(log_entries(rig), before, "invalid names do not try loading");
}

fn missing_parser(rig: &Rig, endpoint: Rd, source: Rd) {
    let h = rig.open(endpoint, Rights::WRITE);
    let args = syntax::Open { source, language: "rust".into() };
    assert_eq!(
        rig.call(h, syntax::hash(), 0, encode(&args)),
        Err(Error::Unsupported)
    );
    rig.close(h);
    let entries = log_entries(rig);
    let diagnostic = entries
        .iter()
        .find(|entry| {
            entry
                .text()
                .starts_with("syntax.open: no usable parser for rust at ")
        })
        .expect("parser diagnostic in dmesg");
    assert_eq!(diagnostic.level, 6);
    assert!(diagnostic.text().contains("rust"));
    assert!(diagnostic.text().contains("scripts/syntax-install.sh rust"));
    let dir = std::env::var("REOVIM_SYNTAX_TEST_EXPECT_DIR").unwrap();
    assert!(diagnostic.text().contains(&format!("{dir}/rust.so")));
}

fn child(path: &Path, missing: bool) {
    // Keep C static storage resident across module reloads and Kernels.
    let _resident = native::load(path.to_str().unwrap()).unwrap();
    child_kernel(path, missing);
    child_kernel(path, missing);
}

fn unload_compiling(rig: &Rig, path: &Path, source: Rd) {
    let (name, booted, weak) = native_module(path);
    rig.kernel.load(&name, booted.module, booted.drivers).unwrap();
    let h =
        rig.open(rig.resolve("/module/syntax/open").unwrap(), Rights::WRITE);
    let args = syntax::Open { source, language: "rust".into() };
    let rd: Rd =
        decode(&rig.call(h, syntax::hash(), 0, encode(&args)).unwrap())
            .unwrap();
    rig.close(h);
    let began = std::time::Instant::now();
    assert_eq!(rig.kernel.unload("syntax"), Ok(()));
    println!("unload_pending_query_ns={}", began.elapsed().as_nanos());
    assert_eq!(rig.submit(Op::Info { rd }), Err(Error::Invalid));
    released(&weak);
}

fn child_kernel(path: &Path, missing: bool) {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let caller = kernel.caller_new();
    let rig = Rig { kernel, caller, seq: Cell::new(0) };
    let source = empty_buffer(&rig);
    if !missing {
        unload_compiling(&rig, path, source);
    }
    loaded_round(&rig, path, source, missing);
    loaded_round(&rig, path, source, missing);
    let h = rig.open(source, Rights::READ);
    assert_eq!(
        rig.submit(Op::Read { h, at: 0, len: 1 }),
        Ok(Out::Bytes(vec![]))
    );
    rig.close(h);
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn installer(parser_dir: &Path, cache: &Path) -> Command {
    let mut command = Command::new(root().join("scripts/syntax-install.sh"));
    command.env("REOVIM_SYNTAX_MODULE", cache.join("syntax.rvm"));
    command.env("REOVIM_SYNTAX_PARSER_DIR", parser_dir);
    command.env("REOVIM_SYNTAX_CACHE_DIR", cache);
    command
}

fn run_child(path: &Path, parser_dir: &Path, missing: bool, xdg: bool) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "syntax_loads_languages_retires_views_and_reloads",
        "--nocapture",
    ]);
    command.env("REOVIM_SYNTAX_TEST_LIBRARY", path);
    command.env("REOVIM_PERF_PROBES", "all");
    command.env("REOVIM_SYNTAX_TEST_MISSING", if missing { "1" } else { "0" });
    command.env("REOVIM_SYNTAX_TEST_EXPECT_DIR", parser_dir);
    if xdg {
        command.env_remove("REOVIM_SYNTAX_PARSER_DIR");
        command.env("XDG_DATA_HOME", parser_dir.ancestors().nth(3).unwrap());
    } else {
        command.env("REOVIM_SYNTAX_PARSER_DIR", parser_dir);
    }
    assert!(command.status().unwrap().success());
}

fn stub(dir: &Path, name: &str) {
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\nexit 99\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .unwrap();
}

fn installation(dir: &Path, parser_dir: &Path) {
    let languages = [
        "rust",
        "c",
        "markdown",
        "markdown_inline",
        "python",
        "lua",
        "toml",
        "json",
        "fipe",
        "html",
    ];
    let cache = root().join("target/syntax/sources");
    assert!(
        installer(parser_dir, &cache)
            .args(languages)
            .status()
            .unwrap()
            .success()
    );
    let tools = dir.join("tools");
    std::fs::create_dir(&tools).unwrap();
    stub(&tools, "curl");
    stub(&tools, "tree-sitter");
    let path = std::env::var_os("PATH").unwrap();
    let mut paths = vec![tools];
    paths.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(paths).unwrap();
    // Warm parsers need no network or generator; the payload is rebuilt.
    assert!(
        installer(parser_dir, &cache)
            .args(languages)
            .env("PATH", &path)
            .status()
            .unwrap()
            .success()
    );
    plugin_queries(parser_dir, &cache, &path);
    let info = parser_dir.parent().unwrap().join("parser-info");
    std::fs::write(info.join("rust.revision"), "obsolete\n").unwrap();
    std::fs::write(parser_dir.join("rust.so"), "broken parser").unwrap();
    let query =
        parser_dir.parent().unwrap().join("queries/rust/highlights.scm");
    std::fs::remove_file(&query).unwrap();
    assert!(
        installer(parser_dir, &cache)
            .arg("rust")
            .env("PATH", &path)
            .status()
            .unwrap()
            .success()
    );
    assert!(query.is_file(), "reinstallation restores missing queries");
    assert!(info.join("rust.licences/NOTICE").is_file());
    let pinned = include_str!("../../../modules/syntax/parsers.tsv")
        .lines()
        .find(|line| line.starts_with("rust\t"))
        .unwrap()
        .split('\t')
        .nth(2)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(info.join("rust.revision")).unwrap().trim(),
        pinned
    );
    let offline = installer(&dir.join("offline/parser"), &dir.join("empty"))
        .arg("rust")
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(!offline.status.success());
    assert!(
        String::from_utf8_lossy(&offline.stderr)
            .contains("offline use needs cached source")
    );
}

fn plugin_queries(parser_dir: &Path, cache: &Path, path: &std::ffi::OsStr) {
    let site = parser_dir.parent().unwrap();
    let installed = site.join("queries/markdown/decorations.scm");
    std::fs::remove_file(&installed).unwrap();
    assert!(
        installer(parser_dir, cache)
            .arg("markdown")
            .env("PATH", path)
            .status()
            .unwrap()
            .success()
    );
    for language in ["markdown", "markdown_inline"] {
        let origin =
            format!("plugins/markdown/queries/{language}/decorations.scm");
        assert_eq!(
            std::fs::read(
                site.join(format!("queries/{language}/decorations.scm"))
            )
            .unwrap(),
            std::fs::read(root().join(&origin)).unwrap(),
        );
        let notice = std::fs::read_to_string(
            site.join(format!("parser-info/{language}.licences/NOTICE")),
        )
        .unwrap();
        assert!(notice.contains(&origin), "Plugin query origin is retained");
    }
}

const FIXTURE_NAMES: &[&str] = &[
    "fixture9",
    "indent_empty",
    "indent_kind_no",
    "indent_kind_yes",
    "indent_flags",
    "indent_increment",
    "indent_unknown",
    "indent_setting",
    "indent_bad_increment",
    "indent_work",
    "indent_limit",
    "indent_gap",
    "indent_comments",
    "indent_missing",
    "indent_child",
    "jsdoc",
    "deco_missing",
    "deco_empty",
    "deco_bad",
    "deco_many",
    "deco_repeat",
    "deco_work",
    "deco_limit",
    "fold_many",
    "fold_work",
    "fold_limit",
    "fold_unknown",
    "fold_bad_trim",
    "fold_group_trim",
    "fold_trim",
    "fold_raw",
    "fold_combined",
    "query_unknown",
    "query_inherited",
    "query_offset",
    "query_bad_directive",
    "query_bad_pattern",
    "query_bad_vim",
    "query_nul",
    "query_cycle",
    "query_duplicate",
    "query_limit",
    "query_work",
    "query_contains_budget",
    "query_many",
    "query_priority",
    "query_priority_bad",
    "query_priority_negative",
    "query_priority_overflow",
    "query_priority_missing",
    "query_predicates",
    "inject_self",
    "inject_bad",
    "inject_bad_gsub",
    "inject_trees",
    "inject_ranges",
    "inject_depth",
    "inject_work",
    "inject_late",
    "inject_siblings",
    "late",
];

fn fixture(parser_dir: &Path, dir: &Path) {
    let source = dir.join("fixture.c");
    let names = FIXTURE_NAMES;
    let mut code = String::from(concat!(
        "typedef struct TSLanguage TSLanguage;\n",
        "extern const TSLanguage *tree_sitter_rust(void);\n",
        "extern const TSLanguage *tree_sitter_json(void);\n",
    ));
    for name in names.iter().copied() {
        let parser = if matches!(
            name,
            "query_many"
                | "fold_combined"
                | "indent_gap"
                | "indent_comments"
                | "indent_missing"
                | "inject_trees"
                | "inject_ranges"
                | "inject_depth"
                | "inject_siblings"
        ) {
            "json"
        } else {
            "rust"
        };
        write!(
            code,
            "const TSLanguage *tree_sitter_{name}(void) {{\n\
                 return tree_sitter_{parser}();\n}}\n"
        )
        .unwrap();
    }
    std::fs::write(&source, code).unwrap();
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-Wl,-z,defs", "-Wl,-rpath,$ORIGIN"])
        .arg(&source)
        .arg("-L")
        .arg(parser_dir)
        .args(["-l:rust.so", "-l:json.so"])
        .arg("-o")
        .arg(parser_dir.join("fixture9.so"))
        .status()
        .unwrap();
    assert!(status.success(), "new language key backed by a Rust fixture");
    for name in &names[1..] {
        if *name == "late" {
            continue;
        }
        std::fs::copy(
            parser_dir.join("fixture9.so"),
            parser_dir.join(format!("{name}.so")),
        )
        .unwrap();
    }
    let path =
        parser_dir.parent().unwrap().join("queries/query_contains_budget");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join("highlights.scm"),
        format!(
            "((identifier) @variable (#contains? @variable \"{}\"))",
            "a".repeat(4096),
        ),
    )
    .unwrap();
    let path = parser_dir.parent().unwrap().join("queries/query_many");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join("highlights.scm"),
        "(array (number)* @number @_first @_second)",
    )
    .unwrap();
    priority_fixtures(parser_dir);
    query_fixtures(parser_dir);
    injections::fixtures(parser_dir);
    folds::fixtures(parser_dir);
    decorations::fixtures(parser_dir);
    indent::fixtures(parser_dir);
    for language in ["inject_ranges", "inject_siblings"] {
        for kind in ["textobjects", "folds", "indents"] {
            let queries = parser_dir.parent().unwrap().join("queries");
            std::fs::copy(
                queries.join(format!("json/{kind}.scm")),
                queries.join(format!("{language}/{kind}.scm")),
            )
            .unwrap();
        }
    }
}

fn priority_fixtures(parser_dir: &Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    for (name, value) in [
        ("query_priority_bad", "no"),
        ("query_priority_negative", "-1"),
        ("query_priority_overflow", "65536"),
        ("query_priority_missing", ""),
    ] {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let query =
            format!("((identifier) @variable (#set! priority {value}))");
        std::fs::write(path.join("highlights.scm"), query).unwrap();
    }
    let path = queries.join("query_priority");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join("highlights.scm"),
        concat!(
            "(identifier) @variable\n",
            "((identifier) @special (#set! priority 101))\n",
            "((identifier) @capture (#set! @capture priority 200))\n",
            "((identifier) @combined (#set! @combined priority 250) ",
            "(#set! priority 99))\n",
            "((identifier) @last (#set! priority 90) (#set! priority 91))\n",
            "((identifier) @max (#set! priority 65535))\n",
            "((identifier) @min (#set! priority 0))\n",
        ),
    )
    .unwrap();
}

fn query_fixtures(parser_dir: &Path) {
    let queries = parser_dir.parent().unwrap().join("queries");
    let fixtures = [
        (
            "query_unknown",
            "((identifier) @variable (#unknown-predicate? @variable))",
        ),
        (
            "query_inherited",
            concat!(
                "; inherits: (base_optional),base_required\n",
                "(identifier) @variable @spell @nospell @_helper\n",
            ),
        ),
        (
            "query_bad_directive",
            "((identifier) @variable (#gsub! @variable \".\" \"x\"))",
        ),
        (
            "query_bad_pattern",
            "((identifier) @variable (#lua-match? @variable \"%b()\"))",
        ),
        (
            "query_bad_vim",
            "((identifier) @variable (#match? @variable \"(foo|bar)\"))",
        ),
        (
            "query_nul",
            "((identifier) @variable (#eq? @variable \"foo\\0bar\"))",
        ),
        ("query_cycle", "; inherits: cycle_a\n"),
        ("cycle_a", "; inherits: query_cycle\n"),
        (
            "query_duplicate",
            "; inherits: base_optional,base_optional\n; extends\n",
        ),
        (
            "query_limit",
            "(source_file (function_item) @function (struct_item) @type)",
        ),
        (
            "query_work",
            concat!(
                "((source_file) @comment (#lua-match? @comment \"^",
                "a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*",
                "a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*",
                "b$\"))",
            ),
        ),
        (
            "query_predicates",
            concat!(
                "((identifier) @eq (#eq? @eq \"foo\"))\n",
                "((identifier) @ne (#not-eq? @ne \"foo\"))\n",
                "((identifier) @any (#any-of? @any \"foo\" \"other\"))\n",
                "((identifier) @none ",
                "(#not-any-of? @none \"foo\" \"other\"))\n",
                "((identifier) @has (#contains? @has \"o\" \"oo\"))\n",
                "((identifier) @lacks (#not-contains? @lacks \"oo\"))\n",
                "((identifier) @lua (#lua-match? @lua \"^f.*o$\"))\n",
                "((identifier) @notlua (#not-lua-match? @notlua \"^f\"))\n",
                "((identifier) @vim (#match? @vim \"^[f][o]+$\"))\n",
                "((identifier) @notvim (#not-match? @notvim \"^foo$\"))\n",
                "((identifier) @parent ",
                "(#has-parent? @parent function_item))\n",
                "((identifier) @notparent ",
                "(#not-has-parent? @notparent function_item))\n",
                "((identifier) @ancestor ",
                "(#has-ancestor? @ancestor function_item))\n",
                "((identifier) @notancestor ",
                "(#not-has-ancestor? @notancestor let_declaration))",
            ),
        ),
        ("base_optional", "\"fn\" @keyword"),
        ("base_required", "; inherits: (base_skipped)\n"),
        ("base_skipped", "(source_file) @wrong"),
        (
            "query_offset",
            concat!("((identifier) @string ", "(#offset! @string 0 -1 0 1))",),
        ),
    ];
    for (name, text) in fixtures {
        let path = queries.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("highlights.scm"), text).unwrap();
    }
}

#[test]
fn syntax_loads_languages_retires_views_and_reloads() {
    if let Some(path) = std::env::var_os("REOVIM_SYNTAX_TEST_LIBRARY") {
        let missing = std::env::var("REOVIM_SYNTAX_TEST_MISSING").unwrap();
        child(Path::new(&path), missing == "1");
        return;
    }
    let dir = std::env::temp_dir()
        .join(format!("reovim-syntax-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("syntax.rvm");
    build(&path);
    lifetime::process_exit(&path);
    let parser_dir = dir.join("xdg/reovim/site/parser");
    run_child(&path, &parser_dir, true, true);
    std::fs::create_dir_all(&parser_dir).unwrap();
    std::fs::write(parser_dir.join("rust.so"), "invalid library").unwrap();
    run_child(&path, &parser_dir, true, false);
    installation(&dir, &parser_dir);
    tokens::capture_kind_bound(&path, &parser_dir);
    fixture(&parser_dir, &dir);
    if std::env::var_os("REOVIM_SYNTAX_CORPUS_CHECK").is_some() {
        assert!(
            Command::new("nvim")
                .current_dir(root())
                .args(["--headless", "-u", "NONE", "-l"])
                .arg("scripts/syntax-oracle.lua")
                .arg(parser_dir.parent().unwrap())
                .arg("--check")
                .status()
                .expect("nvim corpus oracle")
                .success()
        );
    }
    run_child(&path, &parser_dir, false, false);
    std::fs::remove_dir_all(dir).unwrap();
}
