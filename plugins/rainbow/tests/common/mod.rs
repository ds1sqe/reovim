use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub fn parent(name: &str) -> bool {
    if std::env::var_os("REOVIM_RAINBOW_CHILD").is_some() {
        return false;
    }
    let site = site();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("REOVIM_RAINBOW_CHILD", "1")
        .env("REOVIM_SYNTAX_MODULE", site.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", site.join("site/parser"))
        .status()
        .unwrap();
    assert!(status.success(), "native rainbow subprocess {name}");
    true
}

#[allow(dead_code)]
pub fn parent_missing_rust(name: &str) -> bool {
    if std::env::var_os("REOVIM_RAINBOW_CHILD").is_some() {
        return false;
    }
    let site = site();
    let private =
        site.join(std::format!("parser-recovery-{}", std::process::id()));
    let queries = private.join("site/queries/rust");
    std::fs::create_dir_all(private.join("site/parser")).unwrap();
    std::fs::create_dir_all(&queries).unwrap();
    for entry in std::fs::read_dir(site.join("site/queries/rust")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), queries.join(entry.file_name())).unwrap();
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("REOVIM_RAINBOW_CHILD", "1")
        .env("REOVIM_SYNTAX_MODULE", site.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", private.join("site/parser"))
        .env("REOVIM_RAINBOW_PARSER_SOURCE", site.join("site/parser/rust.so"))
        .status()
        .unwrap();
    if status.success() {
        std::fs::remove_dir_all(&private).unwrap();
    } else {
        std::eprintln!("native parser recovery fixture: {}", private.display());
    }
    assert!(status.success(), "native parser recovery subprocess {name}");
    true
}

fn site() -> &'static PathBuf {
    static SITE: OnceLock<PathBuf> = OnceLock::new();
    SITE.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = root.join("target/rainbow-looks");
        let status = Command::new(root.join("scripts/syntax-install.sh"))
            .args(["rust", "json", "markdown", "markdown_inline"])
            .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
            .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
            .env("REOVIM_SYNTAX_CACHE_DIR", root.join("target/syntax/sources"))
            .status()
            .unwrap();
        assert!(status.success());
        dir
    })
}
