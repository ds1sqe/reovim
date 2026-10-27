use super::*;
use reovim_client_api::windows::windows::Facts;
use reovim_rig::Rig;

#[test]
fn first_pending_virtual_result_wakes_the_reader_and_refusal_stops_retrying() {
    let rig = Rig::new("indent-pending");
    let host = rig.utilities();
    let loaded = Rc::new(Loaded::default());
    let id = host
        .load("indent", loaded.clone(), alloc::vec![loaded.clone()])
        .unwrap();
    let owner = host.calls(id);
    let home = cell::resolve(&host.own(), ROOT, "/self/indent").unwrap();
    let rd = owner.register(ME, home, Some("pending")).unwrap();
    owner.report(rd, Flags::READ, &[]).unwrap();
    loaded.served.borrow_mut().push(Served { node: rd, looks: rd, draft: rd });
    let h = ops::watch(&host.own(), rd).unwrap();
    let (_, cursor) = ops::since(&host.own(), 0).unwrap();
    let window = rd;
    let range = api::Range { from: 0, to: 0, window };
    let facts = Facts {
        over: rd,
        generation: 1,
        cursor: 0,
        line: 0,
        focused: true,
        indentguides: true,
        tabstop: 8,
        shiftwidth: 2,
        top: 0,
        segments: Vec::new(),
    };
    let pending = guides::Presentation {
        facts,
        items: Vec::new(),
        settled: false,
        fault: None,
    };
    assert!(
        api::Api::runs(&*loaded, &owner, rd, range.clone()).unwrap().settled
    );
    loaded.remember(&owner, rd, window, pending.clone(), &range).unwrap();
    let (events, cursor) = ops::since(&host.own(), cursor).unwrap();
    assert!(events.iter().any(|event| event.kind == Kind::Modify));
    assert!(
        !api::Api::runs(&*loaded, &owner, rd, range.clone()).unwrap().settled
    );
    loaded.remember(&owner, rd, window, pending.clone(), &range).unwrap();
    assert_eq!(ops::since(&host.own(), cursor).unwrap().0, Vec::new());
    let refused = guides::Presentation {
        settled: true,
        fault: Some(Error::NoSpace),
        ..pending
    };
    assert_eq!(
        loaded.remember(&owner, rd, window, refused, &range),
        Err(Error::NoSpace)
    );
    assert!(api::Api::runs(&*loaded, &owner, rd, range).unwrap().settled);
    ops::close(&host.own(), h).unwrap();
}
