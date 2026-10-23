use super::*;

#[test]
fn declared_listing_renders_and_filters_at_each_surface() {
    use reovim_sdk::env::{self, Level};
    let rig = Rig::new("fipe-listing");
    for name in ["gamma", "alpha", "beta"] {
        rig.file(name, b"");
    }
    let host = rig.scripted();
    let coreutils = reovim_module_coreutils::boot("");
    host.load("coreutils", coreutils.module, coreutils.drivers).unwrap();
    let colon = env::surface();
    host.load("colon", colon.module, colon.drivers).unwrap();
    let ctx = host.own();
    for surface in ["/self/term", "/self/colon"] {
        let home = cell::resolve(&ctx, ROOT, surface).unwrap();
        for (width, expected) in [
            ("0", "alpha\nbeta\ngamma\n"),
            ("80", "alpha  beta  gamma\n"),
            ("12", "alpha  gamma\nbeta\n"),
        ] {
            env::set(&ctx, home, Level::Surface, "screen", width).unwrap();
            let got = line(&ctx, surface, "ls /module/fs/root");
            assert_eq!(got.tier, 0, "{got:?}");
            assert_eq!(decoded(&got.output), expected);
        }
        let filtered = line(&ctx, surface, "ls /session | where container");
        assert_eq!(filtered.tier, 0, "{filtered:?}");
    }
}

#[test]
fn finite_coreutils_keep_bytes_and_pipeline_values() {
    let rig = Rig::new("fipe-coreutils");
    rig.file("raw", &[0, 255, b'x', b'\n']);
    rig.file("words", b"other\ntext\n");
    std::fs::create_dir(rig.dir().join("dir")).unwrap();
    let host = rig.scripted();
    let coreutils = reovim_module_coreutils::boot("");
    host.load("coreutils", coreutils.module, coreutils.drivers).unwrap();
    let ctx = host.own();
    for (command, expected) in [
        ("cat /module/fs/root/raw", &[0, 255, b'x', b'\n'][..]),
        ("typed: Vec<U8> = [0, 255]\ntyped", &[0, 255][..]),
        ("\"a\\nb\" | grep \"a\"", &b"a\n"[..]),
        ("[1, 2]", &b"[1, 2]\n"[..]),
        ("ls /module | grep \"text\"", &b"text\n"[..]),
        ("cat /module/fs/root/words | grep \"text\"", &b"text\n"[..]),
    ] {
        let result = line(&ctx, "/self/term", command);
        assert_eq!(result.tier, 0, "{command}: {result:?}");
        assert_eq!(result.output, expected, "{command}");
    }
    for source in ["grep \"missing\"", "\"text\" | grep \"missing\""] {
        let empty = line(&ctx, "/self/term", source);
        assert_eq!(empty.tier, 0, "{empty:?}");
        assert_eq!(empty.output, b"");
    }
    let pattern = line(&ctx, "/self/term", r#"grep "a\\{2}""#);
    assert_eq!(pattern.tier, 1, "{pattern:?}");
    assert_eq!(pattern.output, b"grep: invalid pattern\n");
    let filtered =
        line(&ctx, "/self/term", "ls /module/fs/root | where container");
    assert_eq!(filtered.tier, 0, "{filtered:?}");
    assert_eq!(filtered.output, b"dir\n");
    let entries = line(
        &ctx,
        "/self/term",
        concat!(
            "entries = (ls /module/fs/root).entries\n",
            "entries | filter container",
        ),
    );
    assert_eq!(entries.tier, 0, "{entries:?}");
    assert!(decoded(&entries.output).contains("\"dir\""));
    assert!(!decoded(&entries.output).contains("\"raw\""));
    let empty = line(&ctx, "/self/term", "entries | filter (entry => False)");
    assert_eq!(empty.tier, 0, "{empty:?}");
    assert_eq!(empty.output, b"[]\n");
    let refused =
        line(&ctx, "/self/term", "cat /module/fs/root/raw | grep \"x\"");
    assert_eq!(refused.tier, 1, "{refused:?}");
    assert_eq!(refused.output, b"grep: invalid UTF-8 input\n");
    for command in ["stat /module/text", "tree /module/text -L 2"] {
        let mut shell = reovim_client_sh::Shell::default();
        let old = reovim_client_sh::run(&ctx, &mut shell, command).unwrap();
        let got = line(&ctx, "/self/term", command);
        assert_eq!(got.tier, 0, "{got:?}");
        assert_eq!(got.output, old.out);
    }
}

#[test]
fn typed_script_load_uses_the_calling_surface_session() {
    let rig = Rig::new("fipe-typed-load");
    rig.file("math.fipe", b"pub add: I64 -> I64 = n => n + 1");
    rig.file("bad.fipe", b"pub bad: I64 = True");
    let host = rig.scripted();
    let ctx = host.own();
    let loaded = line(&ctx, "/self/term", "load -l /module/fs/root/math.fipe");
    assert_eq!(loaded.tier, 0, "{loaded:?}");
    assert_eq!(line(&ctx, "/self/term", "math.add 2").output, b"3\n");
    let refused = line(&ctx, "/self/term", "load -l /module/fs/root/bad.fipe");
    assert_eq!(refused.tier, 2, "{refused:?}");
    assert!(refused.diagnostics.contains("bad.fipe:1:"), "{refused:?}");
    assert_eq!(line(&ctx, "/self/term", "math.add 2").output, b"3\n");
    assert!(cell::resolve(&ctx, ROOT, "/self/bad").is_err());
}

fn with_utilities(rig: &Rig) -> std::rc::Rc<reovim_client::Host> {
    let host = rig.scripted();
    let utilities = reovim_module_sysutils::boot("");
    host.load("sysutils", utilities.module, utilities.drivers).unwrap();
    host
}

#[test]
fn declared_sysutils_keep_the_finite_oracle_and_screen_effects() {
    let rig = Rig::new("fipe-sysutils");
    let host = with_utilities(&rig);
    reovim_client::dev::boot(
        &host,
        Box::new(|_| None),
        reovim_client::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let ctx = host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    ops::put(&ctx, log, b"<3>command oracle".to_vec()).unwrap();
    for command in [
        "log 5",
        "dmesg -t",
        "dmesg -tx",
        "dmesg -t -x",
        "dmesg -T",
        "dmesg -tx -l err",
    ] {
        let mut shell = reovim_client_sh::Shell::default();
        let expected =
            reovim_client_sh::run(&ctx, &mut shell, command).unwrap().out;
        let got = line(&ctx, "/self/term", command);
        assert_eq!(got.tier, 0, "{command}: {got:?}");
        assert_eq!(got.output, expected, "{command}");
    }
    for command in ["date", "uptime"] {
        let old = || {
            reovim_client_sh::run(
                &ctx,
                &mut reovim_client_sh::Shell::default(),
                command,
            )
            .unwrap()
            .out
        };
        let before = old();
        let got = line(&ctx, "/self/term", command);
        let after = old();
        assert_eq!(got.tier, 0, "{got:?}");
        assert!(got.output == before || got.output == after, "{got:?}");
    }
    let screen = cell::resolve(&ctx, ROOT, "/self/dev/display/0/text").unwrap();
    ops::put(
        &ctx,
        screen,
        reovim_sdk::encode(&reovim_rig::screen(3, &["hi", "", "there"])),
    )
    .unwrap();
    let captured = line(&ctx, "/self/term", "capture /self/dev/display/0/text");
    assert_eq!(captured.tier, 0, "{captured:?}");
    assert_eq!(captured.output, b"hi\n\nthere\ncursor 0 0 block\n");
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let keyboard = ctx.open(keyboard, Rights::READ).unwrap();
    let keys =
        line(&ctx, "/self/term", "keys /self/dev/input/keyboard \"a<Esc>\"");
    assert_eq!(keys.tier, 0, "{keys:?}");
    assert_eq!(keys.output, b"");
    let mut pressed = Vec::new();
    while let Ok(bytes) = ops::read(&ctx, keyboard, 0, 4096) {
        let press: reovim_client_api::keyboard::Press =
            reovim_sdk::decode(&bytes).unwrap();
        pressed.extend(reovim_client_api::Key::of(press.key));
    }
    assert_eq!(
        pressed,
        [reovim_client_api::Key::Char('a'), reovim_client_api::Key::Esc]
    );
    ops::close(&ctx, keyboard).unwrap();

    assert_eq!(line(&ctx, "/self/term", "call /sys/info uptime").tier, 2);
}

#[test]
fn typed_native_load_and_unload_keep_the_client_authority() {
    let rig = Rig::new("fipe-native-load");
    let host = std::rc::Rc::new(reovim_client::Host::over(rig.client(), || 0));
    let reader = reovim_client::Rvm::new(Box::new(|path| {
        assert_eq!(path, "/native.rvm");
        Ok(("extra".into(), reovim_sdk::env::surface()))
    }));
    reovim_client::bin::boot(&host, reader).unwrap();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let ctx = host.own();
    let loaded = line(&ctx, "/self/term", "load -l /native.rvm");
    assert_eq!(loaded.tier, 0, "{loaded:?}");
    assert_eq!(loaded.output, b"");
    assert!(cell::resolve(&ctx, ROOT, "/self/extra/env").is_ok());
    let unloaded = line(&ctx, "/self/term", "unload -l extra");
    assert_eq!(unloaded.tier, 0, "{unloaded:?}");
    assert_eq!(unloaded.output, b"");
    assert!(cell::resolve(&ctx, ROOT, "/self/extra").is_err());
}

#[test]
fn declared_streams_follow_updates_and_cancel_their_resource() {
    let rig = Rig::new("fipe-streams");
    rig.file("tail", b"old");
    let host = with_utilities(&rig);
    reovim_client::dev::boot(
        &host,
        Box::new(|_| None),
        reovim_client::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let ctx = host.own();
    let target = cell::resolve(&ctx, ROOT, "/module/fs/root/tail").unwrap();
    let followed = line(&ctx, "/self/term", "follow /module/fs/root/tail");
    assert_eq!(followed.tier, 0, "{followed:?}");
    assert_ne!(followed.stream, ROOT);
    let mut open =
        reovim_client_sh::Open::stream(&ctx, followed.stream).unwrap();
    assert_eq!(open.more(&ctx).unwrap(), (b"old".to_vec(), false));
    ops::put(&ctx, target, b"oldnew".to_vec()).unwrap();
    assert_eq!(open.more(&ctx).unwrap(), (b"new".to_vec(), false));
    open.close(&ctx).unwrap();
    assert!(ops::info(&ctx, followed.stream).is_err());
    for command in ["watch /module/fs/root/tail", "dmesg_follow -W"] {
        let got = line(&ctx, "/self/term", command);
        assert_eq!(got.tier, 0, "{command}: {got:?}");
        let mut open =
            reovim_client_sh::Open::stream(&ctx, got.stream).unwrap();
        assert_eq!(open.more(&ctx).unwrap(), (Vec::new(), false));
        ops::put(&ctx, target, b"oldnewupdate".to_vec()).unwrap();
        let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
        ops::put(&ctx, log, b"<3>stream oracle".to_vec()).unwrap();
        let update = open.more(&ctx).unwrap();
        let expected = if command.starts_with("watch") {
            "Modify"
        } else {
            "stream oracle"
        };
        assert!(!update.1);
        assert!(decoded(&update.0).contains(expected), "{update:?}");
        open.close(&ctx).unwrap();
        assert!(ops::info(&ctx, got.stream).is_err());
    }
    let screen = cell::resolve(&ctx, ROOT, "/self/dev/display/0/text").unwrap();
    ops::put(
        &ctx,
        screen,
        reovim_sdk::encode(&reovim_rig::screen(2, &["frame", ""])),
    )
    .unwrap();
    let captured =
        line(&ctx, "/self/term", "capture_follow /self/dev/display/0/text");
    assert_eq!(captured.tier, 0, "{captured:?}");
    let mut open =
        reovim_client_sh::Open::stream(&ctx, captured.stream).unwrap();
    assert!(decoded(&open.more(&ctx).unwrap().0).contains("frame"));
    ops::put(
        &ctx,
        screen,
        reovim_sdk::encode(&reovim_rig::screen(2, &["next", ""])),
    )
    .unwrap();
    let updated = open.more(&ctx).unwrap();
    assert!(!updated.1);
    assert!(decoded(&updated.0).contains("next"));
    assert!(!decoded(&updated.0).contains("frame"));
    open.close(&ctx).unwrap();
    assert!(ops::info(&ctx, captured.stream).is_err());
    let abandoned =
        line(&ctx, "/self/term", "unused = follow /module/fs/root/tail");
    assert_eq!(abandoned.tier, 0, "{abandoned:?}");
    let bin = cell::resolve(&ctx, ROOT, "/self/bin/follow").unwrap();
    assert_eq!(ops::children(&ctx, bin).unwrap(), Vec::new());
    assert_eq!(line(&ctx, "/self/term", "unused").tier, 2);
    for source in [
        "follow /module/fs/root/tail\nfollow /module/fs/root/tail",
        "follow /module/fs/root/tail\npanic \"stopped\"",
    ] {
        let failed = line(&ctx, "/self/term", source);
        assert_eq!(failed.tier, 2, "{failed:?}");
        assert_eq!(failed.stream, ROOT);
        assert_eq!(ops::children(&ctx, bin).unwrap(), Vec::new());
    }
}

#[test]
fn a_bounded_follow_finishes_after_its_nonempty_update() {
    let rig = Rig::new("fipe-follow-bound");
    rig.file("tail", b"first");
    let host = with_utilities(&rig);
    let ctx = host.own();
    let got = line(&ctx, "/self/term", "follow /module/fs/root/tail -n 1");
    assert_eq!(got.tier, 0, "{got:?}");
    let mut stream = reovim_client_sh::Open::stream(&ctx, got.stream).unwrap();
    assert_eq!(stream.more(&ctx).unwrap(), (b"first".to_vec(), false));
    let target = cell::resolve(&ctx, ROOT, "/module/fs/root/tail").unwrap();
    ops::put(&ctx, target, b"firstlast".to_vec()).unwrap();
    assert_eq!(stream.more(&ctx).unwrap(), (b"last".to_vec(), true));
    assert!(ops::info(&ctx, got.stream).is_err());
}
