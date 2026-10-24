use super::*;

struct SourceOnNew(Vec<String>);

impl reovim_kernel_interface::Module for SourceOnNew {
    fn start(
        &self,
        ctx: &dyn Calls,
        home: reovim_kernel_interface::Rd,
    ) -> Result<(), reovim_kernel_interface::Error> {
        use reovim_kernel_interface::{DriverId, Flags};
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(
            rd,
            Flags::READ.union(Flags::WRITE),
            &[reovim_text_api::open::decl()],
        )
    }
}

impl reovim_kernel_interface::Driver for SourceOnNew {
    fn open(
        &self,
        _: &dyn Calls,
        rd: reovim_kernel_interface::Rd,
        _: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        reovim_kernel_interface::Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        handle: u64,
        _: reovim_kernel_interface::Hash,
        number: u16,
        _: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        use reovim_kernel_interface::{Error, Rd, Reply};
        assert_eq!(number, 1);
        let service = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
        let nested = ops::call(
            ctx,
            service,
            exec::hash(),
            &exec::decl().methods[2],
            reovim_sdk::encode(&exec::Line {
                label: String::new(),
                surface: "/self/term".into(),
                text: "42".into(),
            }),
        );
        assert_eq!(nested, Err(Error::Busy));
        let restarted = ops::call(
            ctx,
            service,
            exec::hash(),
            &exec::decl().methods[4],
            reovim_sdk::encode(&String::from("/self/term")),
        );
        assert_eq!(restarted, Err(Error::Busy));
        for path in &self.0 {
            let output = ops::call(
                ctx,
                service,
                exec::hash(),
                &exec::decl().methods[1],
                reovim_sdk::encode(&exec::File {
                    surface: "/self/term".into(),
                    path: path.clone(),
                }),
            )
            .unwrap();
            let result = read_line(ctx, reovim_sdk::decode(&output).unwrap());
            assert_eq!(result.tier, 0, "{result:?}");
        }
        Reply::ok(reovim_sdk::encode(&Rd(handle)))
    }

    fn close(
        &self,
        _: &dyn Calls,
        _: u64,
    ) -> reovim_kernel_interface::Reply<()> {
        reovim_kernel_interface::Reply::ok(())
    }
}

fn source_on_new(host: &std::rc::Rc<reovim_client::Host>, files: &[&str]) {
    let source = std::rc::Rc::new(SourceOnNew(
        files.iter().map(|file| format!("/module/fs/root/{file}")).collect(),
    ));
    host.load("queued", source.clone(), vec![source]).unwrap();
}

#[test]
fn queued_sources_see_the_finished_line_and_keep_order_and_failures() {
    let rig = Rig::new("fipe-queued-source");
    rig.file("first.fipe", b"order = outer + 1");
    rig.file("bad.fipe", b"must_not = 99\nbad: I64 = True");
    rig.file("last.fipe", b"order = order + 1\norder");
    let host = rig.scripted();
    source_on_new(&host, &["first.fipe", "bad.fipe", "last.fipe"]);
    let ctx = host.own();
    let result = line(
        &ctx,
        "/self/term",
        concat!(
            "use text.open\n",
            "_ = text.open.new (text.open.at /self/queued/open)\n",
            "outer = 41",
        ),
    );
    assert_eq!(result.tier, 2, "{result:?}");
    assert_eq!(result.output, b"43\n");
    assert!(result.diagnostics.contains("bad.fipe:2:"), "{result:?}");
    assert_eq!(line(&ctx, "/self/term", "order").output, b"43\n");
    assert_eq!(line(&ctx, "/self/term", "must_not").tier, 2);
}

#[test]
fn recursive_queued_source_is_bounded_and_the_surface_recovers() {
    let rig = Rig::new("fipe-queued-bound");
    rig.file(
        "cycle.fipe",
        b"_ = text.open.new (text.open.at /self/queued/open)",
    );
    let host = rig.scripted();
    source_on_new(&host, &["cycle.fipe"]);
    let ctx = host.own();
    let result = line(
        &ctx,
        "/self/term",
        concat!(
            "use text.open\n",
            "_ = text.open.new (text.open.at /self/queued/open)",
        ),
    );
    assert_eq!(result.tier, 2, "{result:?}");
    assert!(result.fault.contains("execution limit exceeded"), "{result:?}");
    assert_eq!(line(&ctx, "/self/term", "42").output, b"42\n");
}
