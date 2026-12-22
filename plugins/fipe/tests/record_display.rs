//! A record is shown by the command that declares that exact record.

use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_rig::{Rig, bins};
use reovim_text_api::history;

/// A History that answers `tree` and `current` from fixed values.
struct Fixed;

impl Module for Fixed {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("cell"))?;
        ctx.report(rd, Flags::READ, &[history::decl()])
    }
}

impl Driver for Fixed {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        api: Hash,
        method: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        assert_eq!(api, history::hash());
        Reply::ok(match method {
            0 => reovim_sdk::encode(&history::Tree {
                nodes: vec![
                    history::Node { id: 1, parent: 0, label: "open".into() },
                    history::Node { id: 2, parent: 1, label: "edit".into() },
                ],
                head: 2,
                published: 1,
            }),
            4 => {
                reovim_sdk::encode(&history::Current { head: 2, published: 1 })
            }
            _ => panic!("method {method}"),
        })
    }
}

fn shown(source: &str) -> String {
    let rig = Rig::new("fipe-record-display");
    let host = rig.scripted();
    let fixed = std::rc::Rc::new(Fixed);
    host.load("fixed", fixed.clone(), vec![fixed]).unwrap();
    let coreutils = reovim_module_coreutils::boot("");
    host.load("coreutils", coreutils.module, coreutils.drivers).unwrap();
    let got = bins::line(&host.own(), "/self/term", source).unwrap();
    assert_eq!(got.tier, 0, "{got:?}");
    String::from_utf8(got.output).unwrap()
}

/// `/bin/tree` shows a record it calls `Tree` too.
#[test]
fn a_history_tree_prints_its_nodes_head_and_published() {
    let text = shown(concat!(
        "use text.history\n",
        "history.tree (history.at \"/self/fixed/cell\")"
    ));
    assert_eq!(text, "Tree [Node 1 0 \"open\", Node 2 1 \"edit\"] 2 1\n");
}

#[test]
fn a_vector_of_history_trees_prints_each_one() {
    let text = shown(concat!(
        "use text.history\n",
        "t = history.tree (history.at \"/self/fixed/cell\")\n",
        "filter (tree => tree.head == 2) [t, t]"
    ));
    let tree = "Tree [Node 1 0 \"open\", Node 2 1 \"edit\"] 2 1";
    assert_eq!(text, format!("[{tree}, {tree}]\n"));
}

#[test]
fn a_file_tree_still_prints_through_the_tree_command() {
    let text = shown("tree /self/fixed");
    assert_eq!(text, "/self/fixed\n└── cell\n\n0 containers, 1 cells\n");
}

#[test]
fn a_record_no_command_declares_prints_as_a_record() {
    let text = shown(concat!(
        "use text.history\n",
        "history.current (history.at \"/self/fixed/cell\")"
    ));
    assert_eq!(text, "Current 2 1\n");
}
