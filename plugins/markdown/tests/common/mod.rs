use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use reovim_client::ROOT;
use reovim_client::dev::{Clip, Table};
use reovim_client_api::looks;
use reovim_client_tui::{Frame, Step, Tui};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened};
use reovim_sdk::{cell, ops};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn install() -> &'static Path {
    static SITE: OnceLock<PathBuf> = OnceLock::new();
    SITE.get_or_init(|| {
        let dir = root().join("target/markdown-looks");
        let status = Command::new(root().join("scripts/syntax-install.sh"))
            .args(["markdown", "markdown_inline"])
            .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
            .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
            .env(
                "REOVIM_SYNTAX_CACHE_DIR",
                root().join("target/syntax/sources"),
            )
            .status()
            .unwrap();
        assert!(status.success());
        for language in ["markdown", "markdown_inline"] {
            std::fs::write(
                dir.join(format!("site/queries/{language}/highlights.scm")),
                "",
            )
            .unwrap();
        }
        dir
    })
}

pub fn parent(name: &str) -> bool {
    subprocess(name, false)
}

#[allow(dead_code)]
pub fn missing_parser(name: &str) -> bool {
    subprocess(name, true)
}

fn subprocess(name: &str, missing: bool) -> bool {
    if std::env::var_os("REOVIM_MARKDOWN_CHILD").is_some() {
        return false;
    }
    let dir = install();
    let parser = if missing { "absent/parser" } else { "site/parser" };
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("REOVIM_MARKDOWN_CHILD", "1")
        .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", dir.join(parser))
        .status()
        .unwrap();
    assert!(status.success(), "native Markdown subprocess {name}");
    true
}

pub fn native(rig: &Rig) {
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let (name, module) =
        reovim_kernel_abi::load_with_jobs(&path, None).unwrap();
    rig.load(&name, module).unwrap();
}

pub fn settled(tui: &mut Tui) -> Frame {
    let mut screen = frame(tui);
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        if tui.tick().unwrap() == Step::Same {
            return screen;
        }
        std::thread::sleep(Duration::from_millis(1));
        screen = frame(tui);
    }
    panic!("Markdown presentation did not settle");
}

#[allow(dead_code)]
pub fn read(text: &str, range: &looks::Range) -> Vec<looks::Look> {
    let rig = Rig::new("markdown-construct");
    rig.file("README.md", text.as_bytes());
    native(&rig);
    let host = rig.host();
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    let editor = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("README.md"), None)
            .unwrap();
    settled(&mut tui);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/markdown/0/looks").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        let answer = looks::Call(&mut caller, h).runs(range.clone());
        if let Some(answer) = ready(answer) {
            ops::close(&ctx, h).unwrap();
            return answer.items;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("construct query did not settle");
}

fn ready(answer: Result<looks::Runs, Error>) -> Option<looks::Runs> {
    match answer {
        Ok(answer) if answer.settled => Some(answer),
        Ok(_) | Err(Error::Busy) => None,
        Err(error) => panic!("Markdown query refused: {error:?}"),
    }
}
