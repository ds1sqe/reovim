//! Owned host work, shared by durable saves and Client producers.
//!
//! No Kernel or Client context crosses this boundary. See [`start`].

use crate::Error;

/// One completion observed without waiting. Dropping it never joins.
///
/// See [`start`] for an example. A completed value is taken once.
pub struct Job<T> {
    #[cfg(feature = "std")]
    receiver: std::sync::mpsc::Receiver<T>,
    #[cfg(not(feature = "std"))]
    value: core::marker::PhantomData<T>,
}

impl<T> Job<T> {
    /// Take a completed value, or None while running.
    ///
    /// # Errors
    /// Io when the worker exits without a value, including a panic;
    /// Unsupported without a hosted backend. See [`start`].
    pub fn poll(&mut self) -> Result<Option<T>, Error> {
        #[cfg(feature = "std")]
        return match self.receiver.try_recv() {
            Ok(value) => Ok(Some(value)),
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(Error::Io),
        };
        #[cfg(not(feature = "std"))]
        Err(Error::Unsupported)
    }
}

/// Run owned work on the hosted backend, retaining its admission until done.
///
/// At most 64 jobs and 64 MiB of admitted input may run at once, including
/// jobs whose observer has closed. `bytes` accounts for the owned input.
/// The caller bounds the result separately. Dropping a Job discards its
/// future result but neither waits for nor cancels the work.
///
/// ```no_run
/// let mut job = reovim_host::job::start(3, || b"done".to_vec())?;
/// let _completion = job.poll()?;
/// # Ok::<(), reovim_host::Error>(())
/// ```
///
/// # Errors
/// Busy when admission is full or the system has no thread to spare; Io
/// when the worker cannot start for another reason; Unsupported without
/// a hosted backend. The closure is not run after a refusal.
pub fn start<T: Send + 'static>(
    bytes: usize,
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<Job<T>, Error> {
    #[cfg(feature = "std")]
    return hosted::start(bytes, run);
    #[cfg(not(feature = "std"))]
    {
        let _ = (bytes, run);
        Err(Error::Unsupported)
    }
}

/// Run owned work and wake its owner after publishing the completion.
///
/// The admission and abandonment rules are those of [`start`]. A wake is
/// only a readiness hint; the owner still obtains the result with `poll`.
///
/// ```no_run
/// let (notify, _ready) = reovim_host::wake::pair()?;
/// let mut job = reovim_host::job::start_woken(0, Some(notify), || 42)?;
/// let _completion = job.poll()?;
/// # Ok::<(), reovim_host::Error>(())
/// ```
///
/// # Errors
/// As [`start`]. Notification failure never discards a completed value.
pub fn start_woken<T: Send + 'static>(
    bytes: usize,
    wake: Option<crate::wake::Sender>,
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<Job<T>, Error> {
    #[cfg(feature = "std")]
    return hosted::start_woken(bytes, wake, run);
    #[cfg(not(feature = "std"))]
    {
        let _ = (bytes, wake, run);
        Err(Error::Unsupported)
    }
}

#[cfg(feature = "std")]
mod hosted;

#[cfg(all(test, not(feature = "std")))]
#[test]
fn missing_backend_refuses_without_executing_work() {
    assert!(matches!(
        start_woken(0, None, || panic!("refused work must not run")),
        Err(Error::Unsupported)
    ));
}
