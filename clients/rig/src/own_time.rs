//! Time on a machine that other programs keep busy.

/// The clock of this thread alone, in nanoseconds.
///
/// It stands still while the thread is ready to run and every processor is
/// taken. Work goes on it, and so does a sleep or a wait for another thread.
/// Two readings give the time between them.
///
/// # Panics
/// Where the system does not count how long a thread stood ready.
///
/// ```
/// let before = reovim_rig::own_time();
/// std::thread::sleep(std::time::Duration::from_millis(2));
/// assert!(reovim_rig::own_time() - before >= 1_000_000);
/// ```
#[must_use]
pub fn own_time() -> u64 {
    let mut ready = stood_ready();
    loop {
        let now = reovim_host::clock::monotonic_absolute().unwrap();
        // Standing ready between the two would make the pair a false one.
        let again = stood_ready();
        if again == ready {
            return now - ready;
        }
        ready = again;
    }
}

fn stood_ready() -> u64 {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    let mut fields = stat.split_whitespace().map(|n| n.parse::<u64>().unwrap());
    let (ready, turns) = (fields.nth(1).unwrap(), fields.next().unwrap());
    // A kernel that does not count tells three zeros.
    assert!(turns > 0, "no scheduler counts: {stat}");
    ready
}
