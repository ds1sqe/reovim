//! Explicit native workload; output is retained by its caller.

use alloc::string::String;
use std::fs;
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{Reader, received, shutdown, spawn, tty};
use crate::term::{Event, Key};

fn cpu() -> u64 {
    super::super::thread_cpu().unwrap()
}

fn reader_stat() -> String {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(stat) = named_stat() {
            return stat;
        }
        std::thread::yield_now();
    }
    panic!("reader did not appear in procfs");
}

fn named_stat() -> Option<String> {
    fs::read_dir("/proc/self/task").unwrap().filter_map(Result::ok).find_map(
        |entry| {
            let dir = entry.path();
            let name = fs::read_to_string(dir.join("comm")).ok()?;
            let state = fs::read_to_string(dir.join("stat")).ok()?;
            (name.trim() == "reovim-input"
                && state.split_whitespace().nth(2) == Some("S"))
            .then(|| fs::read_to_string(dir.join("schedstat")).unwrap())
        },
    )
}

fn runtime(stat: &str) -> u64 {
    stat.split_whitespace().next().unwrap().parse().unwrap()
}

fn next(reader: &Reader) -> Event {
    loop {
        if let Some(event) = received(&reader.shared).unwrap() {
            return event;
        }
        assert_eq!(
            tty::ready(reader.shared.ready.stream.as_raw_fd(), 2000, None),
            tty::Ready::Input
        );
        reader.shared.ready.received().unwrap();
    }
}

fn pipeline(round: usize) {
    let (file, mut writer) = UnixStream::pair().unwrap();
    let file: OwnedFd = file.into();
    let reader = spawn(file.into(), (80, 24)).unwrap();
    let before = reader_stat();
    let started = cpu();
    for _ in 0..400 {
        writer.write_all(&[b'x'; 256]).unwrap();
        for _ in 0..256 {
            assert_eq!(next(&reader), Event::Key(Key::Char('x')));
        }
    }
    let consumer = cpu() - started;
    let after = reader_stat();
    std::println!(
        "input_cost round={round} keys=102400 consumer_cpu_ns={consumer} \
         reader_cpu_ns={} sched_before={} sched_after={}",
        runtime(&after) - runtime(&before),
        before.trim(),
        after.trim(),
    );
    shutdown(reader).unwrap();
}

fn lock_cost(round: usize) {
    let (_send, receiver) = mpsc::sync_channel::<u64>(1024);
    let (locked, unlocked) = if round.is_multiple_of(2) {
        (locked(&receiver), unlocked(&receiver))
    } else {
        let unlocked = unlocked(&receiver);
        (locked(&receiver), unlocked)
    };
    std::println!(
        "input_lock round={round} attempts=100000 locked_cpu_ns={locked} \
         unlocked_cpu_ns={unlocked}",
    );
}

fn locked(receiver: &mpsc::Receiver<u64>) -> u64 {
    let receiver = Mutex::new(receiver);
    let started = cpu();
    for _ in 0..100_000 {
        let value = receiver.lock().unwrap().try_recv();
        assert_eq!(value, Err(mpsc::TryRecvError::Empty));
    }
    cpu() - started
}

fn unlocked(receiver: &mpsc::Receiver<u64>) -> u64 {
    let started = cpu();
    for _ in 0..100_000 {
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty));
    }
    cpu() - started
}

fn idle() {
    let (file, mut writer) = UnixStream::pair().unwrap();
    let file: OwnedFd = file.into();
    let reader = spawn(file.into(), (80, 24)).unwrap();
    writer.write_all(b"x").unwrap();
    assert_eq!(next(&reader), Event::Key(Key::Char('x')));
    let before = reader_stat();
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(200));
    let after = reader_stat();
    std::println!(
        "input_idle wall_ns={} reader_cpu_ns={} before={} after={}",
        started.elapsed().as_nanos(),
        runtime(&after) - runtime(&before),
        before.trim(),
        after.trim(),
    );
    shutdown(reader).unwrap();
}

#[test]
#[ignore = "native CPU and handoff workload; run explicitly with nocapture"]
fn reader_cpu_and_handoff_cost() {
    idle();
    for round in 0..12 {
        pipeline(round);
        lock_cost(round);
    }
    for _ in 0..100 {
        let before = cpu();
        let after = cpu();
        std::println!("input_clock before={before} after={after}");
    }
}
