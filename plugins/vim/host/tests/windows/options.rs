//! Live option previews and the values exposed by every set form.
use super::{Windows, common, ops, read_current};
use reovim_plugin_vim::options::OPTIONS;
use reovim_sdk::{cell, walk::ROOT};

#[test]
fn options_preview_changes_the_origin_and_escape_restores_every_value() {
    let (it, mut tui) = options_scene("options-preview");
    let before = super::options(&it, it.first);
    let original = all_values(&it);
    common::completed(&it.host, &mut tui, ":options<CR>");
    let list = it.api(read_current).unwrap().window;
    assert_ne!(list, it.first, "{:?}", tui.frame(80, 23).unwrap());
    common::completed(&it.host, &mut tui, "/^wrap<CR>x");
    assert_ne!(super::options(&it, it.first).wrap, before.wrap);
    common::completed(&it.host, &mut tui, "/^number<CR>x");
    assert_ne!(super::options(&it, it.first).number, before.number);
    common::completed(&it.host, &mut tui, "/^colorscheme<CR>x");
    assert_eq!(common::cat(&it.host, "options/colorscheme"), "alternate\n");
    common::completed(&it.host, &mut tui, ":set kinetic! ic so=9<CR>");
    common::completed(&it.host, &mut tui, "<Esc>");
    assert_eq!(it.editor.message(), "Options restored");
    assert!(!tui.frame(80, 23).unwrap().status.contains("number: on"));
    assert_eq!(all_values(&it), original);
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(super::options(&it, it.first), before);
    assert_eq!(common::cat(&it.host, "options/colorscheme"), "default\n");
}

#[test]
fn options_enter_keeps_values_and_x_with_a_count_reaches_vim() {
    let (it, mut tui) = options_scene("options-keep");
    common::completed(&it.host, &mut tui, "<Space>uo");
    assert_ne!(
        it.api(read_current).unwrap().window,
        it.first,
        "{:?}",
        tui.frame(80, 23).unwrap()
    );
    common::completed(&it.host, &mut tui, "/^wrap<CR>2x");
    assert!(it.editor.message().contains("E21"), "{}", it.editor.message());
    assert!(!super::options(&it, it.first).wrap);
    common::completed(&it.host, &mut tui, "x/^signcolumn<CR>x");
    common::completed(&it.host, &mut tui, "<C-u>set scl=yes<CR>x<Esc>");
    assert_eq!(super::options(&it, it.first).signcolumn, "yes");
    common::completed(&it.host, &mut tui, "/^scrolloff<CR>x");
    let row = tui.frame(80, 23).unwrap();
    assert!(row.lines.last().unwrap().contains(":set scrolloff=0"), "{row:?}");
    common::completed(&it.host, &mut tui, "<BS>3<CR>");
    assert_eq!(super::options(&it, it.first).scrolloff, 3);
    common::completed(&it.host, &mut tui, "<CR>");
    assert_eq!(it.editor.message(), "Options kept");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(super::options(&it, it.first).wrap);
    assert_eq!(super::options(&it, it.first).scrolloff, 3);
}

fn options_scene(name: &str) -> (Windows, reovim_client_tui::Tui) {
    let (it, tui) = Windows::with_tui(name);
    let search = reovim_module_search::boot("");
    it.host.load("search", search.module, search.drivers).unwrap();
    (it, tui)
}

fn all_values(it: &Windows) -> Vec<(&'static str, Vec<u8>)> {
    let ctx = it.host.own();
    let root = cell::resolve(&ctx, ROOT, "/self/vim/options").unwrap();
    OPTIONS
        .iter()
        .map(|o| {
            let rd = ops::lookup(&ctx, root, o.name).unwrap();
            (o.name, ops::bytes(&ctx, rd).unwrap())
        })
        .collect()
}

#[test]
fn every_boolean_cell_supports_on_off_toggle_query_and_reset() {
    let (it, _tui) = options_scene("options-boolean-forms");
    let ctx = it.host.own();
    for spec in OPTIONS.iter().filter(|s| s.boolean()) {
        let name = spec.name;
        let cell = format!("options/{name}");
        let set = |word: &str| {
            it.editor.line(&ctx, &format!("set {word}")).unwrap();
            it.editor.message()
        };
        set(&format!("{name}&"));
        let default = common::cat(&it.host, &cell);
        set(name);
        assert_eq!(common::cat(&it.host, &cell), "1\n", "{name}");
        assert_eq!(set(&format!("no{name}")), format!("{name}: off"));
        assert_eq!(set(&format!("{name}!")), format!("{name}: on"));
        assert_eq!(set(&format!("inv{name}")), format!("{name}: off"));
        assert_eq!(set(&format!("{name}?")), format!("{name}: off"));
        set(&format!("{name}&"));
        assert_eq!(common::cat(&it.host, &cell), default, "{name}");
    }
}

#[test]
fn closing_or_replacing_a_preview_restores_its_options() {
    for keys in ["q", ":close<CR>", ":ls<CR>"] {
        let (it, mut tui) = options_scene("options-close");
        let original = all_values(&it);
        common::completed(&it.host, &mut tui, ":options<CR>Gx");
        assert!(super::options(&it, it.first).wrap);
        common::completed(&it.host, &mut tui, keys);
        tui.frame(80, 23).unwrap();
        assert!(!super::options(&it, it.first).wrap, "{keys}");
        assert_eq!(all_values(&it), original, "{keys}");
    }
}

#[test]
fn an_invalid_word_preserves_success_and_reports_both_in_history() {
    use reovim_client_region::messages;
    let (it, mut tui) = options_scene("options-partial-success");
    common::completed(&it.host, &mut tui, ":set nu so=3 bogus nowrap<CR>");
    assert_eq!(it.editor.message(), "E518: Unknown option: bogus");
    assert!(super::options(&it, it.first).number);
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let notices = messages::parse(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    assert!(notices.iter().any(|m| m.text == "number: on, scrolloff: 3"));
    assert!(notices.iter().any(|m| m.text == "E518: Unknown option: bogus"));
}

#[test]
fn escape_from_the_last_tile_restores_the_file_and_options() {
    let (it, mut tui) = options_scene("options-last-tile");
    let file = it.view(it.first).over;
    let original = all_values(&it);
    common::completed(&it.host, &mut tui, ":options<CR>Gx:set ic<CR>");
    assert_ne!(it.api(read_current).unwrap().window, it.first);
    assert!(super::options(&it, it.first).wrap);
    common::completed(&it.host, &mut tui, "<C-w>o<Esc>");
    let window = it.api(read_current).unwrap().window;
    assert_eq!(it.view(window).over, file);
    assert_eq!(all_values(&it), original);
}
