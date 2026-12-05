use super::*;
use reovim_kernel_interface::Error;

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
    assert!(!log.contains("syntax.open:"), "{log}");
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
    assert!(!history(&host).contains("parser"));
    typed(&mut tui, ":e plan.md<CR>");
    assert!(!draw(&mut tui).status.contains("parser"));
    assert!(!history(&host).contains("parser"));
    for name in ["comment", "go"] {
        let text = format!("syntax: no usable injected parser for {name} at ");
        assert!(log_entries(&host).iter().any(|entry| {
            entry.level == 6 && entry.text().starts_with(&text)
        }));
    }
}

struct Refused(&'static [u8], Error);

impl Driver for Refused {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        assert_eq!((api, method), (reovim_syntax_api::syntax::hash(), 0));
        let log = cell::resolve(ctx, ROOT, "/sys/log").unwrap();
        ops::put(ctx, log, self.0.to_vec()).unwrap();
        Reply::err(self.1)
    }
}

fn refused(rig: &Rig, driver: Refused) {
    let mut syntax = reovim_rig::syntax::boot();
    syntax.drivers = vec![Rc::new(driver)];
    rig.load("syntax", syntax).unwrap();
}

#[test]
fn changed_log_wording_keeps_the_typed_notice_once_per_session_and_language() {
    let rig = Rig::new("notice-reworded");
    let log = b"<6>fixture grammar lookup failed";
    refused(&rig, Refused(log, Error::Unsupported));
    files(&rig, "no usable parser");
    let (second, mut tui) = open(&rig, "one.rs");
    let hint = message("no usable parser", "rust");
    assert_eq!(draw(&mut tui).status, hint);
    assert_eq!(history(&second).matches(&hint).count(), 1);
    let text = "fixture grammar lookup failed";
    assert!(log_entries(&second).iter().any(|entry| entry.text() == text));
    assert!(!history(&second).contains(text));
}

#[test]
fn an_older_payload_keeps_its_warning_on_the_row_and_in_history() {
    let rig = Rig::new("notice-old-payload");
    let log = b"<4>syntax: no usable parser for rust at /parser/rust.so; \
                run scripts/syntax-install.sh rust";
    refused(&rig, Refused(log, Error::Invalid));
    rig.file("one.rs", b"fn one() {}");
    let (host, mut tui) = open(&rig, "one.rs");
    let text = std::str::from_utf8(&log[3..]).unwrap();
    draw(&mut tui);
    assert_eq!(tui.frame(120, 24).unwrap().status, text);
    assert!(history(&host).contains(&format!("/sys/log [warn] {text}\n")));
}
