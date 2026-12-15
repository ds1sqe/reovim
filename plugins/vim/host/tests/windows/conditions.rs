//! Situational bindings through the window owner and the live keymap.
use super::{Editor, Windows, common, read_current};
use common::{cat, completed};
use reovim_client_api::chrome::keymap;
use reovim_kernel_interface::{Calls, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

fn kind(it: &Windows, window: Rd) -> String {
    let ctx = it.host.own();
    let rd = ops::lookup(&ctx, window, "kind").unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

fn hints(it: &Windows) -> Vec<String> {
    let own = it.host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/vim/keymap").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let result = keymap::Call(&mut ctx, h).current().unwrap();
    ops::close(ctx, h).unwrap();
    result.bindings.into_iter().map(|b| b.doc).collect()
}

#[test]
fn directory_q_after_recording() {
    let (it, mut tui) = Windows::with_tui("directory-q");
    let mut go = |keys| completed(&it.host, &mut tui, keys);
    go(":e dir<CR>");
    let listing = it.api(read_current).unwrap().window;
    go("<C-w>wqa<C-w>w");
    assert_eq!(cat(&it.host, "recording"), "a\n");
    go("q");
    assert_eq!(cat(&it.host, "recording"), "");
    assert_eq!(it.api(read_current).unwrap().window, listing);
    go("fq");
    assert_eq!(it.api(read_current).unwrap().window, listing);
    go("q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    go("qaix<Esc>q@a");
    assert!(it.editor.text().starts_with("xxalpha"));
}

#[test]
fn kind_and_hints_follow_the_owner() {
    let (it, mut tui) = Windows::with_tui("conditional-hints");
    let mut go = |keys| completed(&it.host, &mut tui, keys);
    it.editor
        .line(
            &it.host.own(),
            r#"bind -in window.kind=directory <Leader>z "quit" "Dismiss""#,
        )
        .unwrap();
    it.editor.line(&it.host.own(), r#"bind <Leader>z "2" "Fallback""#).unwrap();
    go(":e dir<CR><Space>");
    let listing = it.api(read_current).unwrap().window;
    assert!(hints(&it).contains(&"Dismiss".into()));
    assert!(!hints(&it).contains(&"Fallback".into()));
    assert!(hints(&it).contains(&"Directory explorer".into()));
    assert_eq!(kind(&it, listing), "directory\n");
    assert_eq!(kind(&it, it.first), "text\n");
    go("<Esc>q<Space>");
    assert!(!hints(&it).contains(&"Dismiss".into()));
    assert!(hints(&it).contains(&"Fallback".into()));
    assert!(hints(&it).contains(&"Directory explorer".into()));
    go("<Esc>:help<CR>");
    assert_eq!(kind(&it, it.api(read_current).unwrap().window), "output\n");
    go("q:set explorer=window<CR>:e dir<CR>");
    assert_eq!(kind(&it, it.first), "directory\n");
    go("q");
    assert_eq!(kind(&it, it.first), "text\n");
}

#[test]
fn user_removes_only_the_directory_binding() {
    let init = "bind -in window.kind=directory q \"\"\n";
    let it = Windows::starting_at(
        "unbind-directory",
        false,
        Editor::with_init(init.into()),
        Some("a"),
    );
    it.typed(":set explorer=window<CR>:e dir<CR>");
    it.typed("q");
    assert_eq!(cat(&it.host, "pending"), "q");
    assert!(!cat(&it.host, "keymap").contains("bind -in "));
    assert_eq!(kind(&it, it.first), "directory\n");
}

#[test]
fn specificity_then_later_line_after_leader_change() {
    let (it, mut tui) = Windows::with_tui("condition-order");
    let line = |text| it.editor.line(&it.host.own(), text).unwrap();
    line("bind -in window.kind=text <Leader>z 2");
    line("bind -in window.kind=text ,z 3");
    line("bind ,z 4");
    line("set leader=,");
    let replay = cat(&it.host, "keymap");
    let copy = Windows::starting_at(
        "order-copy",
        true,
        Editor::with_init(replay),
        Some("a"),
    );
    copy.typed(":set leader=,<CR>,z");
    assert!(cat(&copy.host, "point").trim().ends_with(":3"));
    completed(&it.host, &mut tui, ",z");
    assert!(cat(&it.host, "point").trim().ends_with(":3"));
    line("bind -in window.kind=text ,z \"\"");
    completed(&it.host, &mut tui, ",z");
    assert!(cat(&it.host, "point").trim().ends_with(":4"));
}

#[test]
fn replay_and_unknown_facts() {
    let it = Windows::new("conditions-script");
    let line = |text| it.editor.line(&it.host.own(), text).unwrap();
    line("bind -in missing=x -in window.kind=text z 2");
    line("bind -in window.kind=text -in missing=x z 3");
    line("bind -in window.kind=other zx 4");
    line("bind -in window.kind=text z 1");
    let map = cat(&it.host, "keymap");
    assert!(map.contains("bind -in window.kind=text -in missing=x z 3\n"));
    assert!(!map.contains("missing=x -in"));
    assert!(map.contains("bind -in window.kind=directory q \"quit\""));
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let messages =
        reovim_client_region::messages::parse(&ops::bytes(&ctx, rd).unwrap())
            .unwrap();
    let mut warnings = messages.iter().filter(|m| m.text.contains("unserved"));
    assert!(warnings.next().unwrap().text.contains("missing"));
    assert!(warnings.next().is_none());
    let copy = Windows::starting_at(
        "conditions-copy",
        true,
        Editor::with_init(map.clone()),
        Some("a"),
    );
    assert_eq!(cat(&copy.host, "keymap"), map);
    copy.typed("Gz");
    assert!(cat(&copy.host, "point").trim().ends_with(":1"));
}

#[test]
fn invalid_conditions() {
    let it = Windows::new("invalid-conditions");
    for bad in ["x", "=x", "x=", "x=y=z", "x=y -in x=z"] {
        let line = format!("bind -in {bad} z 3");
        it.editor.line(&it.host.own(), &line).unwrap();
        assert!(it.editor.message().contains("E474"), "{line}");
    }
}

#[test]
fn on_demand_hints_obey_focus_recording_and_pending_input() {
    let (it, mut tui) = Windows::with_tui("hints-by-focus");
    let mut go = |keys| completed(&it.host, &mut tui, keys);
    let listing = || hints(&it).contains(&"Close the listing".into());
    go("g?");
    assert!(!listing());
    go(":e dir<CR>g?");
    assert!(listing());
    go("<C-w>wqa<C-w>wg?");
    assert!(!listing());
    go("q");
    assert_eq!(cat(&it.host, "recording"), "");
    for prefix in ["2", "d", "\"a", "f", "<C-w>"] {
        go(prefix);
        go("g?");
        assert!(hints(&it).is_empty(), "{prefix}");
        go("<Esc>");
    }
    go("g?q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
}

#[test]
fn tool_keys_override_the_general_map_on_demand() {
    let (it, mut tui) = Windows::with_tui("tool-hints");
    for key in ["a", "x", "q"] {
        let bind = format!(r#"bind {key} "2" "General {key}""#);
        it.editor.line(&it.host.own(), &bind).unwrap();
    }
    let mut go = |keys| completed(&it.host, &mut tui, keys);
    go("g?");
    assert!(hints(&it).contains(&"General a".into()));
    go(":e dir<CR>g?");
    let shown = hints(&it);
    assert!(shown.contains(&"Create entry".into()));
    assert!(shown.contains(&"Close the listing".into()));
    assert!(!shown.contains(&"General a".into()));
    assert!(!shown.contains(&"General q".into()));
    go("q:options<CR>g?");
    let shown = hints(&it);
    assert!(shown.contains(&"Edit option".into()));
    assert!(shown.contains(&"Restore options".into()));
    assert!(!shown.contains(&"General x".into()));
    assert!(!shown.contains(&"General q".into()));
}
