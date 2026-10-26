//! A message through a socket pair in one process, and the defaults.

use reovim_host::{Error, dirs, link};

const FRAME_BYTES: usize = 70_000;

fn socket(test: &str) -> String {
    let name = format!("reovim-host-{}-{test}.sock", std::process::id());
    std::env::temp_dir().join(name).to_str().unwrap().to_string()
}

#[test]
fn a_message_crosses_the_link_whole() {
    let name = socket("whole");
    let listener = link::listen(&name).unwrap();
    let client = std::thread::spawn({
        let name = name.clone();
        move || {
            let end = link::open(&name).unwrap();
            link::send(&end, b"ping", FRAME_BYTES).unwrap();
            link::send(&end, b"", FRAME_BYTES).unwrap();
            let answer = link::recv(&end, FRAME_BYTES).unwrap();
            link::close(end);
            answer
        }
    });
    let end = link::accept(&listener).unwrap();
    assert_eq!(link::recv(&end, FRAME_BYTES).unwrap(), b"ping");
    assert_eq!(link::recv(&end, FRAME_BYTES).unwrap(), b"");
    link::send(&end, &vec![7; FRAME_BYTES], FRAME_BYTES).unwrap();
    assert_eq!(client.join().unwrap(), vec![7; 70_000]);
    // The other end closed: the next receive fails.
    assert_eq!(
        link::recv(&end, FRAME_BYTES),
        Err(link::FrameError::Host(Error::Io))
    );
    // Listening again at the same name replaces the stale socket.
    drop(listener);
    link::listen(&name).unwrap();
    let _ = std::fs::remove_file(&name);
}

#[test]
fn nothing_listening_is_not_found() {
    assert_eq!(link::open(&socket("nobody")).map(|_| ()), Err(Error::NotFound));
}

#[test]
fn an_oversized_header_closes_only_its_link_without_reading_a_body() {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixStream;
    let name = socket("oversized");
    let listener = link::listen(&name).unwrap();
    let mut peer = UnixStream::connect(&name).unwrap();
    let end = link::accept(&listener).unwrap();
    peer.write_all(&u32::MAX.to_le_bytes()).unwrap();
    assert_eq!(link::recv(&end, FRAME_BYTES), Err(link::FrameError::Invalid));
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    let good = link::open(&name).unwrap();
    let accepted = link::accept(&listener).unwrap();
    link::send(&good, b"still here", FRAME_BYTES).unwrap();
    assert_eq!(link::recv(&accepted, FRAME_BYTES).unwrap(), b"still here");
    std::fs::remove_file(name).unwrap();
}

#[test]
fn a_locally_oversized_send_leaves_the_link_usable() {
    let name = socket("refused-send");
    let listener = link::listen(&name).unwrap();
    let peer = link::open(&name).unwrap();
    let end = link::accept(&listener).unwrap();
    assert_eq!(
        link::send(&end, b"too long", 1),
        Err(link::FrameError::Invalid)
    );
    link::send(&end, b"kept", FRAME_BYTES).unwrap();
    assert_eq!(link::recv(&peer, FRAME_BYTES).unwrap(), b"kept");
    std::fs::remove_file(name).unwrap();
}

#[test]
fn the_defaults_exist() {
    let runtime = dirs::runtime().unwrap();
    assert!(std::fs::metadata(&runtime).unwrap().is_dir());
    let work = dirs::work().unwrap();
    assert_eq!(work, std::env::current_dir().unwrap().to_str().unwrap());
}
