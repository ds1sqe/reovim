use std::fmt::Write as _;

use super::{
    Frame, Host, Rig, Step, Tui, editor, frame, install, native, settle, style,
    subprocess, typed,
};
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{look, ops, sgr};
use reovim_syntax_api::view;

const CODE: &str = include_str!("../syntax_role/role.rs");
const OPEN: &str = "```rust\n";

fn snapshot(file: &str, source: &str) -> (Frame, view::Tokens) {
    let rig = Rig::new(file);
    rig.file(file, source.as_bytes());
    native(&rig);
    let (host, mut tui, _) = editor(&rig, file);
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    tui.tick().unwrap();
    let first = frame(&mut tui);
    let screen = settle(&mut tui, first);
    let tokens = captures(&host, &tui, source.len() as u64);
    (screen, tokens)
}

fn captures(host: &Host, tui: &Tui, len: u64) -> view::Tokens {
    let own = host.own();
    let syntax = ops::lookup(&own, tui.over().unwrap(), "syntax").unwrap();
    let held = own.open(syntax, Rights::READ).unwrap();
    let mut ctx: &dyn Calls = &own;
    let tokens = view::Call(&mut ctx, held)
        .tokens(view::Range { from: 0, to: len })
        .unwrap();
    ops::close(&own, held).unwrap();
    assert!(tokens.settled);
    tokens
}

#[test]
fn native_rust_fence_matches_standalone_captures_and_colours() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "fences::native_rust_fence_matches_standalone_captures_and_colours",
            &install(),
        );
        return;
    }
    let (rust, captures) = snapshot("standalone.rs", CODE);
    let source = format!("{OPEN}{CODE}```\n");
    let (markdown, mut injected) = snapshot("fenced.md", &source);
    let offset = OPEN.len() as u64;
    let end = offset + CODE.len() as u64;
    injected.items.retain(|c| c.at >= offset && c.at + c.len <= end);
    for capture in &mut injected.items {
        capture.at -= offset;
    }
    assert_eq!(injected.items, captures.items);
    for (row, text) in CODE.lines().enumerate() {
        assert_eq!(rust.lines[row], text);
        assert_eq!(markdown.lines[row + 1], text);
        reference_colours(&rust, &markdown, row, text);
    }
}

fn reference_colours(rust: &Frame, markdown: &Frame, row: usize, text: &str) {
    let tint = sgr::look(sgr::FENCE);
    let block = sgr::capture("markup.raw.block");
    for (column, character) in text.char_indices() {
        let ink = style(rust, row, column);
        let expected = look::over(look::over(tint, block), ink);
        if ink != 0 || character.is_whitespace() {
            assert_eq!(
                style(markdown, row + 1, column),
                expected,
                "fence paint row={row} byte={column}"
            );
        }
    }
}

#[test]
fn native_fence_default_ink_matches_nvim_for_variables_and_punctuation() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            concat!(
                "fences::native_fence_default_ink_matches_nvim_",
                "for_variables_and_punctuation"
            ),
            &install(),
        );
        return;
    }
    let (rust, captures) = snapshot("default-ink.rs", CODE);
    let source = format!("{OPEN}{CODE}```\n");
    let (markdown, _) = snapshot("default-ink.md", &source);
    let expected = look::fg(look::DEFAULT);
    for (word, kind) in [("message", "variable"), ("(", "punctuation.bracket")]
    {
        let capture = captures
            .items
            .iter()
            .find(|capture| capture.kind == kind && captured(capture) == word)
            .unwrap();
        let at = usize::try_from(capture.at).unwrap();
        let prefix = &CODE[..at];
        let row = prefix.bytes().filter(|&b| b == b'\n').count();
        let column =
            prefix.rsplit_once('\n').map_or(prefix.len(), |p| p.1.len());
        assert_eq!(style(&rust, row, column), expected, "{kind}");
        assert_eq!(style(&markdown, row + 1, column), expected, "{kind}");
    }
}

fn captured(capture: &view::Capture) -> &str {
    let from = usize::try_from(capture.at).unwrap();
    let to = usize::try_from(capture.at + capture.len).unwrap();
    &CODE[from..to]
}

#[test]
fn native_markdown_tokens_stay_inside_the_visible_viewport() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "fences::native_markdown_tokens_stay_inside_the_visible_viewport",
            &install(),
        );
        return;
    }
    let mut source = OPEN.to_owned();
    for row in 0..3000 {
        writeln!(source, "fn viewport_{row}() {{}}").unwrap();
    }
    source.push_str("```\n");
    let rig = Rig::new("fence-viewport");
    rig.file("viewport.md", source.as_bytes());
    let queries = native(&rig);
    let (host, mut tui, _) = editor(&rig, "viewport.md");
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    tui.tick().unwrap();
    small_frame(&mut tui);
    let visible = source.lines().take(5).collect::<Vec<_>>().join("\n");
    let first = view::Range { from: 0, to: visible.len() as u64 + 1 };
    assert!(!queries.borrow().is_empty());
    assert!(queries.borrow().iter().all(|range| range == &first));
    queries.borrow_mut().clear();
    typed(&mut tui, "9j");
    let screen = small_frame(&mut tui);
    let from = source.find(&screen.lines[0]).unwrap();
    let last = &screen.lines[4];
    let to = source.find(last).unwrap() + last.len() + 1;
    let wanted = view::Range { from: from as u64, to: to as u64 };
    assert!(!queries.borrow().is_empty());
    assert!(queries.borrow().iter().all(|range| range == &wanted));
    assert!(wanted.to < source.len() as u64);
}

fn small_frame(tui: &mut Tui) -> Frame {
    let mut screen = tui.frame(80, 6).unwrap();
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        if tui.tick().unwrap() == Step::Same {
            return screen;
        }
        screen = tui.frame(80, 6).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("small Markdown frame did not settle");
}

struct Foreground(std::rc::Rc<dyn reovim_kernel_interface::Driver>);

impl reovim_kernel_interface::Driver for Foreground {
    fn lookup(
        &self,
        ctx: &dyn Calls,
        rd: reovim_kernel_interface::Rd,
        name: &str,
    ) -> reovim_kernel_interface::Reply<reovim_kernel_interface::Rd> {
        self.0.lookup(ctx, rd, name)
    }

    fn open(
        &self,
        ctx: &dyn Calls,
        rd: reovim_kernel_interface::Rd,
        rights: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        self.0.open(ctx, rd, rights)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        use reovim_kernel_interface::Reply;
        match self.0.call(ctx, h, api, method, input) {
            Reply::Ready(Ok(bytes))
                if api == reovim_client_api::looks::hash() && method == 0 =>
            {
                Reply::ok(promoted(&bytes))
            }
            reply => reply,
        }
    }
}

fn promoted(bytes: &[u8]) -> Vec<u8> {
    let mut spans: reovim_client_api::looks::Runs =
        reovim_sdk::decode(bytes).unwrap();
    for span in spans.items.iter_mut().filter(|span| span.style == sgr::FENCE) {
        span.priority = 200;
        span.style = sgr::RED;
    }
    reovim_sdk::encode(&spans)
}

#[test]
fn native_high_priority_plugin_ink_wins_and_markers_stay_concealed() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            concat!(
                "fences::native_high_priority_plugin_ink_wins_",
                "and_markers_stay_concealed",
            ),
            &install(),
        );
        return;
    }
    let rig = Rig::new("fence-layer-priority");
    let source = b"```rust\nfn main() {}\n```\n";
    rig.file("layers.md", source);
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "layers.md");
    let mut markdown = reovim_plugin_markdown::boot();
    markdown.drivers = markdown
        .drivers
        .into_iter()
        .map(|driver| {
            std::rc::Rc::new(Foreground(driver))
                as std::rc::Rc<dyn reovim_kernel_interface::Driver>
        })
        .collect();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    tui.tick().unwrap();
    let first = frame(&mut tui);
    let screen = settle(&mut tui, first);
    assert_eq!(
        style(&screen, 1, 0),
        look::over(sgr::capture("keyword"), sgr::look(sgr::RED)),
    );
    assert_eq!(screen.lines[2], "");
    assert_eq!(rig.disk("layers.md"), source);
}

#[test]
fn syntax_disables_token_paint_and_keeps_fence_decorations() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "fences::syntax_disables_token_paint_and_keeps_fence_decorations",
            &install(),
        );
        return;
    }
    let rig = Rig::new("syntax-option");
    let source = b"```rust\nfn main() {}\n```\n";
    rig.file("plan.md", source);
    native(&rig);
    let host = rig.utilities();
    let vim = reovim_plugin_vim_host::Editor::new();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), vim.booted())));
    let mut tui = reovim_rig::opened(
        &host,
        table,
        reovim_client::dev::Clip::none(),
        "",
        Some("plan.md"),
        None,
    )
    .unwrap();
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    let screen = frame(&mut tui);
    let opening = settle(&mut tui, screen);
    let keyword = style(&opening, 1, 0);
    for (word, enabled) in [("nosyntax", false), ("syntax", true)] {
        typed(&mut tui, &format!(":set {word}<CR>"));
        let screen = frame(&mut tui);
        let screen = settle(&mut tui, screen);
        assert_eq!(screen.lines[2], "");
        assert_eq!(style(&screen, 1, 0) == keyword, enabled);
        assert!(
            captures(&host, &tui, source.len() as u64)
                .items
                .iter()
                .any(|c| c.kind == "keyword.function")
        );
    }
}
