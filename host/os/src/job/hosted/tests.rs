use super::*;
use std::time::{Duration, Instant};

fn completed<T>(job: &mut Job<T>) -> Result<T, Error> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = job.poll()? {
            return Ok(value);
        }
        assert!(Instant::now() < end, "host job did not complete");
        std::thread::yield_now();
    }
}

#[test]
fn completion_and_refusal_preserve_the_owned_value() {
    let mut job = start(3, || b"done".to_vec()).unwrap();
    assert_eq!(completed(&mut job), Ok(b"done".to_vec()));
    assert!(matches!(start(usize::MAX, || unreachable!()), Err(Error::Busy)));
    let mut failed = start(0, || panic!("producer failed")).unwrap();
    assert_eq!(completed(&mut failed), Err(Error::Io));
}

#[test]
fn dropping_a_pending_observer_does_not_wait_or_cancel_work() {
    let (release, held) = mpsc::sync_channel(1);
    let (finished, done) = mpsc::sync_channel(1);
    let mut job = start(0, move || {
        held.recv().unwrap();
        finished.send("completed after observer closed").unwrap();
    })
    .unwrap();
    assert_eq!(job.poll(), Ok(None));
    drop(job);
    release.send(()).unwrap();
    assert_eq!(
        done.recv_timeout(Duration::from_secs(5)).unwrap(),
        "completed after observer closed",
    );
}
