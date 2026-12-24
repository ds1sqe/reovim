//! A Server of the version before, which has no `seen` api.

use std::rc::Rc;

use super::super::{
    Client, Error, Fault, Op, Out, Reply, Server, clock, history_finished,
    history_started, publish, seen, wire,
};
use super::{Drafts, history, settle};
use reovim_client::{Carrier, Host};
use reovim_kernel_interface::wire::Message;
use reovim_kernel_runtime::{Connection, Kernel, NoLoader};
use reovim_rig::SaveSource;

/// A link that knows nothing of that api, as such a Server.
struct Older {
    kernel: Rc<Kernel>,
    connection: Connection,
    answer: Option<Vec<u8>>,
}

impl Carrier for Older {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).ok_or(Fault::Wire)?;
        if matches!(message, Message::Request(Op::Call { api, .. })
            if api == seen::hash())
        {
            let unknown = Message::Reply(Reply::err(Error::Unsupported));
            return Ok(wire::encode(seq, &unknown));
        }
        let answer = self
            .connection
            .handle(&self.kernel, bytes, &mut NoLoader)
            .ok_or(Fault::Wire)?;
        let Some((seq, Message::Reply(Reply::Ready(Ok(Out::Info(mut info)))))) =
            wire::decode(&answer)
        else {
            return Ok(answer);
        };
        info.apis.retain(|api| *api != seen::hash());
        let info = Reply::ok(Out::Info(info));
        Ok(wire::encode(seq, &Message::Reply(info)))
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        self.answer = Some(self.exchange(&bytes)?);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        Ok(self.answer.take())
    }
}

/// A person edits, undoes and saves there as before the update.
#[test]
fn a_draft_over_an_older_server_edits_and_saves() {
    let server = Server::new();
    let source = SaveSource::new(b"one\n");
    let booted = source.booted();
    server.kernel.load("controlled", booted.module, booted.drivers).unwrap();
    let link = Older {
        kernel: server.kernel.clone(),
        connection: Connection::new(),
        answer: None,
    };
    let client =
        Client::connect(Box::new(link), Vec::new(), None, clock::now).unwrap();
    let it = Drafts::hosted(Rc::new(Host::over(client, clock::now)));
    let mut other = server.client();
    let draft = it.open(other.resolve("/module/controlled/file").unwrap());
    let shared = super::numbers::shared(&it, draft, &mut other);
    for letter in ["A", "B"] {
        it.edit(draft, 0, 0, letter).unwrap();
        it.sync(draft).unwrap();
    }
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"Aone\n");
    it.walk(draft, false).unwrap();
    {
        let _frame = it.host.wire().frame_scope();
        for letter in ["C", "D"] {
            it.edit(draft, 0, 0, letter).unwrap();
            it.sync(draft).unwrap();
        }
        settle(&it, draft);
        let step = history_started(&it, draft, 2);
        let moved = history_finished(&it, step);
        assert!(matches!(moved, Reply::Ready(Ok(_))), "{moved:?}");
    }
    assert_eq!(it.bytes(draft.rd), b"CBAone\n");
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    source.complete(Ok(()));
    it.bytes(job);
    assert_eq!(source.bytes(), b"CBAone\n");
    let now = history::Call(other.tree(), shared).current().unwrap();
    assert_eq!(now.head, now.published);
}
