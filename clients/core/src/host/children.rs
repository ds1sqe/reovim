//! Merge the two roots and fill a local listing on first use.

use super::{
    Answer, Error, Host, Op, Out, Owner, ROOT, Rd, SELF, local, ready,
};

/// The root's children are the server's with `/self` after them, the
/// one merge; a local Container lists through its Driver once, as the
/// Kernel does.
pub(super) fn children(host: &Host, rd: Rd) -> Answer {
    if rd == ROOT {
        let Out::Rds(mut rds) = host.sent(Op::Children { rd })? else {
            return Err(Error::Invalid);
        };
        rds.push(SELF);
        return Ok(Out::Rds(rds));
    }
    if !local(rd.0) {
        return host.sent(Op::Children { rd });
    }
    enumerate(host, rd)?;
    Ok(Out::Rds(host.state.borrow().node(rd)?.children.clone()))
}

fn enumerate(host: &Host, rd: Rd) -> Result<(), Error> {
    let first = {
        let s = host.state.borrow();
        let node = s.node(rd)?;
        (!node.listed).then_some(node.owner)
    };
    let Some(Owner::Driver { module, driver }) = first else {
        return Ok(());
    };
    let d = host.driver(module, driver)?;
    // Recursive requests see the children registered so far.
    host.state.borrow_mut().node_mut(rd)?.listed = true;
    match ready(d.lookup(&host.calls(module), rd, "")) {
        Ok(_) | Err(Error::Unsupported) => Ok(()),
        Err(error) => {
            if let Ok(node) = host.state.borrow_mut().node_mut(rd) {
                node.listed = false;
            }
            Err(error)
        }
    }
}
