use alloc::rc::Rc;
use alloc::vec;
use core::cell::Cell;

use super::{Source, split};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd, Reply,
    Rights,
};

#[test]
fn ranges_and_marker_selection_include_empty_cells_and_eof() {
    for (text, ranges, markers) in [
        ("", vec![(0, 0)], vec![]),
        ("42\n", vec![(0, 3)], vec![]),
        ("# %%", vec![(4, 4)], vec![]),
        ("# %%\n", vec![(5, 5)], vec![]),
        ("# %%\n# %%\n", vec![(5, 5), (10, 10)], vec![5]),
        ("a\n# %% title\nb\n", vec![(0, 2), (13, 15)], vec![2]),
        ("é\n# %%\nx", vec![(0, 3), (8, 9)], vec![3]),
        (" # %%\n42", vec![(0, 8)], vec![]),
    ] {
        let (cells, starts) = split(text);
        assert_eq!(
            cells
                .iter()
                .map(|r| (r.start, r.end))
                .collect::<alloc::vec::Vec<_>>(),
            ranges,
            "{text:?}",
        );
        assert_eq!(starts, markers, "{text:?}");
        let source =
            Source { text: text.into(), generation: 0, cells, markers: starts };
        for byte in 0..=text.len() {
            let expected = markers.iter().filter(|&&at| at <= byte).count();
            assert_eq!(source.at(byte as u64), Ok(expected), "{text:?}");
        }
        assert_eq!(source.at(text.len() as u64 + 1), Err(Error::Invalid));
        assert_eq!(source.at(u64::MAX), Err(Error::Invalid));
    }
}

struct Changing(Cell<bool>);

impl Module for Changing {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("draft"))?;
        ctx.report(rd, Flags::READ, &[reovim_client_api::draft::decl()])
    }
}

impl Driver for Changing {
    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        _: &[u8],
    ) -> Reply<alloc::vec::Vec<u8>> {
        if api == reovim_client_api::draft::hash() && method == 3 {
            return Reply::ok(reovim_sdk::encode(
                &(1 + u64::from(!self.0.get())),
            ));
        }
        Reply::err(Error::Unsupported)
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        _: usize,
    ) -> Reply<alloc::vec::Vec<u8>> {
        if at != 0 {
            return Reply::ok(vec![]);
        }
        if self.0.replace(false) {
            ctx.changed(Rd(h), Kind::Modify).unwrap();
        }
        Reply::ok(b"42".to_vec())
    }
}

#[test]
fn a_change_during_the_public_read_refuses_the_snapshot() {
    let rig = reovim_rig::Rig::new("notebook-stale");
    let host = rig.utilities();
    let changing = Rc::new(Changing(Cell::new(true)));
    host.load("changing", changing.clone(), vec![changing]).unwrap();
    let ctx = host.own();
    let rd = reovim_sdk::cell::resolve(
        &ctx,
        reovim_sdk::walk::ROOT,
        "/self/changing/draft",
    )
    .unwrap();
    assert!(matches!(Source::read(&ctx, rd), Err(Error::Stale)));
    let current = Source::read(&ctx, rd).unwrap();
    assert_eq!(current.text, "42");
    assert_eq!(current.generation, super::generation(&ctx, rd).unwrap());
}
