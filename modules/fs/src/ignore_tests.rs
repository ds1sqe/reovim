extern crate std;

use super::*;
use alloc::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static STAMP: AtomicU64 = AtomicU64::new(2_000_000_000);

struct Tree(PathBuf);
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Tree {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("reovim-ignore-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn root(&self) -> &str {
        self.0.to_str().unwrap()
    }
    fn file(&self, path: &str, bytes: &[u8]) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let stamp = STAMP.fetch_add(1, Ordering::Relaxed);
        std::fs::File::open(path)
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(stamp),
            )
            .unwrap();
    }
}

fn all(fs: &Fs, root: &str) -> BTreeSet<String> {
    let mut from = String::new();
    let mut paths = BTreeSet::new();
    for _ in 0..1024 {
        let page = fs.scan_page(root, &from).unwrap();
        for path in page.paths {
            assert!(paths.insert(path), "a path was repeated on continuation");
        }
        if page.next.is_empty() {
            return paths;
        }
        assert_ne!(page.next, from, "continuation made no progress");
        from = page.next;
    }
    panic!("the bounded fixture did not finish");
}

fn git_ignored(tree: &Tree, paths: &BTreeSet<String>) -> BTreeSet<String> {
    let mut child = Command::new("git")
        .current_dir(&tree.0)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("LC_ALL", "C")
        .args([
            "-c",
            "core.ignoreCase=false",
            "-c",
            "core.excludesFile=/dev/null",
            "check-ignore",
            "--no-index",
            "--stdin",
            "-z",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for path in paths {
        input.write_all(path.as_bytes()).unwrap();
        input.write_all(&[0]).unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)));
    output
        .stdout
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8(s.to_vec()).unwrap())
        .collect()
}

fn fixture(tree: &Tree) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for prefix in ["", "d/", "d/e/", "build/", "logs/"] {
        add_files(tree, prefix, &mut paths);
    }
    tree.file(".gitignore", b"");
    paths.insert(".gitignore".into());
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&tree.0)
            .status()
            .unwrap()
            .success()
    );
    paths
}

fn add_files(tree: &Tree, prefix: &str, paths: &mut BTreeSet<String>) {
    for name in [
        "a", "b", "ab", "abc", "a1", "a.c", "a.pyc", "a ", "a  ", "a\\", "#a",
        "!a", "[a]", "é", "x", "y", "z", "q", ".hidden", " ", "\t", "\n", "\r",
        "\u{b}", "foo", "[abc", "[a", "a[", "[", "a]", "a-b", "-", "]", "\\",
        "**",
    ] {
        let path = format!("{prefix}{name}");
        tree.file(&path, b"");
        paths.insert(path);
    }
}

fn patterns() -> Vec<String> {
    let mut patterns = Vec::new();
    for prefix in ["", "*", "?", "**/", "d/", "/d/", "build/"] {
        add_patterns(prefix, &mut patterns);
    }
    for pattern in [
        "*\n!a",
        "d/\n!d/a",
        "d/*\n!d/a",
        "**\n!d/\n!d/e/\n!d/e/a",
        "# comment\n\\#a",
        "\\!a",
        "a\\  ",
        "**\\/foo",
        "a\0junk",
        "[[:space:]]",
        "[[:cntrl:]]",
        "[[:blank:]]",
        "[[:punct:]]",
        "[]a]",
        "[a-]",
        "[z-aq]",
        "[!z-aq]",
        "[abc",
        "\\/a",
        "a\\",
        "\u{feff}/a",
    ] {
        patterns.push(pattern.into());
    }
    patterns
}

fn add_patterns(prefix: &str, patterns: &mut Vec<String>) {
    for atom in [
        "a",
        "a?",
        "[ab]",
        "[!a]",
        "[a-z]",
        "[z-aq]",
        "[[:alpha:]]",
        "\\#a",
        "\\!a",
        "a\\ ",
    ] {
        for suffix in ["", "*", "/", "/**", "/**/a"] {
            patterns.push(format!("{prefix}{atom}{suffix}"));
        }
    }
}

#[test]
fn generated_patterns_and_paths_agree_with_git_check_ignore() {
    let tree = Tree::new("differential");
    let paths = fixture(&tree);
    let fs = Fs::new(tree.root().into());
    for pattern in patterns() {
        tree.file(".gitignore", format!("{pattern}\n").as_bytes());
        let ignored = git_ignored(&tree, &paths);
        let expected: BTreeSet<_> =
            paths.difference(&ignored).cloned().collect();
        assert_eq!(all(&fs, tree.root()), expected, "pattern {pattern:?}");
    }
}

#[test]
fn nested_rules_negation_ignore_precedence_and_hidden_policy() {
    let tree = Tree::new("nested");
    for path in [
        "keep",
        "drop.log",
        "visible.log",
        ".hidden",
        ".git/info",
        "nested/keep.log",
        "nested/drop.log",
        "nested/plain",
        "pruned/hidden",
        "nested/deep/keep.log",
    ] {
        tree.file(path, b"");
    }
    tree.file(".gitignore", b"*.log\npruned/\n!pruned/hidden\n");
    tree.file("nested/.gitignore", b"!keep.log\n!forced\n");
    tree.file(".ignore", b"!visible.log\nnested/plain\nnested/forced\n");
    tree.file("nested/.ignore", b"!plain\n");
    let fs = Fs::new(tree.root().into());
    let actual = all(&fs, tree.root());
    let expected: BTreeSet<_> = [
        "keep",
        "visible.log",
        ".hidden",
        ".gitignore",
        ".ignore",
        "nested/.gitignore",
        "nested/.ignore",
        "nested/keep.log",
        "nested/deep/keep.log",
        "nested/plain",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(actual, expected);
    assert_eq!(
        all(&fs, &join(tree.root(), "nested")),
        [".gitignore", ".ignore", "keep.log", "deep/keep.log", "plain"]
            .into_iter()
            .map(String::from)
            .collect()
    );
    assert_eq!(
        all(&fs, &join(tree.root(), "pruned")),
        BTreeSet::from([String::from("hidden")])
    );
    assert_eq!(all(&fs, &join(tree.root(), ".git")), BTreeSet::new());
}

#[test]
fn empty_pages_and_a_directory_at_the_boundary_resume_without_loss() {
    for count in [254, 255] {
        empty_page(count);
    }
}

fn empty_page(count: usize) {
    let tree = Tree::new(&format!("empty-{count}"));
    tree.file(".gitignore", b"a*\n.gitignore\n");
    for n in 0..count {
        tree.file(&format!("a{n:04}"), b"");
    }
    tree.file("zdir/keep", b"data");
    let fs = Fs::new(tree.root().into());
    let first = fs.scan_page(tree.root(), "").unwrap();
    assert_eq!(first.paths, Vec::<String>::new());
    assert_ne!(first.next, "");
    fs.listings.borrow_mut().clear();
    fs.ignores.borrow_mut().clear();
    let second = fs.scan_page(tree.root(), &first.next).unwrap();
    assert_eq!(second.paths, ["zdir/keep"]);
    assert_eq!(second.next, "");
}

#[test]
fn changed_ignore_file_is_observed_even_without_directory_changes() {
    let tree = Tree::new("changed-rules");
    tree.file(".gitignore", b"# first\n");
    for n in 0..300 {
        tree.file(&format!("file{n:04}.txt"), b"");
    }
    tree.file("zdir/keep", b"keep");
    let fs = Fs::new(tree.root().into());
    let first = fs.scan_page(tree.root(), "").unwrap();
    assert!(first.paths.contains(&String::from("file0000.txt")));
    let before = host::stat(tree.root()).unwrap();
    tree.file(".gitignore", b"*.txt\n");
    assert_eq!(host::stat(tree.root()).unwrap(), before);
    let second = fs.scan_page(tree.root(), &first.next).unwrap();
    assert_eq!(second.paths, ["zdir/keep"]);
    assert_eq!(second.next, "");
}

#[test]
fn a_newly_excluded_ancestor_is_pruned_on_continuation() {
    let tree = Tree::new("changed-ancestor");
    tree.file(".gitignore", b"# first\n");
    for n in 0..300 {
        tree.file(&format!("a/file{n:04}"), b"");
    }
    tree.file("z.keep", b"");
    let fs = Fs::new(tree.root().into());
    let first = fs.scan_page(tree.root(), "").unwrap();
    assert!(first.paths.iter().any(|p| p.starts_with("a/")));
    tree.file(".gitignore", b"a/\n");
    let second = fs.scan_page(tree.root(), &first.next).unwrap();
    assert_eq!(second.paths, ["z.keep"]);
    assert_eq!(second.next, "");
}

#[test]
fn rule_bytes_rule_count_and_match_work_refuse_explicitly() {
    let tree = Tree::new("rule-bounds");
    tree.file("keep", b"");
    tree.file(".gitignore", &alloc::vec![b'#'; ignoring::RULE_BYTES + 1]);
    let fs = Fs::new(tree.root().into());
    assert!(matches!(fs.scan_page(tree.root(), ""), Err(Error::NoSpace)));
    tree.file(".gitignore", "a\n".repeat(ignoring::RULES + 1).as_bytes());
    assert!(matches!(fs.scan_page(tree.root(), ""), Err(Error::NoSpace)));
    let glob = ignore_glob::Glob::parse(b"a*b?c").unwrap();
    assert_eq!(glob.matches(b"abcdef", &mut 1), Err(Error::NoSpace));
}

#[test]
fn ignore_symlinks_are_not_followed() {
    let tree = Tree::new("rule-symlink");
    tree.file("rules", b"*.drop\n");
    tree.file("keep.drop", b"data");
    std::os::unix::fs::symlink(tree.0.join("rules"), tree.0.join(".gitignore"))
        .unwrap();
    let fs = Fs::new(tree.root().into());
    assert_eq!(
        all(&fs, tree.root()),
        [".gitignore", "keep.drop", "rules"]
            .into_iter()
            .map(String::from)
            .collect()
    );
}

#[test]
fn index_state_and_git_info_excludes_do_not_change_the_policy() {
    let tree = Tree::new("no-git-state");
    tree.file("tracked.log", b"data");
    tree.file("keep", b"keep");
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&tree.0)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&tree.0)
            .args(["add", "tracked.log"])
            .status()
            .unwrap()
            .success()
    );
    tree.file(".gitignore", b"*.log\n");
    tree.file(".git/info/exclude", b"keep\n");
    let fs = Fs::new(tree.root().into());
    assert_eq!(
        all(&fs, tree.root()),
        [".gitignore", "keep"].into_iter().map(String::from).collect()
    );
}

#[test]
fn checkout_prunes_outputs_but_an_explicit_root_inherits_file_rules() {
    let tree = Tree::new("explicit-root");
    tree.file(".gitignore", b"/target\ntmp/\n*.drop\n");
    for path in [
        "src/keep",
        "target/keep",
        "target/sub/drop.drop",
        "target/sub/keep",
        "tmp/keep",
        "tmp/sub/drop.drop",
    ] {
        tree.file(path, b"");
    }
    let fs = Fs::new(tree.root().into());
    assert_eq!(
        all(&fs, tree.root()),
        [".gitignore", "src/keep"].into_iter().map(String::from).collect()
    );
    assert_eq!(
        all(&fs, &join(tree.root(), "target")),
        ["keep", "sub/keep"].into_iter().map(String::from).collect()
    );
    assert_eq!(
        all(&fs, &join(tree.root(), "tmp")),
        BTreeSet::from([String::from("keep")])
    );
}
