#![allow(unsafe_code)]
//! The real cc-only syntax payload, driven through the native ABI.

use std::cell::Cell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use reovim_host::native;
use reovim_kernel_abi::{RvModule, boot};
use reovim_kernel_interface::{
    Caller, Error, Handle, Hash, Op, Out, Rd, Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use reovim_module_text::open;
use reovim_sdk::{decode, encode};
use reovim_syntax_api::{syntax, view};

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

    fn close(&self, h: Handle) {
        assert_eq!(self.submit(Op::Close { h }), Ok(Out::Unit));
    }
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

fn check_view(rig: &Rig, rd: Rd) {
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
    assert_eq!(rig.call(h, hash, 0, encode(&range)), Err(Error::Unsupported));
    let nodes: view::Nodes =
        decode(&rig.call(h, hash, 1, encode(&0u64)).unwrap()).unwrap();
    assert_eq!(nodes.generation, 1);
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

fn loaded_round(rig: &Rig, path: &Path, source: Rd, missing: bool) {
    let library = native::load(path.to_str().unwrap()).unwrap();
    let entry = native::entry(&library).unwrap();
    // SAFETY: the artifact was built from the in-tree native C module.
    let entry: Entry = unsafe { std::mem::transmute(entry) };
    let keep = Rc::new(library);
    let weak = Rc::downgrade(&keep);
    let (name, booted) = unsafe { boot(entry(), keep) }.unwrap();
    assert_eq!(name, "syntax");
    rig.kernel.load(&name, booted.module, booted.drivers).unwrap();
    let endpoint = rig.resolve("/module/syntax/open").unwrap();
    if missing {
        missing_parser(rig, endpoint, source);
        assert_eq!(rig.kernel.unload("syntax"), Ok(()));
        assert!(weak.upgrade().is_none());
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
        check_view(rig, rd);
    }
    if selected.as_deref().is_none_or(|name| name == "rust") {
        views::journeys(rig, endpoint, source);
    }
    let h = rig.open(endpoint, Rights::WRITE);
    invalid_names(rig, h, source);
    let args = syntax::Open { source, language: "unknown".into() };
    assert_eq!(
        rig.call(h, syntax::hash(), 0, encode(&args)),
        Err(Error::Invalid)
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
    assert!(weak.upgrade().is_none(), "the library is released on unload");
}

fn warnings(rig: &Rig) -> Vec<reovim_sdk::log::Entry> {
    let h = rig.open(rig.resolve("/sys/log").unwrap(), Rights::READ);
    let Out::Bytes(bytes) =
        rig.submit(Op::Read { h, at: 1, len: 1 << 20 }).unwrap()
    else {
        panic!("dmesg bytes")
    };
    rig.close(h);
    reovim_sdk::log::parse(&bytes)
        .into_iter()
        .filter(|entry| entry.level == 4)
        .collect()
}

fn invalid_names(rig: &Rig, h: Handle, source: Rd) {
    let before = warnings(rig);
    for language in ["../x", "A", "rust/x", "Rust", "rust\0", "", "rust "] {
        let args = syntax::Open { source, language: language.into() };
        assert_eq!(
            rig.call(h, syntax::hash(), 0, encode(&args)),
            Err(Error::Invalid)
        );
    }
    assert_eq!(warnings(rig), before, "invalid names do not try loading");
}

fn missing_parser(rig: &Rig, endpoint: Rd, source: Rd) {
    let h = rig.open(endpoint, Rights::WRITE);
    let args = syntax::Open { source, language: "rust".into() };
    assert_eq!(
        rig.call(h, syntax::hash(), 0, encode(&args)),
        Err(Error::Invalid)
    );
    rig.close(h);
    let entries = warnings(rig);
    let warning = entries
        .iter()
        .find(|entry| {
            entry.level == 4
                && entry.text().contains("syntax: no usable parser")
        })
        .expect("parser warning in dmesg");
    assert!(warning.text().contains("rust"));
    assert!(warning.text().contains("scripts/syntax-install.sh rust"));
    let dir = std::env::var("REOVIM_SYNTAX_TEST_EXPECT_DIR").unwrap();
    assert!(warning.text().contains(&format!("{dir}/rust.so")));
}

fn child(path: &Path, missing: bool) {
    // Keep C static storage resident across module reloads and Kernels.
    let _resident = native::load(path.to_str().unwrap()).unwrap();
    child_kernel(path, missing);
    child_kernel(path, missing);
}

fn child_kernel(path: &Path, missing: bool) {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let caller = kernel.caller_new();
    let rig = Rig { kernel, caller, seq: Cell::new(0) };
    let source = empty_buffer(&rig);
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
    stub(&tools, "cc");
    stub(&tools, "tree-sitter");
    let path = std::env::var_os("PATH").unwrap();
    let mut paths = vec![tools.clone()];
    paths.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(paths).unwrap();
    // Warm installs invoke neither the network, compiler nor generator.
    assert!(
        installer(parser_dir, &cache)
            .args(languages)
            .env("PATH", &path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_file(tools.join("cc")).unwrap();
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

fn fixture(parser_dir: &Path, dir: &Path) {
    let source = dir.join("fixture.c");
    std::fs::write(
        &source,
        concat!(
            "typedef struct TSLanguage TSLanguage;\n",
            "extern const TSLanguage *tree_sitter_rust(void);\n",
            "const TSLanguage *tree_sitter_fixture9(void) {\n",
            "    return tree_sitter_rust();\n}\n",
        ),
    )
    .unwrap();
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-Wl,-z,defs", "-Wl,-rpath,$ORIGIN"])
        .arg(&source)
        .arg("-L")
        .arg(parser_dir)
        .arg("-l:rust.so")
        .arg("-o")
        .arg(parser_dir.join("fixture9.so"))
        .status()
        .unwrap();
    assert!(status.success(), "new language key backed by a Rust fixture");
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
    let parser_dir = dir.join("xdg/reovim/site/parser");
    run_child(&path, &parser_dir, true, true);
    std::fs::create_dir_all(&parser_dir).unwrap();
    std::fs::write(parser_dir.join("rust.so"), "invalid library").unwrap();
    run_child(&path, &parser_dir, true, false);
    installation(&dir, &parser_dir);
    fixture(&parser_dir, &dir);
    run_child(&path, &parser_dir, false, false);
    std::fs::remove_dir_all(dir).unwrap();
}
