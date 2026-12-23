//! `load` and `unload` through a real server: hello.rvm built by the
//! system cc, driven by `reovim cli`.

mod common;

use common::Server;
use reovim_host::link;
use reovim_kernel_interface::wire::{Endpoint, MAX_FRAME_BYTES, Message};
use reovim_kernel_interface::{Op, Out, Rd, Reply, Rights};

#[test]
fn hello_loads_and_unloads_through_the_cli() {
    let server = Server::start("hello");
    let hello = server.hello();
    let refused = |args: &[&str], cause: &str| {
        let error = server.ran(args).unwrap_err();
        assert!(error.contains(cause), "{error}");
    };
    refused(&["load", "/nowhere.rvm"], "Invalid");
    assert_eq!(server.ran(&["load", &hello]), Ok(String::new()));
    refused(&["load", &hello], "Invalid");
    assert_eq!(server.ran(&["cat", "/module/hello/count"]), Ok("0".into()));
    // `>` is what puts bytes into an rd: the output of a run, here the
    // one byte a file on the server's own disk holds.
    server.file("seven", b"7");
    let poured =
        ["cat", "/module/fs/root/seven", "|", "put", "/module/hello/count"];
    assert_eq!(server.ran(&poured), Ok(String::new()));
    assert_eq!(server.ran(&["cat", "/module/hello/count"]), Ok("7".into()));
    refused(&["-c", "unload \"fs\""], "Denied");

    // A raw link holds a handle open: unload waits for it.
    let end = link::open(&server.socket).unwrap();
    let mut endpoint = Endpoint::default();
    let mut ask = |message: &Message| {
        let (_, bytes) = endpoint.send(message);
        link::send(&end, &bytes, MAX_FRAME_BYTES).unwrap();
        let (_, reply) = endpoint
            .receive(&link::recv(&end, MAX_FRAME_BYTES).unwrap())
            .unwrap();
        reply
    };
    ask(&Message::Connect { credential: Vec::new(), session: None });
    let count: u64 = server.rd("/module/hello/count").parse().unwrap();
    let open = Op::Open { rd: Rd(count), rights: Rights::READ };
    let Message::Reply(Reply::Ready(Ok(Out::Handle(h)))) =
        ask(&Message::Request(open))
    else {
        panic!("open")
    };
    refused(&["unload", "hello"], "Busy");
    ask(&Message::Request(Op::Close { h }));
    assert_eq!(server.ran(&["unload", "hello"]), Ok(String::new()));
    refused(&["stat", "/module/hello"], "/module/hello is missing");
    let log = server.line(&["log"]);
    assert!(
        log.contains("load module=hello")
            && log.contains("unload module=hello"),
        "{log}"
    );
}
