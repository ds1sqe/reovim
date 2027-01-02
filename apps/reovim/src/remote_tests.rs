//! Real socket gates cover nonwaiting transport and worker teardown.

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::*;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// One reply, after so many ticks without it.
fn answered(silence: &mut Silence, ticks: u32) {
    let mut left = ticks;
    let reply = wait_for_reply(silence, 0, || {
        if left == 0 {
            return Ok(Ok(b"saved".to_vec()));
        }
        left -= 1;
        Err(RecvTimeoutError::Timeout)
    });
    assert_eq!(reply, Ok(b"saved".to_vec()));
}

#[test]
fn a_reply_after_quiet_ticks_still_answers_the_request() {
    let mut silence = Silence::default();
    answered(&mut silence, 2);
    assert_eq!(silence.ticks, 2);
}

#[test]
fn many_short_waits_of_one_command_are_a_long_one() {
    let reply = Duration::from_millis(50);
    turned();
    for _ in 1..100 {
        assert!(!waited(reply));
    }
    assert!(waited(reply));
    turned();
    assert!(!waited(reply), "the keys had their turn");
}

#[test]
fn a_second_without_a_reply_is_a_silent_server() {
    let mut silence = Silence::default();
    for _ in 1..50 {
        assert!(!silence.tick(7));
    }
    assert!(silence.tick(7));
    assert!(silence.tick(7), "still silent");
    assert!(!silence.tick(8), "the owner has read its keys since");
}

/// Each wait of a slow Server is short, and the keys wait for them all.
#[test]
fn a_slow_server_is_silent_and_a_long_command_is_not() {
    let mut slow = Silence::default();
    (0..5).for_each(|_| answered(&mut slow, 10));
    assert_eq!(slow.ticks, 50);
    let mut long = Silence::default();
    for _ in 0..5 {
        answered(&mut long, 10);
        answered(&mut long, 0);
    }
    assert_eq!(long.ticks, 0);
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

/// All are on their way before the first is answered, and a link that ends
/// between two answers keeps the ones that came.
#[test]
fn requests_that_go_together_share_one_wait() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let peer = link::accept(&listener).unwrap();
    let frames = [b"a".to_vec(), b"b".to_vec(), b"c".to_vec()];
    let asked = frames.clone();
    let server = thread::spawn(move || {
        let takes = || link::recv(&peer, MAX_FRAME_BYTES).unwrap();
        assert_eq!([takes(), takes(), takes()], asked);
        for reply in &asked {
            link::send(&peer, reply, MAX_FRAME_BYTES).unwrap();
        }
        assert_eq!([takes(), takes(), takes()], asked);
        link::send(&peer, b"a", MAX_FRAME_BYTES).unwrap();
    });
    assert_eq!(remote.exchange_all(&frames), frames.clone().map(Ok));
    let cut = [Ok(b"a".to_vec()), Err(Fault::Carrier)];
    assert_eq!(remote.exchange_all(&frames), cut);
    server.join().unwrap();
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

/// A person is told of a wrong reply, not of a Server that went away.
#[test]
fn a_send_to_a_closed_socket_is_a_lost_link_and_no_wrong_reply() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    drop(link::accept(&listener).unwrap());
    assert_eq!(remote.exchange(b"request"), Err(Fault::Carrier));
    drop(remote);
    finished(worker);
}

#[test]
fn an_over_long_reply_to_an_owned_frame_is_a_wrong_reply() {
    let socket = Socket::new();
    let listener = UnixListener::bind(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let (mut peer, _) = listener.accept().unwrap();
    remote.send_owned(b"request".to_vec()).unwrap();
    let long = u32::try_from(MAX_FRAME_BYTES + 1).unwrap();
    peer.write_all(&long.to_le_bytes()).unwrap();
    assert_eq!(received(&mut remote), Err(Fault::Wire));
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

/// Another editor may owe many answers, each for a short time.
#[test]
fn each_request_waits_for_another_editor_from_its_own_start() {
    let socket = Socket::new();
    let listener = link::listen(&socket.0).unwrap();
    let (mut remote, worker) =
        Remote::open(&socket.0).unwrap_or_else(|e| panic!("{e}"));
    let peer = link::accept(&listener).unwrap();
    for _ in 0..7 {
        link::send(&peer, b"pending", MAX_FRAME_BYTES).unwrap();
    }
    remote.exchange(b"request").unwrap();
    remote.pause();
    let since = remote.pending;
    assert!(since.is_some());
    remote.exchange(b"ask").unwrap();
    remote.pause();
    assert_eq!(remote.pending, since, "the same request");
    remote.exchange(b"ask").unwrap();
    remote.exchange(b"another request").unwrap();
    assert_eq!(remote.pending, None);
    // The same where the reply is taken in a later turn.
    remote.pause();
    let since = remote.pending;
    remote.send_owned(b"ask".to_vec()).unwrap();
    remote.wait();
    received(&mut remote).unwrap();
    remote.pause();
    assert_eq!(remote.pending, since, "the same request");
    remote.send_owned(b"ask".to_vec()).unwrap();
    received(&mut remote).unwrap();
    remote.send_owned(b"another request".to_vec()).unwrap();
    assert_eq!(remote.pending, None);
    drop(remote);
    finished(worker);
}
