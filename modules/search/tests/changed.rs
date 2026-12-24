//! A `seek` over a source that was edited after its view was opened.

use reovim_client::{Calls, Host, Rd, Rights};
use reovim_module_search::search;
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, progress, walk::ROOT};
use reovim_search_api::entries;

/// What `matches` hands on, in its order, and the length it is of.
fn listed(host: &Host, view: Rd) -> (Vec<(u64, u64)>, u64) {
    let own = host.own();
    let matches = cell::resolve(&own, view, "matches").unwrap();
    let h = own.open(matches, Rights::READ).unwrap();
    let mut found = Vec::new();
    let mut at = 0;
    loop {
        let bytes = ops::read(&own, h, at, 1 << 20).unwrap();
        if bytes.is_empty() {
            break;
        }
        at += bytes.len() as u64;
        found.extend(entries(&bytes).iter().map(|m| (m.at, m.len)));
    }
    ops::close(&own, h).unwrap();
    let rd = cell::resolve(&own, view, "progress").unwrap();
    (found, progress::read(&own, rd).unwrap().total)
}

/// The list begins at the line of `from` in the text as it is now, as
/// that of a view opened now does. A length from before the edit would
/// put a `from` past it on another line, and the matches in an order
/// their reader does not expect.
#[test]
fn a_seek_begins_where_a_view_opened_after_the_edit_does() {
    let rig = Rig::new("search-changed");
    let host = rig.searching(None);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let path = cell::resolve(&own, ROOT, "/self/search/open").unwrap();
    let door = own.open(path, Rights::WRITE).unwrap();
    let four = "b1\nb2\nb3\nb4\n";
    let nine = "b1\nb2\nb3\nb4\nb5\nb6\nb7\nb8\nzz\n";
    let other = "zz\nb2\nzz\nb4\n";
    for (old, new, from) in [
        (four, nine, 25),
        (four, nine, 13),
        (nine, four, 4),
        (nine, four, 12),
        (four, other, 7),
        (four, "", 0),
        ("", four, 7),
    ] {
        rig.file("f", old.as_bytes());
        let source = cell::resolve(&own, ROOT, "/module/fs/root/f").unwrap();
        let open = |ctx: &mut &dyn Calls| {
            let args = search::Open {
                source,
                pattern: "b".into(),
                ignorecase: false,
                smartcase: false,
                from,
            };
            let view = search::Call(ctx, door).open(args).unwrap();
            (view, own.open(view, Rights::READ).unwrap())
        };
        let (view, held) = open(&mut ctx);
        listed(&host, view);
        rig.file("f", new.as_bytes());
        let args = search::Seek {
            view,
            pattern: "b".into(),
            ignorecase: false,
            smartcase: false,
            from,
        };
        search::Call(&mut ctx, door).seek(args).unwrap();
        let (fresh, fresh_held) = open(&mut ctx);
        let want = listed(&host, fresh);
        assert_eq!(want.1, new.len() as u64);
        assert_eq!(listed(&host, view), want, "{old:?} {new:?} {from}");
        ops::close(&own, held).unwrap();
        ops::close(&own, fresh_held).unwrap();
    }
}
