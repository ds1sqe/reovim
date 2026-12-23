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
