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
