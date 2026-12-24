//! The typed command providers retain Vim's effects and messages.

mod common;

use std::rc::Rc;

use common::one;
use reovim_client::Host;
use reovim_client_tui::Tui;
use reovim_kernel_interface::Ty;
use reovim_plugin_vim::bins::declared;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};
use reovim_sdk::dynamic::{self, Value};
use reovim_sdk::env::{self, Level};
use reovim_sdk::{cell, ops, walk::ROOT};

fn over(name: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("file", b"a b\ntwo\na b\n");
    rig.file("other", b"other\n");
    let host = rig.scripted();
    let search = reovim_module_search::boot("");
    host.load("search", search.module, search.drivers).unwrap();
    let editor = Editor::new();
    let tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    (rig, host, editor, tui)
}

fn set(host: &Host, key: &str, value: &str) {
    let ctx = host.own();
    let home = cell::resolve(&ctx, ROOT, "/self/vim").unwrap();
    env::set(&ctx, home, Level::Surface, key, value).unwrap();
}

fn value(host: &Host, name: &str, args: &[(&str, Value)]) -> Value {
    let ctx = host.own();
    let rd =
        cell::resolve(&ctx, ROOT, &format!("/self/vim/bin/{name}")).unwrap();
    let (hash, method) = ops::method(&ctx, rd, "value").unwrap();
    let input = Value::Record(vec![
        ("surface".into(), Value::Utf8("/self/vim".into())),
        (
            "args".into(),
            Value::Record(
                args.iter()
                    .map(|(name, value)| ((*name).into(), value.clone()))
                    .collect(),
            ),
        ),
    ]);
    let input = dynamic::encode(&method.input, &input).unwrap();
    let output = ops::call(&ctx, rd, hash, &method, input).unwrap();
    dynamic::decode(&method.output, &output).unwrap()
}

fn text(value: &str) -> Value {
    Value::Utf8(value.into())
}

fn ok(value: Value) -> Value {
    Value::Choice("Ok".into(), Box::new(value))
}

#[test]
fn declarations_expose_arguments_without_the_ex_environment() {
    for (name, declaration) in declared() {
        let method = &declaration.methods[0];
        assert_eq!(method.number, 1, "{name}");
        assert_eq!(method.name, "value", "{name}");
        declaration.check().unwrap();
        let Ty::Record(_, request) = &method.input else { panic!("request") };
        let Ty::Record(_, args) = &request[1].ty else { panic!("args") };
        assert!(
            args.iter().all(|f| !matches!(
                f.name.as_str(),
                "address" | "range" | "bang"
            )),
            "{name}"
        );
    }
}

#[test]
fn cancel_without_a_pending_flush_reports_that_and_keeps_the_text() {
    let (_rig, host, editor, mut tui) = over("cancel-no-write");
    let before = editor.text();
    assert_eq!(value(&host, "cancel", &[]), ok(text("no pending write")));
    typed(&mut tui, ":cancel<CR>");
    assert_eq!(reovim_rig::said(&mut tui), "no pending write");
    assert_eq!(editor.text(), before);
}

#[test]
fn file_substitution_options_and_binding_keep_their_text() {
    let (rig, host, editor, mut tui) = over("commands-text");
    assert_eq!(
        value(&host, "write", &[("path", text("my file"))]),
        ok(text("writing"))
    );
    tui.tick().unwrap();
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("my file"), b"a b\ntwo\na b\n");
    assert_eq!(
        value(&host, "substitute", &[("spec", text("/a b/c d/"))]),
        ok(text(""))
    );
    assert_eq!(editor.text(), "c d\ntwo\na b\n");
    assert_eq!(
        value(&host, "set", &[("options", text("ic hls"))]),
        ok(text("ignorecase: on, hlsearch: on"))
    );
    assert_eq!(common::cat(&host, "options/ignorecase"), "1\n");
    assert_eq!(
        value(
            &host,
            "bind",
            &[
                ("keys", text("<C-r>")),
                ("line", text("search --backward")),
                ("doc", text("")),
                ("conditions", text(""))
            ]
        ),
        ok(Value::Unit)
    );
    assert!(common::cat(&host, "keymap").contains("search --backward"));
}

#[test]
fn range_and_global_use_the_existing_address_resolver() {
    let (_rig, host, editor, _tui) = over("commands-range");
    set(&host, "range", "2");
    assert_eq!(
        value(&host, "delete", &[("register", text(""))]),
        ok(Value::Unit)
    );
    assert_eq!(editor.text(), "a b\na b\n");
    set(&host, "range", "%");
    assert_eq!(
        value(&host, "global", &[("spec", text("/a/s/b/z/"))]),
        ok(text(""))
    );
    assert_eq!(editor.text(), "a z\na z\n");
    let rejected = value(&host, "edit", &[("path", text("other"))]);
    assert_eq!(
        rejected,
        Value::Choice("Err".into(), Box::new(text("E481: No range allowed")))
    );
}

#[test]
fn point_search_goto_and_plain_values_keep_their_effects() {
    let (_rig, host, editor, _tui) = over("commands-position");
    assert_eq!(
        value(&host, "goto", &[("locator", text("2"))]),
        ok(Value::Unit)
    );
    assert_eq!(editor.position(), (1, 0));
    let locator = value(
        &host,
        "point",
        &[
            ("col", Value::Bool(false)),
            ("relative", Value::Bool(true)),
            ("yank", Value::Bool(false)),
            ("text", Value::Bool(false)),
            ("host", Value::Bool(false)),
        ],
    );
    assert_eq!(locator, ok(text("file:2")));
    assert_eq!(
        value(
            &host,
            "search",
            &[("backward", Value::Bool(false)), ("pattern", text("a b")),]
        ),
        ok(Value::Unit)
    );
    assert_eq!(editor.position(), (2, 0));
    assert_eq!(value(&host, "nohlsearch", &[]), ok(Value::Unit));
}

#[test]
fn bang_and_numbered_commands_preserve_unsaved_protection() {
    let (_rig, host, editor, mut tui) = over("commands-protection");
    typed(&mut tui, "ix<Esc>");
    let result = value(&host, "quit", &[]);
    assert_eq!(
        result,
        Value::Choice(
            "Err".into(),
            Box::new(text(
                "E37: No write since last change (add ! to override)"
            ))
        )
    );
    set(&host, "bang", "true");
    assert_eq!(value(&host, "edit", &[("path", text("other"))]), ok(text("")));
    tui.tick().unwrap();
    assert_eq!(editor.text(), "other\n");
    assert_eq!(value(&host, "buffer", &[("name", text("0"))]), ok(text("")));
    tui.tick().unwrap();
    assert_eq!(editor.text(), "xa b\ntwo\na b\n");
}
