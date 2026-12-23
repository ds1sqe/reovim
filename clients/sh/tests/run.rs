//! The typed surface uses the language's declarations and one Session.
mod common;
use common::{host, result, typed};
use reovim_client_sh::Shell;
use reovim_rig::Rig;

#[test]
fn quoted_strings_operators_and_utf8_have_one_language() {
    let rig = Rig::new("sh-quotes");
    for name in ["my file", "한글", "|", ">", "quote\"file"] {
        rig.file(name, name.as_bytes());
    }
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    typed(ctx, &mut shell, "cd /module/fs/root");
    for name in ["my file", "한글", "|", ">", "quote\"file"] {
        assert_eq!(typed(ctx, &mut shell, &format!("cat {name:?}")), name);
    }
    for source in ["cat \"my file", "cat a\" \"b"] {
        assert_eq!(result(ctx, source).tier, 2, "{source}");
    }
    assert_eq!(typed(ctx, &mut shell, "cat 'my file'"), "my file");
    assert_eq!(typed(ctx, &mut shell, "\"a\\nb\""), "a\nb\n");
}

#[test]
fn pipelines_and_writes_preserve_bytes_and_plain_data() {
    let rig = Rig::new("sh-pipeline");
    rig.file("raw", &[0, 255, 27, b'[', b'7', b'm', b'x']);
    rig.file("words", b"other\ntext\n");
    let host = host(&rig);
    let ctx = &host.own();
    let mut shell = Shell::default();
    typed(ctx, &mut shell, "cd /module/fs/root");
    common::screen(ctx, 80, true).unwrap();
    assert_eq!(typed(ctx, &mut shell, "cat raw | put out"), "");
    assert_eq!(rig.disk("out"), rig.disk("raw"));
    typed(ctx, &mut shell, "\"tail\" | append out");
    assert_eq!(rig.disk("out"), [rig.disk("raw"), b"tail".to_vec()].concat());
    typed(ctx, &mut shell, "ls /module | put names");
    assert_eq!(rig.disk("names"), b"coreutils\nfs\nsysutils\ntext\n");

    assert_eq!(typed(ctx, &mut shell, "ls /module | grep \"text\""), "text\n");
    for source in [
        "| cat words",
        "cat words |",
        "cat words | missing",
        "\"changed\" | put words\nbad: I64 = True",
    ] {
        assert_eq!(result(ctx, source).tier, 2, "{source}");
    }
    assert_eq!(rig.disk("words"), b"other\ntext\n");
}

#[test]
fn following_returns_a_stream_and_cancellation_releases_it() {
    use reovim_sdk::{cell::Open, ops};
    let rig = Rig::new("sh-stream");
    rig.file("tail", b"first");
    let host = host(&rig);
    let ctx = &host.own();
    let result = result(ctx, "follow /module/fs/root/tail");
    assert_eq!(result.tier, 0, "{result:?}");
    let mut stream = Open::stream(ctx, result.stream).unwrap();
    assert_eq!(stream.more(ctx).unwrap(), (b"first".to_vec(), false));
    assert_eq!(stream.more(ctx).unwrap(), (Vec::new(), false));
    stream.close(ctx).unwrap();
    assert!(ops::info(ctx, result.stream).is_err());
}

#[test]
#[ignore = "fipe dev.2 panics on a marked pipe of a Result; \
    reported to the Fipe peer 2026-10-24"]
fn two_grep_stages_keep_the_good_result_payload() {
    let rig = Rig::new("marked-grep-pipe");
    rig.file("one", b"alpha\nbeta\ngamma\n");
    let host = host(&rig);
    let ctx = &host.own();
    let result =
        result(ctx, "cat /module/fs/root/one | grep \"a\" |: grep \"^beta\"");
    assert_eq!(result.tier, 0, "{result:?}");
    assert_eq!(result.output, b"beta\n");
}

/// `lo` leads to `other/deep`, so `lo/..` is `other` as in a shell.
#[test]
fn commands_name_the_file_a_shell_does_above_a_link() {
    let rig = Rig::new("sh-climb");
    for dir in ["here", "other/deep"] {
        std::fs::create_dir_all(rig.dir().join(dir)).unwrap();
    }
    let link = |to, name| {
        std::os::unix::fs::symlink(to, rig.dir().join(name)).unwrap();
    };
    link("../other/deep", "here/lo");
    link("/", "here/out");
    link("nowhere", "here/gone");
    rig.file("here/zz", b"beside");
    rig.file("other/zz", b"above");
    rig.file("here/x.fipe", b"1");
    rig.file("other/x.fipe", b"2");
    let host = host(&rig);
    let ctx = &host.own();
    let run = |text: &str| result(ctx, text);
    let zz = || ["here/zz", "other/zz"].map(|name| rig.disk(name));
    let texts = |above: &[u8]| [b"beside".to_vec(), above.to_vec()];
    assert_eq!(run("cd /module/fs/root/here").tier, 0);
    assert_eq!(run("cat lo/../zz").output, b"above");
    for (command, name) in [("ls", ""), ("stat", "zz")] {
        let said = |above| run(&format!("{command} {above}/{name}")).output;
        let there = said("/module/fs/root/other");
        assert!(!there.is_empty() && said("lo/..") == there, "{command}");
    }
    assert_eq!(run("resource out/../zz").tier, 2);
    assert_eq!(run("source lo/../x.fipe").output, b"2\n");
    for (command, above) in [
        ("\"put\" | put lo/../zz", &b"put"[..]),
        ("\"+\" | append lo/../zz", b"put+"),
        ("cat zz | put lo/../zz", b"beside"),
        ("\"tree\" | put /module/fs/root/here/lo/../zz", b"tree"),
    ] {
        let said = run(command);
        assert_eq!((said.tier, zz()), (0, texts(above)), "{command}");
    }
    assert_eq!(run("\"new\" | put lo/../new").tier, 0);
    assert_eq!(rig.disk("other/new"), b"new");
    for dir in ["out", "gone", "missing", "zz"] {
        let said = run(&format!("\"no\" | put {dir}/../new"));
        assert_eq!(said.tier, 2, "{dir}");
        assert!(!rig.dir().join("here/new").exists(), "{dir}");
    }
    assert_eq!(zz(), texts(b"tree"));
}
