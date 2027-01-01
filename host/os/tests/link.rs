//! A message through a socket pair in one process, and the defaults.

use std::os::unix::fs::FileTypeExt as _;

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
fn a_name_someone_answers_at_stays_theirs() {
    let name = socket("answered");
    let listener = link::listen(&name).unwrap();
    assert_eq!(link::listen(&name).map(|_| ()), Err(Error::Exists));
    // The look left a link behind that ends at once; the next one works.
    let probe = link::accept(&listener).unwrap();
    assert!(link::recv(&probe, FRAME_BYTES).is_err());
    let client = link::open(&name).unwrap();
    link::send(&client, b"first", FRAME_BYTES).unwrap();
    let end = link::accept(&listener).unwrap();
    assert_eq!(link::recv(&end, FRAME_BYTES).unwrap(), b"first");
    std::fs::remove_file(name).unwrap();
}

#[test]
fn a_file_that_is_no_socket_is_not_replaced() {
    let name = socket("file");
    std::fs::write(&name, b"a text").unwrap();
    assert_eq!(link::listen(&name).map(|_| ()), Err(Error::Unsupported));
    assert_eq!(std::fs::read(&name).unwrap(), b"a text");
    std::fs::remove_file(name).unwrap();
}

#[test]
fn a_link_that_leads_nowhere_is_replaced() {
    let name = socket("nowhere");
    std::os::unix::fs::symlink(socket("no-such"), &name).unwrap();
    let listener = link::listen(&name).unwrap();
    assert!(std::fs::symlink_metadata(&name).unwrap().file_type().is_socket());
    drop(listener);
    std::fs::remove_file(name).unwrap();
}

/// One that has no room for another link is there all the same.
#[test]
fn a_listener_with_a_full_queue_keeps_its_name() {
    let name = socket("full");
    let listener = std::os::unix::net::UnixListener::bind(&name).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let _waits = link::open(&name).unwrap();
    assert_eq!(link::listen(&name).map(|_| ()), Err(Error::Exists));
    std::fs::remove_file(name).unwrap();
}

#[test]
fn a_start_does_not_wait_for_ever_for_its_turn() {
    let dir = std::path::PathBuf::from(socket("turn"));
    std::fs::create_dir(&dir).unwrap();
    let name = dir.join("a").to_str().unwrap().to_string();
    let held = std::fs::File::open(&dir).unwrap();
    held.lock_shared().unwrap();
    assert_eq!(link::listen(&name).map(|_| ()), Err(Error::Busy));
    drop(link::listen_own(&name).unwrap());
    held.unlock().unwrap();
    drop(link::listen(&name).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_directory_that_cannot_be_read_takes_a_socket() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::path::PathBuf::from(socket("unread"));
    std::fs::create_dir(&dir).unwrap();
    let mode = std::fs::Permissions::from_mode;
    std::fs::set_permissions(&dir, mode(0o300)).unwrap();
    let listener = link::listen(dir.join("a").to_str().unwrap());
    std::fs::set_permissions(&dir, mode(0o700)).unwrap();
    assert!(listener.is_ok());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn of_those_that_start_at_once_one_takes_a_dead_socket() {
    let name = socket("at-once");
    for _ in 0..50 {
        drop(link::listen(&name).unwrap());
        let gate = std::sync::Barrier::new(8);
        let start = || {
            gate.wait();
            link::listen(&name)
        };
        let all = std::thread::scope(|scope| {
            let started = [(); 8].map(|()| scope.spawn(start));
            started.map(|one| one.join().unwrap())
        });
        assert_eq!(all.iter().filter(|one| one.is_ok()).count(), 1);
    }
    std::fs::remove_file(name).unwrap();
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
