use alloc::rc::Rc;

use fipe::embed::Outcome;
use reovim_kernel_interface::{
    Calls, Decl, Driver, DriverId, Field, Flags, Hash, Method, Module, Rd,
    Reply, Rights, Ty,
};
use reovim_rig::Rig;

use super::*;

struct Owner;

fn declaration(text: bool) -> Decl {
    let field = |name: &str, ty| Field { name: name.into(), ty };
    Decl {
        api: if text { "textual" } else { "silent" }.into(),
        ver: 1,
        records: Vec::new(),
        methods: alloc::vec![Method {
            number: 1,
            name: "value".into(),
            input_name: Some("request".into()),
            input: Ty::Record(
                "Request".into(),
                alloc::vec![
                    field("surface", Ty::Utf8(256)),
                    field(
                        "args",
                        Ty::Record(
                            "Input".into(),
                            alloc::vec![field("mode", Ty::U64),]
                        )
                    ),
                ]
            ),
            output: Ty::Choice(
                "Result".into(),
                alloc::vec![
                    field("Ok", if text { Ty::Utf8(256) } else { Ty::Unit }),
                    field("Err", Ty::Utf8(256)),
                ]
            ),
            right: Rights::READ,
        }],
    }
}

impl Module for Owner {
    fn start(&self, ctx: &dyn Calls, _: Rd) -> Result<(), Error> {
        let bin = cell::resolve(ctx, ROOT, "/self/bin")?;
        for text in [true, false] {
            let decl = declaration(text);
            let rd = ctx.register(DriverId(0), bin, Some(&decl.api))?;
            ctx.report(rd, Flags::READ, &[decl])?;
        }
        Ok(())
    }
}

impl Driver for Owner {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        assert_eq!(method, 1);
        let text = api == declaration(true).hash();
        let decl = declaration(text);
        let method = &decl.methods[0];
        let request = dynamic::decode(&method.input, input).unwrap();
        let mode = request
            .field("args")
            .unwrap()
            .field("mode")
            .unwrap()
            .number()
            .unwrap();
        if mode == 2 {
            return Reply::err(Error::Denied);
        }
        let (label, value) = if mode == 1 {
            ("Err", Wire::Utf8("owner's words".into()))
        } else if text {
            ("Ok", Wire::Utf8("hello".into()))
        } else {
            ("Ok", Wire::Unit)
        };
        Reply::ok(
            dynamic::encode(
                &method.output,
                &Wire::Choice(label.into(), alloc::boxed::Box::new(value)),
            )
            .unwrap(),
        )
    }

    fn close(&self, _: &dyn Calls, _: u64) -> Reply<()> {
        Reply::ok(())
    }
}

#[test]
fn owner_results_use_the_prelude_for_both_payload_types() {
    let rig = Rig::new("command-results");
    let host = rig.scripted();
    let owner = Rc::new(Owner);
    host.load("test", owner.clone(), alloc::vec![owner]).unwrap();
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .module(
            "test",
            concat!(
                "pub textual: (mode: U64 = 0) -> Result<String, String>\n",
                "pub silent: (mode: U64 = 0) -> Result<(), String>"
            ),
        )
        .unwrap();
    let mut executor = crate::exec::Executor::new(
        "/self/term",
        alloc::rc::Rc::default(),
        crate::exec::declarations().unwrap(),
    )
    .unwrap();
    executor.session = fipe::session::Session::new(declarations);
    let Outcome::Done(report) =
        executor.session.line("use test.textual\nuse test.silent")
    else {
        panic!("imports requested a file")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let ctx = host.own();
    for (line, tier, expected) in [
        ("textual 0", 0, "hello\n"),
        ("silent 0", 0, ""),
        ("textual 1", 1, "owner's words\n"),
        ("silent 1", 1, "owner's words\n"),
    ] {
        let result = executor.line(&ctx, "/self/term", line, 1000).unwrap();
        assert_eq!(result.tier, tier, "{result:?}");
        assert_eq!(result.output, expected.as_bytes());
    }
    let fault = executor.line(&ctx, "/self/term", "silent 2", 1000).unwrap();
    assert_eq!(fault.tier, 2);
    assert!(fault.fault.contains("test.silent: Denied"), "{fault:?}");
}

#[test]
fn only_the_record_an_owner_gives_a_show_is_shown_by_a_command() {
    let owner = Namespace::parse(
        "owner",
        concat!(
            "pub type Tree: Show { pub head: String }\n",
            "impl Tree: Show { show: Self -> String }\n",
            "pub type Rows: Len { pub count: Natural }\n",
            "impl Rows: Len { len: Self -> Natural }\n",
            "pub type Node { pub id: U64 }",
        ),
    )
    .unwrap();
    assert!(declares_show(&owner, "Tree"));
    assert!(!declares_show(&owner, "Rows"));
    assert!(!declares_show(&owner, "Node"));
}
