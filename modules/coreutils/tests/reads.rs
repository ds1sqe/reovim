//! What a person reads of cells that are not files: a value by its
//! declared type, a service, a directory that refuses.
mod common;
use std::cell::OnceCell;
use std::rc::Rc;

use common::{line, text};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Module, Rd, Reply, Rights, part,
};
use reovim_rig::Rig;
use reovim_sdk::encode;

reovim_sdk::declare! {
    api size ver 1 {}
    record Size { rows: u32, name: utf8(16) }
}

mod service {
    reovim_sdk::declare! {
        api ring ver 1 { 0 ring(loud: bool) -> bool: WRITE; }
    }
}

/// `size` and `odd` declare a type, and `odd` holds no value of it.
/// `bell` is a service; `shut` refuses its listing.
#[derive(Default)]
struct Cells {
    size: OnceCell<Rd>,
    odd: OnceCell<Rd>,
    shut: OnceCell<Rd>,
}

impl Module for Cells {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let add = |name, flags, decl| {
            let rd = ctx.register(DriverId(0), home, Some(name))?;
            ctx.report(rd, flags, &[decl])?;
            Ok::<_, Error>(rd)
        };
        self.size.set(add("size", Flags::READ, size::decl())?).unwrap();
        self.odd.set(add("odd", Flags::READ, size::decl())?).unwrap();
        let both = Flags::READ.union(Flags::WRITE);
        add("bell", both, service::ring::decl())?;
        let shut = ctx.register(DriverId(0), home, Some("shut"))?;
        ctx.report(shut, Flags::CONTAINER, &[])?;
        self.shut.set(shut).unwrap();
        Ok(())
    }
}

impl Driver for Cells {
    fn lookup(&self, _: &dyn Calls, rd: Rd, _: &str) -> Reply<Rd> {
        let shut = self.shut.get() == Some(&rd);
        Reply::err(if shut { Error::Denied } else { Error::Unsupported })
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let bytes = if self.size.get() == Some(&Rd(h)) {
            encode(&size::Size { rows: 24, name: "main".into() })
        } else if self.odd.get() == Some(&Rd(h)) {
            b"odd".to_vec()
        } else {
            return Reply::err(Error::Unsupported);
        };
        Reply::ok(part(&bytes, at, len))
    }
}

fn host(rig: &Rig) -> Rc<reovim_client::Host> {
    let host = common::host(rig);
    let cells = Rc::new(Cells::default());
    host.load("cells", cells.clone(), vec![cells]).unwrap();
    host
}

#[test]
fn a_cell_prints_by_the_type_it_declares() {
    let rig = Rig::new("cat-typed");
    let host = host(&rig);
    let ctx = &host.own();
    assert_eq!(text(ctx, "cat /self/cells/size"), "{rows=24 name=main}\n");
    let raw = line(ctx, "cat -raw /self/cells/size").output;
    assert_eq!(raw, encode(&size::Size { rows: 24, name: "main".into() }));
    assert_eq!(text(ctx, "cat /self/cells/odd"), "odd");
}

#[test]
fn a_read_of_a_service_says_what_it_is() {
    let rig = Rig::new("cat-service");
    let host = host(&rig);
    let ctx = &host.own();
    let refused = line(ctx, "cat /self/cells/size /self/cells/bell");
    assert_eq!(refused.tier, 2);
    assert_eq!(
        refused.fault.trim_end(),
        concat!(
            "/self/term: host: coreutils.cat: /self/cells/bell is a service ",
            "(ring), called and not read: stat \"/self/cells/bell\""
        )
    );
}

#[test]
fn a_file_too_large_for_one_read_says_its_size() {
    let rig = Rig::new("cat-large");
    rig.file("fits", &vec![b'x'; 1_048_576]);
    rig.file("large", &vec![b'x'; 1_048_577]);
    rig.file("larger", &vec![b'x'; 5_000_000]);
    let host = common::host(&rig);
    let ctx = &host.own();
    assert_eq!(text(ctx, "cat /module/fs/root/fits").len(), 1_048_576);
    for (name, size) in [("large", 1_048_577), ("larger", 5_000_000)] {
        let refused = line(ctx, &format!("cat /module/fs/root/{name}"));
        assert_eq!(refused.tier, 2);
        assert_eq!(
            refused.fault.trim_end(),
            format!(
                "/self/term: host: coreutils.cat: /module/fs/root/{name} is \
                 {size} bytes, more than 1 MiB (1048576) for one read"
            )
        );
    }
}

#[test]
fn a_walk_names_a_directory_that_refuses_and_goes_on() {
    let rig = Rig::new("tree-refused");
    let host = host(&rig);
    let ctx = &host.own();
    let shown = text(ctx, "tree /self/cells");
    assert!(shown.contains("shut (cannot be read: Denied)\n"), "{shown}");
    assert!(shown.contains(" size\n"), "{shown}");
    let level = text(ctx, "tree /self/cells 1");
    assert!(!level.contains("cannot be read"), "{level}");
    assert_eq!(line(ctx, "tree /self/cells/shut").tier, 2);
}

#[test]
fn a_walk_with_no_depth_stops_and_says_how_to_go_on() {
    let rig = Rig::new("tree-bound");
    for dir in 0..3 {
        std::fs::create_dir(rig.dir().join(format!("d{dir}"))).unwrap();
        for file in 0..900 {
            rig.file(&format!("d{dir}/f{file}"), b"");
        }
    }
    let host = common::host(&rig);
    let ctx = &host.own();
    let shown = text(ctx, "tree /module/fs/root");
    assert_eq!(shown.lines().count(), 1 + 2000 + 1 + 1 + 1);
    assert_eq!(
        shown.lines().last(),
        Some(
            "stopped after 2000 entries; give a depth: \
             tree \"/module/fs/root\" 1"
        )
    );
    assert!(shown.contains("── d2\n"), "every level above is whole");
    let whole = text(ctx, "tree /module/fs/root 2");
    assert!(whole.ends_with("\n3 containers, 2700 cells\n"));
}

#[test]
fn a_written_list_of_trees_is_drawn_as_a_returned_one() {
    let rig = Rig::new("tree-list");
    let host = host(&rig);
    let ctx = &host.own();
    let one = text(ctx, "tree /self/cells 1");
    let two = text(ctx, "tree /self/cells/size");
    assert_eq!(
        text(ctx, "[tree \"/self/cells\" 1, tree \"/self/cells/size\"]"),
        format!("{one}{two}")
    );
}
