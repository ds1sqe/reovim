//! Insert decisions cross the declared Fipe export and resume the engine.

mod common;

use common::one;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

#[test]
fn bundled_resolver_applies_insert_and_alt_release() {
    let rig = Rig::new("insert-resolver");
    rig.file("file", b"abc\n");
    let host = rig.scripted();
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), rig.clipping(), "", Some("file"), None)
            .unwrap();
    vim.prepare(&host.own());
    typed(&mut tui, "i한<Left>z<Right>");
    assert_eq!(vim.text(), "z한abc\n");
    typed(&mut tui, "<M-x>");
    assert_eq!(vim.text(), "zabc\n");
    assert!(vim.resolved_keys() > 0);
}

#[test]
fn a_ctrl_key_and_delete_are_the_engine_s_with_the_resolver_there() {
    let rig = Rig::new("insert-resolver-control");
    rig.file("file", b"abc\n");
    let host = rig.scripted();
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), rig.clipping(), "", Some("file"), None)
            .unwrap();
    vim.prepare(&host.own());
    typed(&mut tui, "ione two<C-w><Del>");
    assert!(vim.resolved_keys() > 0);
    assert_eq!(vim.text(), "one bc\n");
    typed(&mut tui, "<C-v>065<C-u>z<C-c>x");
    assert_eq!(vim.text(), "bc\n");
}

fn load(rig: &Rig, host: &reovim_client::Host, source: &str) {
    rig.file("insert.fipe", source.as_bytes());
    let ctx = host.own();
    let exec = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    let declaration = reovim_client_api::exec::decl();
    let output = ops::call(
        &ctx,
        exec,
        declaration.hash(),
        &declaration.methods[0],
        encode(&reovim_client_api::exec::File {
            surface: "/self/term".into(),
            path: "/module/fs/root/insert.fipe".into(),
        }),
    )
    .unwrap();
    let output = decode(&output).unwrap();
    let result: reovim_client_api::exec::LineResult =
        decode(&ops::bytes(&ctx, output).unwrap()).unwrap();
    assert_eq!(result.tier, 0, "{result:?}");
    assert!(result.output.is_empty(), "{result:?}");
}

#[test]
fn runaway_resolver_logs_its_fault_and_the_next_key_is_answered() {
    let rig = Rig::new("insert-resolver-runaway");
    rig.file("file", b"abc\n");
    let host = rig.scripted();
    load(
        &rig,
        &host,
        concat!(
            "use client.resolver\n",
            "use text.open\n",
            "loop: U64 -> resolver.Outcome = n => loop (n + 1)\n",
            "pub resolve: resolver.Input -> resolver.Outcome = input => {\n",
            "    if input.press.key == 120 {\n",
            "        _ = text.open.at \"/module/text/open\"\n",
            "        loop 0\n",
            "    } else if input.press.key == 1114121 {\n",
            "        resolver.Leave ()\n",
            "    } else { resolver.Insert input.press.key }\n",
            "}\n",
        ),
    );
    let ctx = host.own();
    let budget = cell::resolve(&ctx, ROOT, "/self/fipe/budget").unwrap();
    ops::put(&ctx, budget, b"1000".to_vec()).unwrap();
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), rig.clipping(), "", Some("file"), None)
            .unwrap();
    vim.prepare(&host.own());
    typed(&mut tui, "ixz<Esc>");
    assert_eq!(vim.text(), "zabc\n");
    assert_eq!(vim.state().mode, reovim_client_api::mode::NORMAL);
    assert_eq!(vim.resolved_keys(), 3);
    let mut client = rig.client();
    let log = client.resolve("/sys/log").unwrap();
    let entries = reovim_sdk::log::parse(&client.read_all(log).unwrap());
    assert!(
        entries.iter().any(|entry| {
            entry.text().contains("fipe: ")
                && entry.text().contains("budget is exhausted")
        }),
        "{entries:?}"
    );
}

#[test]
fn a_mismatched_resolver_is_logged_and_uses_rust() {
    let rig = Rig::new("insert-resolver-mismatch");
    rig.file("file", b"abc\n");
    let host = rig.scripted();
    load(&rig, &host, "pub resolve: U64 -> U64 = key => key\n");
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), rig.clipping(), "", Some("file"), None)
            .unwrap();
    vim.prepare(&host.own());
    typed(&mut tui, "iz<Esc>");
    assert_eq!(vim.text(), "zabc\n");
    assert_eq!(vim.resolved_keys(), 0);
    let mut client = rig.client();
    let log = client.resolve("/sys/log").unwrap();
    let entries = reovim_sdk::log::parse(&client.read_all(log).unwrap());
    assert!(
        entries
            .iter()
            .any(|entry| { entry.text().contains("insert resolver: Invalid") })
    );
}

#[test]
fn invalid_insert_scalars_are_logged_once_and_the_next_key_runs() {
    for scalar in [0xd800, u64::MAX] {
        let rig = Rig::new(&format!("insert-invalid-{scalar}"));
        rig.file("file", b"abc\n");
        let host = rig.scripted();
        let source = concat!(
            "use client.resolver\n",
            "pub resolve: resolver.Input -> resolver.Outcome = input => {\n",
            "    if input.press.key == 120 { resolver.Insert INVALID }\n",
            "    else if input.press.key == 1114121 { resolver.Leave () }\n",
            "    else { resolver.Insert input.press.key }\n",
            "}\n",
        )
        .replace("INVALID", &scalar.to_string());
        load(&rig, &host, &source);
        let vim = Editor::new();
        let mut tui = opened(
            &host,
            one(vim.clone()),
            rig.clipping(),
            "",
            Some("file"),
            None,
        )
        .unwrap();
        vim.prepare(&host.own());
        typed(&mut tui, "ixz<Esc>");
        assert_eq!(vim.text(), "zabc\n");
        let mut client = rig.client();
        let log = client.resolve("/sys/log").unwrap();
        let entries = reovim_sdk::log::parse(&client.read_all(log).unwrap());
        let messages: Vec<_> = entries
            .iter()
            .map(reovim_sdk::log::Entry::text)
            .filter(|text| text.contains("invalid Unicode scalar"))
            .collect();
        assert_eq!(
            messages,
            [format!("insert resolver: invalid Unicode scalar {scalar}")]
        );
    }
}

#[test]
fn first_frame_and_resize_use_rust_until_the_assembly_prepares() {
    let rig = Rig::new("insert-resolver-after-frame");
    rig.file("file", b"abc\n");
    let host = rig.scripted();
    let vim = Editor::new();
    let mut tui =
        opened(&host, one(vim.clone()), rig.clipping(), "", Some("file"), None)
            .unwrap();
    tui.frame(132, 44).unwrap();
    let ctx = host.own();
    assert!(cell::resolve(&ctx, ROOT, "/self/insert/resolve").is_err());
    typed(&mut tui, "iA");
    assert_eq!(vim.text(), "Aabc\n");
    assert_eq!(vim.resolved_keys(), 0);
    vim.prepare(&ctx);
    assert!(cell::resolve(&ctx, ROOT, "/self/insert/resolve").is_err());
    typed(&mut tui, "B<Esc>");
    assert_eq!(vim.text(), "ABabc\n");
    assert_eq!(vim.resolved_keys(), 0);
    vim.prepare(&ctx);
    assert!(cell::resolve(&ctx, ROOT, "/self/insert/resolve").is_ok());
    typed(&mut tui, "aC<Esc>");
    assert_eq!(vim.text(), "ABCabc\n");
    assert_eq!(vim.resolved_keys(), 2);
}
