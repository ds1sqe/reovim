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
    let filtered =
        line(&ctx, "/self/term", "ls /module/fs/root | where container");
    assert_eq!(filtered.tier, 0, "{filtered:?}");
    assert_eq!(filtered.output, b"dir\n");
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
