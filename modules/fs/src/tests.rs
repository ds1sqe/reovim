extern crate std;

use super::*;
use core::cell::Cell;
use reovim_kernel_interface::{Handle, Op, Out, Outcome, Token};
use std::path::PathBuf;

#[derive(Default)]
struct CallsForTest(Cell<u64>);

impl Calls for CallsForTest {
    fn register(
        &self,
        _: DriverId,
        _: Rd,
        _: Option<&str>,
    ) -> Result<Rd, Error> {
        self.0.set(self.0.get() + 1);
        Ok(Rd(self.0.get()))
    }
    fn name(&self, _: Rd, _: Option<&str>) -> Result<(), Error> {
        unreachable!()
    }
    fn report(&self, _: Rd, _: Flags, _: &[Decl]) -> Result<(), Error> {
        Ok(())
    }
    fn unregister(&self, _: Rd) -> Result<(), Error> {
        Ok(())
    }
    fn changed(&self, _: Rd, _: Kind) -> Result<(), Error> {
        Ok(())
    }
    fn done(&self, _: Token, _: Outcome) -> Result<(), Error> {
        unreachable!()
    }
    fn open(&self, _: Rd, _: Rights) -> Result<Handle, Error> {
        unreachable!()
    }
    fn submit(&self, _: Op) -> Reply<Out> {
        unreachable!()
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn agrees(fs: &Fs) {
    let expected: BTreeMap<_, _> = fs
        .nodes
        .borrow()
        .iter()
        .map(|(rd, node)| (node.path.clone(), *rd))
        .collect();
    assert_eq!(*fs.by_path.borrow(), expected);
    for (path, rd) in expected {
        assert_eq!(fs.known(&path), Some(rd));
    }
}

#[test]
fn path_index_follows_create_rename_remove_and_subtree_loss() {
    let dir = Directory(
        std::env::temp_dir()
            .join(alloc::format!("reovim-fs-index-{}", std::process::id())),
    );
    std::fs::create_dir_all(&dir.0).unwrap();
    let fs = Fs::new(dir.0.to_str().unwrap().into());
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let file = fs.make(&ctx, root, "one", false).unwrap();
    assert_eq!(fs.child(&ctx, root, "one"), Ok(file));
    agrees(&fs);

    std::fs::rename(dir.0.join("one"), dir.0.join("two")).unwrap();
    assert_eq!(fs.check(&ctx, file), Err(Error::Gone));
    assert_eq!(fs.known(&join(&fs.root, "one")), None);
    let renamed = fs.child(&ctx, root, "two").unwrap();
    assert_ne!(renamed, file);
    agrees(&fs);

    std::fs::remove_file(dir.0.join("two")).unwrap();
    assert_eq!(fs.check(&ctx, renamed), Err(Error::Gone));
    assert_eq!(fs.known(&join(&fs.root, "two")), None);
    agrees(&fs);

    let tree = fs.make(&ctx, root, "tree", true).unwrap();
    let leaf = fs.make(&ctx, tree, "leaf", false).unwrap();
    let neighbour = fs.make(&ctx, root, "tree-neighbour", false).unwrap();
    agrees(&fs);
    std::fs::remove_dir_all(dir.0.join("tree")).unwrap();
    assert_eq!(fs.lost(&ctx, tree, &join(&fs.root, "tree")), Error::Gone);
    assert!(!fs.nodes.borrow().contains_key(&tree));
    assert!(!fs.nodes.borrow().contains_key(&leaf));
    assert_eq!(fs.known(&join(&fs.root, "tree-neighbour")), Some(neighbour));
    agrees(&fs);
}
