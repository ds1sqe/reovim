//! Real socket gates cover nonwaiting transport and worker teardown.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::*;

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn a_reply_after_quiet_ticks_still_answers_the_request() {
    let mut replies = [
        Err(RecvTimeoutError::Timeout),
        Err(RecvTimeoutError::Timeout),
        Ok(Ok(b"saved".to_vec())),
    ]
    .into_iter();
    let reply = wait_for_reply(|| replies.next().expect("already answered"));
    assert_eq!(reply, Ok(b"saved".to_vec()));
}

struct Socket(String);

impl Socket {
    fn new() -> Self {
        Self(format!(
            "/tmp/reovim-carrier-{}-{}.sock",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ))
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn finished(worker: JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !worker.is_finished() && Instant::now() < deadline {
        thread::park_timeout(Duration::from_millis(1));
    }
    assert!(worker.is_finished(), "socket worker leaked after Drop");
    worker.join().unwrap();
}

fn received(remote: &mut Remote) -> Result<Vec<u8>, Fault> {
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if let Some(bytes) = remote.try_receive()? {
            return Ok(bytes);
        }
        thread::park_timeout(Duration::from_millis(1));
    }
    panic!("socket reply did not arrive")
}

#[test]
fn held_socket_reply_does_not_block_send_or_try_receive() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let peer = link::accept(&listener).unwrap();
    remote.send_owned(b"request".to_vec()).unwrap();
    assert_eq!(link::recv(&peer, MAX_FRAME_BYTES).unwrap(), b"request");
    assert_eq!(remote.try_receive(), Ok(None), "reply gate is still held");
    link::send(&peer, b"released", MAX_FRAME_BYTES).unwrap();
    assert_eq!(received(&mut remote), Ok(b"released".to_vec()));
    drop(remote);
    finished(worker);
}

#[test]
fn repeated_drop_interrupts_a_held_receive_and_the_worker_exits() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    for _ in 0..8 {
        dropped_receive(&socket.0, &listener);
    }
}

fn dropped_receive(socket: &str, listener: &link::Listener) {
    let (mut remote, worker) =
        Remote::open(socket).unwrap_or_else(|e| panic!("{e}"));
    let peer = link::accept(listener).unwrap();
    remote.send_owned(b"held".to_vec()).unwrap();
    assert_eq!(link::recv(&peer, MAX_FRAME_BYTES).unwrap(), b"held");
    assert_eq!(remote.try_receive(), Ok(None));
    let at = Instant::now();
    drop(remote);
    assert!(at.elapsed() < Duration::from_millis(100), "Drop waited for IO");
    finished(worker);
    assert!(link::recv(&peer, MAX_FRAME_BYTES).is_err(), "peer remained open");
}

#[test]
fn reconnect_is_ordered_before_the_next_owned_frame() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let old = link::accept(&listener).unwrap();
    remote.send_owned(b"lost".to_vec()).unwrap();
    assert_eq!(link::recv(&old, MAX_FRAME_BYTES).unwrap(), b"lost");
    link::shutdown(&old).unwrap();
    assert_eq!(received(&mut remote), Err(Fault::Carrier));
    remote.reconnect_owned().unwrap();
    let peer = link::accept(&listener).unwrap();
    remote.send_owned(b"same sequence".to_vec()).unwrap();
    assert_eq!(link::recv(&peer, MAX_FRAME_BYTES).unwrap(), b"same sequence");
    link::send(&peer, b"reply", MAX_FRAME_BYTES).unwrap();
    assert_eq!(received(&mut remote), Ok(b"reply".to_vec()));
    drop(remote);
    finished(worker);
}

#[test]
fn failed_reopen_releases_the_old_connection_before_drop() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let peer = link::accept(&listener).unwrap();
    drop(listener);
    remote.reconnect().unwrap();
    assert_eq!(remote.exchange(b"resume"), Err(Fault::Carrier));
    assert!(link::send(&peer, b"late", MAX_FRAME_BYTES).is_err());
    drop(remote);
    finished(worker);
}
