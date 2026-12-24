//! User journeys through Vim's declared command and picker doors.

use reovim_client::{
    Host,
    dev::{self, Clip},
};
use reovim_client_api::{NONE, window};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, typed};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use std::rc::Rc;

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Scene {
    fn new(name: &str, init: &str) -> Self {
        Self::with_picker(name, init, true)
    }

    fn with_picker(name: &str, init: &str, picker: bool) -> Self {
        let rig = Rig::new(name);
        rig.file("alpha", b"alpha file\n");
        rig.file("beta", b"beta file\n");
        let host = rig.scripted();
        let editor = Editor::with_init(init.into());
        let vim = editor.clone();
        let dev = dev::boot(
            &host,
            Box::new(move |_| Some(("vim".into(), vim.booted()))),
            Clip::none(),
            "",
            Some("alpha"),
            None,
            "",
        )
        .unwrap();
        if picker {
            let plugin = reovim_plugin_picker::boot();
            host.load("picker", plugin.module, plugin.drivers).unwrap();
        }
        let plugin = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", plugin.module, plugin.drivers).unwrap();
        let mut tui = Tui::open(host.clone(), dev).unwrap();
        frame(&mut tui);
        Self { rig, host, editor, tui }
    }

    fn paste(&mut self, text: &str) {
        let paste = self.editor.keep_paste(text);
        self.tui.key(paste).unwrap();
    }

    fn command(&mut self, command: &str) {
        self.editor.line(&self.host.own(), command).unwrap();
        self.tui.tick().unwrap();
        reovim_rig::finish_write(&self.host, &mut self.tui);
        frame(&mut self.tui);
    }

    fn picker(&self) -> String {
        let ctx = self.host.own();
        let at = |path| cell::resolve(&ctx, ROOT, path).unwrap();
        let view: window::View =
            decode(&ops::bytes(&ctx, at("/self/picker/view")).unwrap())
                .unwrap();
        if view.over == NONE {
            return String::new();
        }
        String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap()
    }

    fn loaded(&mut self) {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(2);
        while self.picker().contains("[loading ") {
            assert!(
                std::time::Instant::now() < deadline,
                "source did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.tui.tick().unwrap();
            frame(&mut self.tui);
        }
    }

    fn draft(&self) -> reovim_kernel_interface::Rd {
        let ctx = self.host.own();
        let at =
            cell::resolve(&ctx, ROOT, "/self/dev/windows/0/current").unwrap();
        decode::<window::View>(&ops::bytes(&ctx, at).unwrap()).unwrap().over
    }
}

#[test]
fn files_binding_narrows_and_opens_through_the_owner_method() {
    let mut s = Scene::new("picker-vim-files", "");
    typed(&mut s.tui, "<Space>ff");
    assert!(s.picker().contains("[loading "));
    s.loaded();
    assert!(s.picker().contains("alpha"), "{}", s.editor.message());
    assert!(s.picker().contains("beta"));
    typed(&mut s.tui, "bet");
    assert!(!s.picker().contains("alpha"));
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.editor.text(), "beta file\n");
    assert_eq!(s.picker(), "");
}

/// The row under the open picker says what became of a paste.
#[test]
fn a_paste_that_is_cut_or_refused_is_said_below_the_open_picker() {
    let mut s = Scene::new("picker-vim-paste", "");
    let plugin = reovim_plugin_notifications::boot();
    s.host.load("notifications", plugin.module, plugin.drivers).unwrap();
    typed(&mut s.tui, "<Space>ff");
    s.loaded();
    s.paste("be\n");
    assert_eq!(s.editor.message(), "");
    for (text, said) in [
        ("ta\nalpha\n", "only the first of 2 lines went in"),
        (&*"y".repeat(253), "E: the paste is too long for this line"),
    ] {
        s.paste(text);
        let shown = frame(&mut s.tui);
        let rows: Vec<_> = shown.lines.iter().rev().take(3).collect();
        assert_eq!(rows[0].trim_end(), said);
        assert_eq!(rows[1].trim_end(), "> beta");
        assert_eq!(rows[2].trim_end(), "Files> beta");
        assert_eq!(usize::from(shown.cursor.0), shown.lines.len() - 3);
    }
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.editor.text(), "beta file\n");
}

#[test]
fn a_refused_paste_keeps_the_choice() {
    let mut s = Scene::new("picker-vim-paste-choice", "");
    typed(&mut s.tui, "<Space>ff");
    s.loaded();
    // The rows there are room for come from the last frame.
    frame(&mut s.tui);
    typed(&mut s.tui, "a<Down>");
    let before = s.picker();
    let chosen = before.lines().find(|row| row.starts_with("> ")).unwrap();
    assert_eq!(before.lines().nth(2), Some(chosen));
    s.paste(&"y".repeat(256));
    assert_eq!(s.picker(), before);
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.editor.text(), format!("{} file\n", &chosen[2..]));
}

/// The search runs again. Until it has the row nothing is chosen.
#[test]
fn a_refused_paste_keeps_the_choice_of_a_live_search() {
    let mut s = Scene::new("picker-grep-paste-choice", "");
    s.grep();
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    typed(&mut s.tui, "<Down>");
    assert!(s.picker().contains("> beta:3:1"), "{}", s.picker());
    s.paste(&"y".repeat(256));
    typed(&mut s.tui, "<CR>");
    assert!(s.picker().starts_with("Grep> needle "), "{}", s.picker());
    s.grep_loaded();
    assert!(s.picker().contains("> beta:3:1"), "{}", s.picker());
    typed(&mut s.tui, "<Up>");
    assert!(s.picker().contains("> beta:2:4"), "{}", s.picker());
}

#[test]
fn buffer_picker_returns_to_the_exact_modified_scratch_draft() {
    let mut s = Scene::new("picker-vim-buffers", "");
    s.command("edit new-file");
    typed(&mut s.tui, "ikept scratch<Esc>");
    let scratch = s.draft();
    s.command("edit! beta");
    typed(&mut s.tui, "<Space>fb");
    assert!(s.picker().contains("[No Name]"));
    typed(&mut s.tui, "No Name<CR>");
    frame(&mut s.tui);
    assert_eq!(s.draft(), scratch);
    assert_eq!(s.editor.text(), "kept scratch");
    s.command("write");
    assert_eq!(s.rig.disk("new-file"), b"kept scratch\n");
}

#[test]
fn command_picker_uses_metadata_then_the_originating_command_path() {
    let mut s = Scene::new("picker-vim-commands", "");
    typed(&mut s.tui, "<M-x>");
    assert!(s.picker().starts_with("Commands> "), "{}", s.editor.message());
    typed(&mut s.tui, "nohlsearch<CR>");
    assert_eq!(s.picker(), "");
    assert_eq!(s.editor.message(), "");
    assert_eq!(s.editor.text(), "alpha file\n");
}

#[test]
fn required_arguments_open_the_shared_prompt_and_user_init_overrides() {
    let mut s = Scene::new("picker-vim-required", "");
    typed(&mut s.tui, "<M-x>");
    typed(&mut s.tui, "grep<CR>");
    let shown = frame(&mut s.tui);
    assert!(shown.lines.iter().any(|line| line == ":grep "));
    typed(&mut s.tui, "<Esc>");
    let mut s = Scene::new("picker-vim-override", "bind <M-x> set ic\n");
    typed(&mut s.tui, "<M-x>");
    assert_eq!(s.picker(), "");
    assert_eq!(s.editor.text(), "alpha file\n");
}

#[test]
fn cancellation_and_source_failure_stop_the_pending_file_job() {
    let mut s = Scene::new("picker-vim-cancel-loading", "");
    typed(&mut s.tui, "<Space>ff<Esc>");
    std::thread::sleep(std::time::Duration::from_millis(30));
    s.tui.tick().unwrap();
    frame(&mut s.tui);
    assert_eq!(s.picker(), "");
    typed(&mut s.tui, "iX<Esc>");
    assert_eq!(s.editor.text(), "Xalpha file\n");

    let mut s = Scene::new("picker-vim-source-failure", "");
    typed(&mut s.tui, "<Space>ff");
    std::fs::remove_dir_all(s.rig.dir()).unwrap();
    s.loaded();
    assert_eq!(s.picker(), "");
    assert!(s.editor.message().contains("picker source refused"));
    typed(&mut s.tui, "iY<Esc>");
    assert_eq!(s.editor.text(), "Yalpha file\n");
}

#[test]
fn a_file_that_became_a_directory_is_refused_at_choice() {
    let mut s = Scene::new("picker-vim-file-revalidation", "");
    typed(&mut s.tui, "<Space>ff");
    s.loaded();
    typed(&mut s.tui, "bet");
    std::fs::remove_file(s.rig.dir().join("beta")).unwrap();
    std::fs::create_dir(s.rig.dir().join("beta")).unwrap();
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.picker(), "");
    assert_eq!(s.editor.text(), "alpha file\n");
    assert!(s.editor.message().contains("picker choice refused"));
}

/// An open Buffer is reached by its name whatever the disk has now.
#[test]
fn an_open_file_that_became_a_directory_is_chosen() {
    for keys in ["<Space>ff", "<Space>fb"] {
        let mut s = Scene::new("picker-vim-open-kind", "");
        s.command("edit beta");
        typed(&mut s.tui, "iX<Esc>");
        s.command("edit alpha");
        typed(&mut s.tui, keys);
        s.loaded();
        typed(&mut s.tui, "bet");
        std::fs::remove_file(s.rig.dir().join("beta")).unwrap();
        std::fs::create_dir(s.rig.dir().join("beta")).unwrap();
        // The row knows of the directory before the choice is made.
        s.command("checktime");
        typed(&mut s.tui, "<CR>");
        frame(&mut s.tui);
        let said = s.editor.message();
        assert_eq!(s.editor.text(), "Xbeta file\n", "{keys}: {said}");
    }
}

#[test]
fn reloading_the_picker_does_not_leave_the_owner_busy() {
    let mut s = Scene::new("picker-vim-reload", "");
    typed(&mut s.tui, "<M-x>");
    s.host.unload("picker").unwrap();
    s.tui.tick().unwrap();
    let plugin = reovim_plugin_picker::boot();
    s.host.load("picker", plugin.module, plugin.drivers).unwrap();
    s.tui.tick().unwrap();
    typed(&mut s.tui, "<M-x>");
    assert!(s.picker().starts_with("Commands> "));
}

#[test]
fn query_byte_limit_refuses_without_editing_the_buffer_or_losing_focus() {
    let mut s = Scene::new("picker-vim-query-limit", "");
    typed(&mut s.tui, "<M-x>");
    typed(&mut s.tui, &"z".repeat(257));
    assert!(s.picker().contains(&"z".repeat(256)));
    assert!(s.editor.message().contains("input refused: NoSpace"));
    assert_eq!(s.editor.text(), "alpha file\n");
    typed(&mut s.tui, "<Esc>");
    assert_eq!(s.picker(), "");
}

impl Scene {
    fn grep(&mut self) {
        self.rig.load("search", reovim_module_search::boot("")).unwrap();
        self.rig.file("beta", b"header\nxx needle here\nneedle end\n");
        typed(&mut self.tui, "<Space>/");
        assert!(
            self.picker().starts_with("Grep> "),
            "{} / {}",
            self.picker(),
            self.editor.message()
        );
    }

    fn grep_turn(&mut self) -> bool {
        let more = self.editor.pick_tick(&self.host.own());
        self.tui.tick().unwrap();
        frame(&mut self.tui);
        more
    }

    fn grep_loaded(&mut self) {
        let settled = (0..500).any(|_| !self.grep_turn());
        assert!(settled, "grep did not finish: {}", self.picker());
    }
}

#[test]
fn live_grep_queues_input_previews_identity_and_lands_at_byte_column() {
    let mut s = Scene::new("picker-grep-land", "");
    s.grep();
    typed(&mut s.tui, "needle");
    assert!(!s.picker().contains("beta:2:4"));
    s.grep_loaded();
    let rows = s.picker();
    assert!(rows.contains("beta:2:4"), "{rows}");
    assert!(rows.contains("beta:3:1"), "{rows}");
    assert!(rows.contains("xx needle here"), "{rows}");
    assert!(rows.contains("2 found"), "{rows}");
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.picker(), "");
    assert_eq!(s.editor.text(), "header\nxx needle here\nneedle end\n");
    s.editor.line(&s.host.own(), "point --col").unwrap();
    let point = s.editor.message();
    assert!(point.ends_with(":2:4"), "{point}");
}

#[test]
fn invalid_and_empty_grep_queries_cancel_old_work_and_restore_focus() {
    let mut s = Scene::new("picker-grep-edit", "");
    s.grep();
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    typed(&mut s.tui, "[");
    s.grep_loaded();
    assert!(s.picker().contains("beta:2:4"));
    assert!(s.picker().contains("Pattern refused"));
    typed(&mut s.tui, "<CR>");
    assert!(s.picker().starts_with("Grep> "));
    assert_eq!(s.editor.text(), "alpha file\n");
    typed(&mut s.tui, "<C-u>");
    s.grep_loaded();
    assert!(!s.picker().contains("beta:2:4"));
    typed(&mut s.tui, "<Esc>ikept<Esc>");
    assert!(s.editor.text().starts_with("kept"));
    s.command("sg");
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    assert!(s.picker().contains("beta:2:4"));
}

#[test]
fn two_hundred_character_query_coalesces_and_results_keep_advancing() {
    let mut s = Scene::new("picker-grep-paste", "");
    s.grep();
    let query = format!("{}needle", r"\c".repeat(97));
    assert_eq!(query.len(), 200);
    for character in query.chars() {
        s.tui.key(reovim_client_api::Key::Char(character)).unwrap();
        frame(&mut s.tui);
        s.grep_turn();
    }
    s.grep_loaded();
    assert!(s.picker().contains("beta:2:4"), "{}", s.picker());
}

#[test]
fn grep_reports_denied_files_and_bounds_preview_without_losing_good_rows() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Scene::new("picker-grep-denied", "");
    s.grep();
    s.rig.file("denied", b"needle\n");
    std::fs::set_permissions(
        s.rig.dir().join("denied"),
        std::fs::Permissions::from_mode(0o0),
    )
    .unwrap();
    let body = format!("{}needle\nthird must not appear\n", "한".repeat(2000));
    s.rig.file("long", body.as_bytes());
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    assert!(s.picker().contains("1 failed"), "{}", s.picker());
    assert!(s.picker().contains("beta:2:4"));
    typed(&mut s.tui, "<C-n><C-n>");
    s.grep_loaded();
    let rows = s.picker();
    assert!(rows.contains("long:1:6001"), "{rows}");
    assert!(!rows.contains("third must not appear"));
    assert!(rows.contains("..."));
}

#[test]
fn selecting_a_changed_grep_source_is_refused_and_focus_returns() {
    let mut s = Scene::new("picker-grep-changed", "");
    s.grep();
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    s.rig.file("beta", b"changed source\n");
    typed(&mut s.tui, "<CR>");
    frame(&mut s.tui);
    assert_eq!(s.picker(), "");
    assert_eq!(s.editor.text(), "alpha file\n");
    assert!(s.editor.message().contains("Stale"), "{}", s.editor.message());
    typed(&mut s.tui, "iworks<Esc>");
    assert!(s.editor.text().starts_with("works"));
}

#[test]
fn valid_grep_edits_seek_the_same_view_with_fresh_progress_identity() {
    let mut s = Scene::new("picker-grep-seek", "");
    s.grep();
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    let host = s.host.clone();
    let ctx = host.own();
    let root = cell::resolve(&ctx, ROOT, "/module/search").unwrap();
    let view = ops::children(&ctx, root)
        .unwrap()
        .into_iter()
        .find(|rd| cell::resolve(&ctx, *rd, "matches").is_ok())
        .unwrap();
    let progress = cell::resolve(&ctx, view, "progress").unwrap();
    typed(&mut s.tui, "<BS>e");
    assert_eq!(cell::resolve(&ctx, view, "progress").unwrap(), progress);
    s.grep_turn();
    let fresh = cell::resolve(&ctx, view, "progress").unwrap();
    assert_ne!(fresh, progress);
    assert!(ops::info(&ctx, progress).is_err());
    s.grep_loaded();
    assert!(s.picker().contains("beta:2:4"));
    typed(&mut s.tui, "[");
    s.grep_loaded();
    assert!(ops::info(&ctx, view).is_err());
    assert!(s.picker().contains("beta:2:4"));
}

#[test]
fn reloaded_picker_starts_a_fresh_live_producer_epoch_domain() {
    let mut s = Scene::new("picker-grep-reload", "");
    s.grep();
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    s.host.unload("picker").unwrap();
    let plugin = reovim_plugin_picker::boot();
    s.host.load("picker", plugin.module, plugin.drivers).unwrap();
    s.command("sg");
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    assert!(s.picker().contains("beta:2:4"), "{}", s.editor.message());
}

#[test]
fn directory_cli_and_live_picker_share_dfs_byte_rows() {
    use reovim_kernel_interface::{Calls as _, Rights};
    use reovim_sdk::command_stream::{self, Read, Stream};
    let mut s = Scene::new("picker-cli-equality", "");
    s.grep();
    s.rig.file("alpha", "한 needle needle\n".as_bytes());
    typed(&mut s.tui, "needle");
    s.grep_loaded();
    let picker = s.picker();
    let host = s.rig.utilities();
    let ctx = host.own();
    let result = reovim_rig::bins::line(
        &ctx,
        "/self/term",
        "grep_dir \"needle\" /module/fs/root",
    )
    .unwrap();
    assert_eq!(result.tier, 0, "{result:?}");
    let h = ctx.open(result.stream, Rights::READ).unwrap();
    let mut caller: &dyn reovim_kernel_interface::Calls = &ctx;
    let mut output = Vec::new();
    for _ in 0..1000 {
        match command_stream::Call(&mut caller, h)
            .read(command_stream::Request { stream: Stream::Out, len: 65536 })
            .unwrap()
        {
            Read::Data(bytes) => output.extend(bytes),
            Read::Pending => {}
            Read::Eof => break,
        }
    }
    ops::close(&ctx, h).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert_eq!(
        output,
        concat!(
            "alpha:1:5:한 needle needle\n",
            "alpha:1:12:한 needle needle\n",
            "beta:2:4:xx needle here\n",
            "beta:3:1:needle end\n",
        )
    );
    let expected = ["alpha:1:5", "alpha:1:12", "beta:2:4", "beta:3:1"];
    let positions = expected.map(|row| picker.find(row).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{picker}");
}

#[test]
fn buffer_list_binding_selects_the_filtered_buffer() {
    let mut s = Scene::new("picker-buffer-list-binding", "");
    s.command("edit beta");
    typed(&mut s.tui, "<Space>bl");
    let list = s.picker();
    assert!(list.contains("alpha") && list.contains("beta"), "{list}");
    typed(&mut s.tui, "alpha<CR>");
    assert_eq!(s.editor.text(), "alpha file\n");
}

#[test]
fn grouped_grep_finds_a_word_in_another_buffer() {
    let mut s = Scene::new("picker-grouped-grep", "");
    s.rig.load("search", reovim_module_search::boot("")).unwrap();
    typed(&mut s.tui, "<Space>sgbeta");
    s.grep_loaded();
    assert!(s.picker().contains("beta:1:1"), "{}", s.picker());
    typed(&mut s.tui, "<CR>");
    assert_eq!(s.editor.text(), "beta file\n");
}

#[test]
fn command_search_shows_live_keys_aliases_arguments_and_docs() {
    let mut s = Scene::new("picker-commands-live-keys", "");
    typed(&mut s.tui, "<Space>sCquit");
    let rows = s.picker();
    assert!(rows.contains(":qa  <Leader>qa  Quit all"), "{rows}");
    typed(&mut s.tui, "<Esc>");
    s.command("bind gx \"edit beta\" \"Visit beta\"");
    typed(&mut s.tui, "<Space>sCgx");
    let rows = s.picker();
    assert!(rows.contains(":edit beta  gx  Visit beta"), "{rows}");
    typed(&mut s.tui, "<CR>");
    assert_eq!(s.editor.text(), "beta file\n");
    s.command("bind gx");
    typed(&mut s.tui, "<Space>sCgx");
    assert!(!s.picker().contains(":edit beta  gx"));
}

fn bound_command(binding: &str) -> &str {
    let mut args = binding.split_whitespace().skip(1).peekable();
    while args.peek() == Some(&"-in") {
        args.next();
        args.next().unwrap();
    }
    args.nth(1).unwrap().trim_matches('"')
}

#[test]
fn every_installed_default_names_a_command() {
    for picker in [false, true] {
        let s = Scene::with_picker("picker-default-commands", "", picker);
        let ctx = s.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/keymap").unwrap();
        let map = String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap();
        let names = reovim_rig::listed(&s.host, "/self/vim/bin");
        for binding in map.lines() {
            let name = bound_command(binding);
            assert!(names.iter().any(|n| n == name), "{binding}");
        }
        let alt = if picker { "pick commands" } else { "cli" };
        assert!(map.contains(&format!("bind <M-x> \"{alt}\"")));
        assert_eq!(map.contains("bind <Leader>fb "), picker);
    }
}
