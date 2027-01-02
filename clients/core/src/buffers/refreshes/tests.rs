//! A Buffer is opened by two handles, or by none.
use super::*;
use crate::{Carrier, Client, Fault, Host};
use alloc::{boxed::Box, rc::Rc};
use core::cell::RefCell;

use reovim_kernel_interface::{
    Reply,
    wire::{self, Message},
};

/// Refuses the opens with `refused`, and keeps which handles are open.
struct Server {
    refused: Option<Rights>,
    open: Rc<RefCell<Vec<Handle>>>,
}

impl Server {
    fn answer(&self, op: &Op) -> Result<Out, Error> {
        let mut open = self.open.borrow_mut();
        match op {
            Op::Open { rights, .. } if Some(*rights) == self.refused => {
                Err(Error::Denied)
            }
            Op::Open { rights, .. } => {
                open.push(Handle(u64::from(rights.bits())));
                Ok(Out::Handle(Handle(u64::from(rights.bits()))))
            }
            Op::Close { h } => {
                open.retain(|other| other != h);
                Ok(Out::Unit)
            }
            _ => Ok(Out::Rd(Rd(9))),
        }
    }
}

impl Carrier for Server {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        let answer = match message {
            Message::Request(op) => self.answer(&op),
            _ => Ok(Out::Rds(alloc::vec![Rd(7), Rd(8)])),
        };
        Ok(wire::encode(seq, &Message::Reply(Reply::Ready(answer))))
    }
}

#[test]
fn a_buffer_that_is_not_opened_whole_leaves_no_handle() {
    let edits = Rights::READ.union(Rights::WRITE);
    let anchor = Rights::READ.union(Rights::LINK);
    for refused in [None, Some(edits), Some(anchor)] {
        let open = Rc::new(RefCell::new(Vec::new()));
        let server = Server { refused, open: open.clone() };
        let client =
            Client::connect(Box::new(server), b"name".to_vec(), None, || 0);
        let host = Host::over(client.unwrap(), || 0);
        let opened = handles(&host.own(), Rd(5), edits, true);
        let left = open.borrow().len();
        if refused.is_none() {
            assert!(matches!(opened, Ok((_, Some(_)))));
            assert_eq!(left, 2);
        } else {
            assert_eq!((opened, left), (Err(Error::Denied), 0), "{refused:?}");
        }
    }
}
