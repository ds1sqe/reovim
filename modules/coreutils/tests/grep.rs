//! Semantic behavior through the declared line service.
mod common;
use common::{line, text};
use reovim_rig::Rig;

#[test]
fn lines_pipeline_and_vim_dialect() {
    let rig = Rig::new("grep-values");
    rig.file("one", b"alpha\nbeta\ngamma\n");
    rig.file("two", b"delta\nepsilon");
    rig.file("dialect", b"fn main\nfnb\nAlpha\naaa\nax\n");
    let host = common::host(&rig);
    let ctx = &host.own();
    for (pattern, expected) in [
        ("ph", "alpha\n"),
        ("^beta$", "beta\n"),
        ("a", "alpha\nbeta\ngamma\n"),
        ("", "alpha\nbeta\ngamma\n"),
        ("zeta", ""),
    ] {
        assert_eq!(
            text(ctx, &format!("cat /module/fs/root/one | grep {pattern:?}")),
            expected
        );
    }
    assert_eq!(
        text(ctx, "cat /module/fs/root/two | grep \"psi\""),
        "epsilon\n"
    );

    for (pattern, expected) in [
        ("\\<fn\\>", "fn main\n"),
        ("fn\\b", "fnb\n"),
        ("a\\+a", "aaa\n"),
        ("a+a", ""),
        ("\\(a\\|b\\)x", "ax\n"),
        ("(a|b)x", ""),
        ("alpha", ""),
        ("\\calpha", "Alpha\n"),
    ] {
        assert_eq!(
            text(
                ctx,
                &format!("cat /module/fs/root/dialect | grep {pattern:?}")
            ),
            expected
        );
    }
    assert_eq!(text(ctx, "grep \"a\""), "");
}

#[test]
fn invalid_input_and_pattern_are_typed_errors() {
    let rig = Rig::new("grep-refusals");
    rig.file("raw", &[255]);
    let host = common::host(&rig);
    let ctx = &host.own();
    for (source, expected) in [
        (r#"grep "a\\{2}""#, "grep: invalid pattern\n"),
        (
            r#"cat /module/fs/root/raw | grep "a""#,
            "grep: invalid UTF-8 input\n",
        ),
    ] {
        let result = line(ctx, source);
        assert_eq!(result.tier, 1, "{result:?}");
        assert_eq!(result.output, expected.as_bytes());
    }
    assert_eq!(line(ctx, "cat /missing | grep \"a\"").tier, 2);
}

#[test]
#[ignore = "fipe dev.2 panics on a marked pipe of a Result; \
    reported to the Fipe peer 2026-10-24"]
fn two_grep_stages_keep_the_good_result_payload() {
    let rig = Rig::new("marked-grep-pipe");
    rig.file("one", b"alpha\nbeta\ngamma\n");
    let host = common::host(&rig);
    let ctx = &host.own();
    let result =
        line(ctx, "cat /module/fs/root/one | grep \"a\" |: grep \"^beta\"");
    assert_eq!(result.tier, 0, "{result:?}");
    assert_eq!(result.output, b"beta\n");
}
