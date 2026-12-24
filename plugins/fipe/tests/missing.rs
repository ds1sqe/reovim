//! What a command says of a name that is not there.

use std::rc::Rc;

use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Module, Rd, Reply,
};
use reovim_rig::{Rig, bins};

/// A directory that lists nothing and knows no name.
struct Closed;

impl Module for Closed {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let shut = ctx.register(DriverId(0), home, Some("shut"))?;
        ctx.report(shut, Flags::READ.union(Flags::CONTAINER), &[])
    }
}

impl Driver for Closed {
    fn lookup(&self, _: &dyn Calls, _: Rd, _: &str) -> Reply<Rd> {
        Reply::err(Error::Invalid)
    }
}

fn said(ctx: &dyn Calls, text: &str) -> String {
    let result = bins::line(ctx, "/self/term", text).unwrap();
    assert_eq!(result.tier, 2, "{text}: {result:?}");
    result.fault
}

#[test]
fn a_missing_name_is_called_missing() {
    let rig = Rig::new("fipe-missing");
    let host = rig.utilities();
    let ctx = host.own();
    for (line, path) in [
        ("ls [\"/nosuch\"]", "/nosuch"),
        ("ls [\"/sys\", \"/sys/nosuch\"]", "/sys/nosuch"),
        ("cat [\"nosuch\"]", "nosuch"),
        ("cat [\"/sys/info/time/below\"]", "/sys/info/time/below"),
        ("cat [\"rd:999999\"]", "rd:999999"),
        ("cat [\"/self/fipe/budget/below\"]", "/self/fipe/budget/below"),
        ("stat \"/self/nosuch/deeper\"", "/self/nosuch/deeper"),
        ("tree \"/nosuch\"", "/nosuch"),
        ("cd \"/nosuch\"", "/nosuch"),
        ("put \"/nosuch/file\" \"1\"", "/nosuch/file"),
        ("append \"/nosuch/file\" \"1\"", "/nosuch/file"),
        ("put \"/nosuch\" \"1\"", "/nosuch"),
        ("append \"/self/nosuch\" \"1\"", "/self/nosuch"),
        ("load -l \"/nosuch.fipe\"", "/nosuch.fipe"),
        ("resource \"/nosuch\"", "/nosuch"),
        ("grep_dir \"sys\" \"/nosuch\"", "/nosuch"),
        ("capture \"/nosuch\"", "/nosuch"),
        ("keys \"/nosuch\" \"a\"", "/nosuch"),
    ] {
        let fault = said(&ctx, line);
        assert!(fault.ends_with(&format!(": {path} is missing")), "{fault}");
    }
}

/// The file system answers `Gone`, also for a file it has served.
#[test]
fn a_missing_file_is_called_missing() {
    let rig = Rig::new("fipe-missing-file");
    rig.file("here", b"text\n");
    rig.file("deleted", b"text\n");
    let host = rig.utilities();
    let ctx = host.own();
    let root = "/module/fs/root";
    let read = format!("cat [\"{root}/deleted\"]");
    let there = bins::line(&ctx, "/self/term", &read).unwrap();
    assert_eq!(there.output, b"text\n", "{there:?}");
    std::fs::remove_file(rig.dir().join("deleted")).unwrap();
    let fault = said(&ctx, &read);
    assert!(fault.ends_with(": /module/fs/root/deleted is missing"), "{fault}");
    for name in ["nosuch", "no/such", "日本"] {
        let path = format!("{root}/{name}");
        for line in [
            format!("ls [\"{root}/here\", \"{path}\"]"),
            format!("cat [\"{path}\"]"),
            format!("cat -raw [\"{path}\"]"),
            format!("stat \"{path}\""),
            format!("tree \"{path}\""),
            format!("cd \"{path}\""),
            format!("follow \"{path}\""),
            format!("watch \"{path}\""),
            format!("capture \"{path}\""),
            format!("capture_follow \"{path}\""),
            format!("keys \"{path}\" \"a\""),
            format!("grep_dir \"text\" \"{path}\""),
            format!("resource \"{path}\""),
        ] {
            let fault = said(&ctx, &line);
            assert!(
                fault.ends_with(&format!(": {path} is missing")),
                "{fault}"
            );
        }
    }
    let path = format!("{root}/no/such");
    for line in ["put", "append"] {
        let fault = said(&ctx, &format!("{line} \"{path}\" \"1\""));
        assert!(fault.ends_with(&format!(": {path} is missing")), "{fault}");
    }
}

#[test]
fn what_is_there_or_cannot_be_known_is_not_called_missing() {
    let rig = Rig::new("fipe-not-missing");
    let host = rig.utilities();
    let closed = Rc::new(Closed);
    host.load("closed", closed.clone(), vec![closed]).unwrap();
    let ctx = host.own();
    for line in
        ["put \"/sys/loglevel\" \"loud\"", "cat [\"/self/closed/shut/name\"]"]
    {
        let fault = said(&ctx, line);
        assert!(fault.ends_with(": Invalid"), "{line}: {fault}");
    }
}

#[test]
fn cat_says_that_a_name_is_no_file() {
    use std::os::unix;
    let rig = Rig::new("fipe-special");
    rig.file("file", b"x\n");
    let at = |name: &str| rig.dir().join(name);
    let pipe = std::process::Command::new("mkfifo").arg(at("pipe")).status();
    assert!(pipe.unwrap().success());
    let _socket = unix::net::UnixListener::bind(at("socket")).unwrap();
    unix::fs::symlink("/dev/full", at("device")).unwrap();
    unix::fs::symlink("loop", at("loop")).unwrap();
    let host = rig.utilities();
    let ctx = host.own();
    let root = "/module/fs/root";
    for name in ["pipe", "socket", "device", "loop"] {
        let line = format!("cat [\"{root}/file\", \"{root}/{name}\"]");
        let fault = said(&ctx, &line);
        let words = "a pipe, a socket, a device or a link to itself";
        let ends = format!(": {root}/{name} is not a file, but {words}");
        assert!(fault.ends_with(&ends), "{fault}");
    }
}

/// A name that is a file and a directory by turns, each made by another
/// program: a failed command must not decide what it is from then on.
#[test]
fn a_name_that_changes_its_kind_is_what_stands_there() {
    let rig = Rig::new("fipe-kinds");
    let host = rig.utilities();
    let ctx = host.own();
    let (dir, file) = (rig.dir().join("d"), rig.dir().join("f"));
    let shown = |text: &str| {
        let result = bins::line(&ctx, "/self/term", text).unwrap();
        assert_eq!(result.tier, 0, "{text}: {result:?}");
        String::from_utf8(result.output).unwrap()
    };
    let names = |text: &str| {
        shown(text).split_whitespace().map(String::from).collect::<Vec<_>>()
    };
    std::fs::create_dir(&dir).unwrap();
    rig.file("d/x", b"x\n");
    rig.file("f", b"first\n");
    assert_eq!(names("ls [\"/module/fs/root/d\"]"), ["x"]);
    assert_eq!(names("ls [\"/module/fs/root/f\"]"), ["f"]);
    // The Kernel asks for the names of this file, and only once.
    let below = said(&ctx, "cat [\"/module/fs/root/f/below\"]");
    assert!(below.ends_with("f/below is missing"), "{below}");

    std::fs::remove_dir_all(&dir).unwrap();
    let gone = said(&ctx, "cat [\"/module/fs/root/d\"]");
    assert!(gone.ends_with("root/d is missing"), "{gone}");
    rig.file("d", b"a file\n");
    said(&ctx, "cat [\"/module/fs/root/d\", \"/module/fs/root/no\"]");
    said(&ctx, "stat \"/module/fs/root/d/no\"");
    assert_eq!(shown("cat [\"/module/fs/root/d\"]"), "a file\n");
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir(&dir).unwrap();
    rig.file("d/z", b"zed\n");
    said(&ctx, "cat [\"/module/fs/root/d\"]");
    assert_eq!(shown("cat [\"/module/fs/root/d/z\"]"), "zed\n");
    assert!(!names("ls [\"/module/fs/root/d\"]").contains(&"d".into()));
    shown("put \"/module/fs/root/d/made\" \"1\"");
    assert_eq!(rig.disk("d/made"), b"1");
    shown("cd \"/module/fs/root/d\"");
    shown("cd \"/\"");

    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    rig.file("f/y", b"why\n");
    said(&ctx, "cat [\"/module/fs/root/f\"]");
    assert_eq!(names("ls [\"/module/fs/root/f\"]"), ["y"]);
    assert_eq!(shown("cat [\"/module/fs/root/f/y\"]"), "why\n");
    std::fs::remove_dir_all(&file).unwrap();
    rig.file("f", b"again\n");
    assert_eq!(shown("cat [\"/module/fs/root/f\"]"), "again\n");
    shown("put \"/module/fs/root/f\" \"new\"");
    assert_eq!(rig.disk("f"), b"new");
    assert_eq!(names("ls [\"/module/fs/root/f\"]"), ["f"]);
}
