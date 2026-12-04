use super::*;

fn open(rig: &Rig, file: &str) -> (Rc<Host>, Tui) {
    let host = rig.utilities();
    let vim = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), vim.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some(file), None).unwrap();
    let notices = reovim_plugin_notifications::boot();
    host.load("notifications", notices.module, notices.drivers).unwrap();
    (host, tui)
}

fn draw(tui: &mut Tui) -> Frame {
    let screen = frame(tui);
    settle(tui, screen)
}

fn history(host: &Host) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/notifications/history").unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

fn files(rig: &Rig, reason: &str) {
    for file in ["one.rs", "two.rs", "three.py", "four.unknown"] {
        rig.file(file, file.as_bytes());
    }
    let (host, mut tui) = open(rig, "four.unknown");
    draw(&mut tui);
    assert!(!history(&host).contains("syntax-install"));
    assert!(cell::resolve(&host.own(), ROOT, "/self/dev/messages").is_err());
    for (file, first) in [
        ("one.rs", Some("rust")),
        ("two.rs", None),
        ("three.py", Some("python")),
        ("one.rs", None),
        ("four.unknown", None),
    ] {
        let before = history(&host);
        typed(&mut tui, &format!(":e {file}<CR>"));
        let screen = draw(&mut tui);
        assert_eq!(screen.lines[0], file);
        if let Some(lang) = first {
            assert_eq!(screen.status, message(reason, lang));
        } else {
            assert_eq!(history(&host), before);
        }
    }
    let log = history(&host);
    for lang in ["rust", "python"] {
        assert_eq!(log.matches(&message(reason, lang)).count(), 1, "{log}");
    }
    assert!(!log.contains("install.sh unknown"));
    typed(&mut tui, "Ax<Esc>");
    assert_eq!(draw(&mut tui).lines[0], "four.unknownx");
}

fn message(reason: &str, lang: &str) -> String {
    format!("{reason} for {lang}: scripts/syntax-install.sh {lang}")
}

#[test]
fn absent_payload() {
    files(&Rig::new("notice-no-payload"), "syntax module missing");
}

#[test]
fn absent_parser() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        let dir = install();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "notices::absent_parser"])
            .env("REOVIM_PAINT_CHILD", "1")
            .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
            .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("absent/parser"))
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let rig = Rig::new("notice-no-parser");
    native(&rig);
    rig.file("other.txt", b"unrelated");
    let (observer, mut tui) = open(&rig, "other.txt");
    draw(&mut tui);
    files(&rig, "no usable parser");
    assert!(!draw(&mut tui).status.contains("parser"));
    assert!(!history(&observer).contains("syntax-install"));
}

#[test]
fn absent_injection() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("notices::absent_injection", &install());
        return;
    }
    let rig = Rig::new("notice-no-injection");
    rig.file("note.rs", b"// comment\nfn main() {}\n");
    rig.file("next.rs", b"// again\n");
    rig.file("plan.md", b"# Plan\n\n```go\npackage main\n```\n");
    native(&rig);
    let (host, mut tui) = open(&rig, "note.rs");
    let first = draw(&mut tui);
    colour(&first, 1, "fn", "keyword");
    assert!(!first.status.contains("parser"), "{}", first.status);
    typed(&mut tui, ":e next.rs<CR>");
    assert!(!draw(&mut tui).status.contains("parser"));
    let log = history(&host);
    let notice = "syntax: no usable injected parser for comment\n";
    assert_eq!(log.matches(notice).count(), 1, "{log}");
    assert!(!log.contains("install.sh comment"));
    typed(&mut tui, ":e plan.md<CR>");
    assert!(!draw(&mut tui).status.contains("parser"));
    let log = history(&host);
    let pinned = "syntax: no usable injected parser for go: \
                  scripts/syntax-install.sh go";
    assert_eq!(log.matches(pinned).count(), 1, "{log}");
}
