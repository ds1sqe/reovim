//! `reovim server`: the Kernel and every linked module on this thread,
//! one io thread per link that moves bytes and nothing else.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::task::{Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use reovim_host::{clock, fs, link, mem, provider, wake};
use reovim_kernel_interface::wire::MAX_FRAME_BYTES;
use reovim_kernel_interface::{Booted, Error, ModuleId, Op, Rd, Rights};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, Loader};
use reovim_module_text::Text;
#[cfg(test)]
use {
    reovim_kernel_interface::{Out, Reply},
    reovim_kernel_runtime::ROOT,
};

use crate::Fail;
use crate::link::MODULES;
use crate::log::Sink;
use crate::own::Own;

/// Maximum messages before the terminal loop can handle input again.
pub const REMOTE_BATCH: usize = 16;
/// Two milliseconds reserves headroom inside the 16 ms frame bound.
/// This bounds batches between calls; a provider call must itself yield.
pub const REMOTE_BUDGET: Duration = Duration::from_millis(2);
const MAX_LINKS: usize = 64;

/// One retained request or a link's reliable final teardown.
enum Inbound {
    WorkerReady,
    Request { link: u64, bytes: Vec<u8>, answer: SyncSender<Answer> },
    Closed { link: u64, _lease: Lease },
}

enum Answer {
    Send(Option<Vec<u8>>),
    Close,
}

struct WorkerWake {
    inbound: SyncSender<Inbound>,
    pending: Arc<AtomicBool>,
    terminal: Option<wake::Sender>,
}

impl Wake for WorkerWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if !self.pending.swap(true, Ordering::AcqRel)
            && self.inbound.try_send(Inbound::WorkerReady).is_err()
        {
            self.pending.store(false, Ordering::Release);
        }
        if let Some(terminal) = &self.terminal {
            let _ = terminal.notify();
        }
    }
}

fn worker_waker(
    inbound: &SyncSender<Inbound>,
    terminal: Option<wake::Sender>,
) -> (Waker, Arc<AtomicBool>) {
    let pending = Arc::new(AtomicBool::new(false));
    let notify = WorkerWake {
        inbound: inbound.clone(),
        pending: pending.clone(),
        terminal,
    };
    (Waker::from(Arc::new(notify)), pending)
}

struct Lease(Arc<AtomicUsize>);

impl Lease {
    fn take(active: &Arc<AtomicUsize>) -> Option<Self> {
        let previous = active.fetch_add(1, Ordering::AcqRel);
        if previous >= MAX_LINKS {
            active.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self(active.clone()))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The process heap as the host counts it, in the Kernel's own shape.
/// The Kernel owns no allocator, so it takes this reading as it takes
/// the clock.
fn heap() -> Heap {
    let counted = mem::heap();
    Heap { live: counted.live, peak: counted.peak, allocs: counted.allocs }
}

/// The linked Text driver paired with the identity that owns its handles.
type Saves = (Rc<Text>, ModuleId);

/// Give each paged write one turn between batches of Client requests.
pub fn pump_saves(kernel: &Kernel, saves: Option<&Saves>) -> Result<(), Error> {
    // A lost Client cannot report its worker's final cleanup.
    for name in fs::take_dropped_partials() {
        set(
            kernel,
            "log",
            &format!("<4>cleanup limit reached, left partial copy {name}"),
        )?;
    }
    if let Some((text, module)) = saves {
        text.pump_saves(&kernel.calls(*module))?;
    }
    Ok(())
}

/// The Kernel with every linked module loaded over `root`. The modules
/// live as long as the Kernel does.
///
/// `sys` are the `--sys NAME=VALUE` of the command line, each written
/// to `/sys/NAME` before the first Module is there to see it, as the
/// kernel command line's `loglevel=7` is set before init runs. A write
/// the Kernel refuses refuses the boot.
pub fn boot(
    root: &str,
    sys: &[(String, String)],
    wake: Option<&wake::Sender>,
) -> Result<(Rc<Kernel>, Option<Saves>), Fail> {
    let native =
        std::path::absolute(root).map_err(|_| reovim_host::Error::Io)?;
    let root = native.to_str().ok_or(Error::Unsupported)?;
    let kernel = crate::startup::during("kernel.new", || {
        Kernel::new(clock::now, heap, Limits::default())
    });
    for (name, value) in sys {
        set(&kernel, name, value)
            .map_err(|error| Fail::Sys(name.clone(), value.clone(), error))?;
    }
    let mut saves = None;
    let mut directory = None;
    for (name, boot) in MODULES {
        if *name == "spell" {
            start_spell(&kernel, root, name, *boot)?;
            continue;
        }
        if *name == "text" {
            saves = Some(start_text(&kernel, name)?);
            continue;
        }
        let module = crate::startup::named("kernel.construct/", name, || {
            construct(root, name, *boot, &mut directory, wake)
        })?;
        crate::startup::named("kernel.start/", name, || {
            kernel.load(name, module.module, module.drivers)
        })?;
    }
    let kernel = Rc::new(kernel);
    crate::startup::during("syntax.load", || {
        crate::syntax::load(&kernel, wake.cloned());
    });
    Ok((kernel, saves))
}

fn start_text(kernel: &Kernel, name: &str) -> Result<Saves, Error> {
    let text = crate::startup::named("kernel.construct/", name, || {
        Rc::new(Text::new())
    });
    let module = crate::startup::named("kernel.start/", name, || {
        kernel.load(name, text.clone(), vec![text.clone()])
    })?;
    Ok((text, module))
}

fn start_spell(
    kernel: &Kernel,
    root: &str,
    name: &str,
    make: fn(&str) -> Booted,
) -> Result<(), Error> {
    let root = root.to_string();
    let endpoint = crate::startup::named("provider.owner/", name, || {
        provider::owner(move || make(&root))
    })?;
    crate::startup::named("kernel.start/", name, || {
        let id = kernel.load_provider(name, 1, endpoint)?;
        provider_started(kernel, id)
    })
}

fn provider_started(kernel: &Kernel, module: ModuleId) -> Result<(), Error> {
    loop {
        kernel.poll_workers(REMOTE_BATCH);
        if kernel.provider_ready(module)? {
            return Ok(());
        }
        thread::yield_now();
    }
}

fn construct(
    root: &str,
    name: &str,
    boot: fn(&str) -> Booted,
    directory: &mut Option<reovim_fs_api::Directory>,
    wake: Option<&wake::Sender>,
) -> Result<Booted, Error> {
    match name {
        "fs" => {
            let (module, resolver) =
                reovim_module_fs::bound_woken(root, wake.cloned());
            *directory = Some(resolver);
            Ok(module)
        }
        "git" => Ok(crate::git::boot(
            root,
            directory.clone().ok_or(Error::Unsupported)?,
            wake.cloned(),
        )),
        _ => Ok(boot(root)),
    }
}

/// `/sys/<name>` written `value`, on a caller of the app's own that
/// ends with the write.
pub fn set(kernel: &Kernel, name: &str, value: &str) -> Result<(), Error> {
    let mut own = Own::new(kernel);
    let h = own.open(name, Rights::WRITE)?;
    let bytes = value.as_bytes().to_vec();
    own.step(Op::Write { h, at: 0, bytes })?;
    own.step(Op::Close { h })?;
    Ok(())
}

/// `load` and `unload`: `.rvm` files through kernel/abi; the Modules of
/// the `modules` table are the binary's and stay. The socket server
/// serves it, and so does the Client inside the bare editor, so a load
/// reaches the same ABI either way.
#[derive(Clone, Default)]
pub struct Files {
    pub wake: Option<wake::Sender>,
}

impl Loader for Files {
    fn load(&mut self, kernel: &Kernel, path: &str) -> Result<(), Error> {
        let (name, booted) =
            reovim_kernel_abi::load_with_jobs(path, self.wake.clone())?;
        kernel.load(&name, booted.module, booted.drivers).map(|_| ())
    }

    fn unload(&mut self, kernel: &Kernel, name: &str) -> Result<(), Error> {
        if MODULES.iter().any(|(linked, _)| *linked == name) {
            return Err(Error::Denied);
        }
        kernel.unload(name)
    }
}

/// The start of an attached editor’s reconnect credential.
pub const EDITOR_PREFIX: &str = "tui:";

fn editor_connection(bytes: &[u8]) -> bool {
    use reovim_kernel_interface::wire::{self, Message};
    matches!(
        wire::decode(bytes),
        Some((_, Message::Connect { credential, .. }))
            if credential.starts_with(EDITOR_PREFIX.as_bytes())
    )
}

// Only save admission invalidates an idle answer. Even an idle editor
// makes other calls every frame, including while serving our lookup.
fn starts_save(bytes: &[u8]) -> bool {
    use reovim_kernel_interface::wire::{self, Message};
    use reovim_sdk::store;
    use reovim_text_api::{publish, write_guard};
    let Some((_, Message::Request(Op::Call { api, .. }))) = wire::decode(bytes)
    else {
        return false;
    };
    api == publish::hash()
        || api == write_guard::hash()
        || api == store::hash()
        || api == store::staging::hash()
        || api == store::guarded::hash()
        || api == reovim_fs_api::creation::hash()
        || api == reovim_fs_api::copy::hash()
}

#[derive(PartialEq, Eq)]
enum ExitCheck {
    Inactive,
    Checking,
    Retry,
}

/// The links: an acceptor thread, an io thread per link, and on this
/// thread one `Connection` per link.
pub struct Links {
    inbound: Receiver<Inbound>,
    queued: Option<Inbound>,
    connections: BTreeMap<u64, Connection>,
    editors: BTreeMap<u64, Rd>,
    exit_check: ExitCheck,
    files: Files,
    socket: String,
    worker_pending: Arc<AtomicBool>,
}

/// The socket file is this process's while the links live, so it goes
/// with them and the name is free again. A killed process leaves one
/// behind; the next [`Links::listen`] takes it over.
impl Drop for Links {
    fn drop(&mut self) {
        let _ = fs::remove(&self.socket);
    }
}

fn refused(socket: &str, error: reovim_host::Error) -> Fail {
    let why = match error {
        reovim_host::Error::Exists => return Fail::Taken(socket.to_string()),
        reovim_host::Error::Unsupported => "not a socket",
        reovim_host::Error::Busy => {
            "another program keeps the directory locked, waited 2 seconds"
        }
        error => return error.into(),
    };
    Fail::Cli(format!("{socket}: {why}"))
}

impl Links {
    /// Listen at `socket`. If that cannot be had, whatever the reason, the
    /// name stays as it is and the links come in by `own`, if given.
    pub fn listen_free(
        (socket, own): (&str, Option<&str>),
        wake: &wake::Sender,
        kernel: &Kernel,
    ) -> Result<Self, Fail> {
        let wake = || Some(wake.clone());
        let links = Self::listen(socket, wake(), kernel);
        let (Err(_), Some(own)) = (&links, own) else { return links };
        Self::over(link::listen_own(own), own, wake(), kernel)
    }

    /// The name these links came in by.
    pub fn socket(&self) -> &str {
        &self.socket
    }

    /// Listen at `socket`, replacing a socket file left by an earlier
    /// run. One that a server answers at stays that server's.
    pub fn listen(
        socket: &str,
        wake: Option<wake::Sender>,
        kernel: &Kernel,
    ) -> Result<Self, Fail> {
        Self::over(link::listen(socket), socket, wake, kernel)
    }

    fn over(
        listener: Result<link::Listener, reovim_host::Error>,
        socket: &str,
        wake: Option<wake::Sender>,
        kernel: &Kernel,
    ) -> Result<Self, Fail> {
        let listener = listener.map_err(|error| refused(socket, error))?;
        let (sender, inbound) = sync_channel(MAX_LINKS);
        let files = Files { wake: wake.clone() };
        let (notifier, worker_pending) = worker_waker(&sender, wake.clone());
        kernel.set_worker_waker(&notifier)?;
        thread::spawn(move || accept_loop(&listener, &sender, wake.as_ref()));
        let socket = socket.to_string();
        Ok(Self {
            inbound,
            queued: None,
            connections: BTreeMap::new(),
            editors: BTreeMap::new(),
            exit_check: ExitCheck::Inactive,
            files,
            socket,
            worker_pending,
        })
    }

    // One wake can cover more messages than one batch can serve, and the
    // last turn can leave work for a provider that no wake tells of.
    fn wait_for_work(
        &mut self,
        kernel: &Kernel,
        waiting: &mut wake::Receiver,
    ) -> Result<(), reovim_host::Error> {
        if !self.has_message() && kernel.poll_workers(REMOTE_BATCH) == 0 {
            waiting.wait(u64::MAX)?;
        }
        Ok(())
    }

    /// End every link and take no new one, as dropping the links does,
    /// for an editor that stays only to see its save to the end.
    pub(crate) fn close(&mut self, kernel: &Kernel) {
        self.inbound = sync_channel(0).1;
        self.queued = None;
        while let Some(&link) = self.connections.keys().next() {
            self.ended(kernel, link);
        }
        // Another editor may take the name while this one waits.
        let _ = fs::remove(&std::mem::take(&mut self.socket));
    }

    /// Observe readiness without consuming the next message.
    pub fn has_message(&mut self) -> bool {
        if self.queued.is_none() {
            self.queued = self.inbound.try_recv().ok();
        }
        self.queued.is_some()
    }

    pub fn files(&self) -> Files {
        self.files.clone()
    }

    /// Snapshot before asking any Client to serve. Its reply needs
    /// another borrow of the links.
    pub(crate) fn closing_editors(&mut self) -> Vec<Rd> {
        self.exit_check = ExitCheck::Checking;
        self.editors.values().copied().collect()
    }

    /// A new editor or save arrived while we served the lookups.
    pub(crate) fn recheck_editors(&self) -> bool {
        self.exit_check == ExitCheck::Retry
    }

    /// Serve one message if one arrives within `wait`, forever with
    /// `None`. True when something was served.
    pub fn step(&mut self, kernel: &Kernel, wait: Option<Duration>) -> bool {
        kernel.poll_workers(REMOTE_BATCH);
        let item = self.queued.take().or_else(|| match wait {
            None => self.inbound.recv().ok(),
            Some(wait) => self.inbound.recv_timeout(wait).ok(),
        });
        let Some(item) = item else { return false };
        self.received(kernel, item);
        true
    }

    /// Serve one bounded batch. Once input has ended we can block
    /// for the next message instead of spinning on a peer's reply.
    pub fn drain(&mut self, kernel: &Kernel) {
        if self.exit_check != ExitCheck::Inactive {
            self.step(kernel, Some(REMOTE_BUDGET));
            return;
        }
        self.drain_to(kernel, Instant::now() + REMOTE_BUDGET);
    }

    fn drain_to(&mut self, kernel: &Kernel, deadline: Instant) {
        let mut served = 0;
        while served < REMOTE_BATCH
            && Instant::now() < deadline
            && self.step(kernel, Some(Duration::ZERO))
        {
            served += 1;
        }
    }
}

impl Links {
    fn received(&mut self, kernel: &Kernel, item: Inbound) {
        match item {
            Inbound::WorkerReady => {
                // As for `reovim_host::wake`: clear first, then look.
                self.worker_pending.swap(false, Ordering::AcqRel);
                kernel.poll_workers(REMOTE_BATCH);
            }
            Inbound::Closed { link, .. } => self.ended(kernel, link),
            Inbound::Request { link, bytes, answer } => {
                self.request(kernel, link, &bytes, &answer);
            }
        }
    }

    fn request(
        &mut self,
        kernel: &Kernel,
        link: u64,
        bytes: &[u8],
        sender: &SyncSender<Answer>,
    ) {
        let end = self.connections.entry(link).or_default();
        let connecting = end.client().is_none();
        let reply = end.handle(kernel, bytes, &mut self.files);
        let editor = connecting && editor_connection(bytes);
        let role = if editor { "tui" } else { "cli" };
        if connecting && let Some(client) = end.client() {
            kernel.role(client, role);
        }
        // Only editors serve save state. A piped CLI can be blocked on
        // stdin indefinitely, unable to answer even a lookup.
        if editor && let Some(client) = end.client() {
            self.editors.insert(link, client);
        }
        if self.exit_check == ExitCheck::Checking
            && self.editors.contains_key(&link)
            && (connecting || starts_save(bytes))
        {
            self.exit_check = ExitCheck::Retry;
        }
        let oversized =
            reply.as_ref().is_some_and(|r| r.len() > MAX_FRAME_BYTES);
        let lost = end.service_fault().is_some();
        let answer =
            if oversized || lost { Answer::Close } else { Answer::Send(reply) };
        if sender.try_send(answer).is_err() || oversized || lost {
            self.ended(kernel, link);
        }
    }

    /// The link is gone: its connection ends.
    fn ended(&mut self, kernel: &Kernel, link: u64) {
        self.editors.remove(&link);
        if let Some(mut end) = self.connections.remove(&link) {
            end.end(kernel);
        }
    }
}

/// Serve `socket` from the directory `root` until killed; with `log`,
/// every log entry goes to that file too.
pub fn run(
    socket: &str,
    root: &str,
    log: Option<&str>,
    sys: &[(String, String)],
) -> Result<(), Fail> {
    let (sender, mut waiting) = wake::pair()?;
    let (kernel, saves) = boot(root, sys, Some(&sender))?;
    crate::dump::watch(&kernel);
    let mut links = Links::listen(socket, Some(sender), &kernel)?;
    let mut sink = log.map(|path| Sink::open(&kernel, path)).transpose()?;
    let said = format!("reovim server: {socket} root {root}");
    eprintln!("{}", crate::plain::lines(&said));
    loop {
        links.wait_for_work(&kernel, &mut waiting)?;
        links.drain(&kernel);
        pump_saves(&kernel, saves.as_ref())?;
        if let Some(sink) = &mut sink {
            sink.step()?;
        }
    }
}

fn accept_loop(
    listener: &link::Listener,
    inbound: &SyncSender<Inbound>,
    wake: Option<&wake::Sender>,
) {
    let mut next = 1;
    let active = Arc::new(AtomicUsize::new(0));
    while let Ok(end) = link::accept(listener) {
        let Some(lease) = Lease::take(&active) else {
            link::close(end);
            continue;
        };
        let id = next;
        next += 1;
        let inbound = inbound.clone();
        let wake = wake.cloned();
        thread::spawn(move || io_loop(id, end, &inbound, wake.as_ref(), lease));
    }
}

/// One outstanding request and one reply; socket waits stay on this thread.
fn io_loop(
    id: u64,
    end: link::Link,
    inbound: &SyncSender<Inbound>,
    wake: Option<&wake::Sender>,
    lease: Lease,
) {
    while let Ok(bytes) = link::recv(&end, MAX_FRAME_BYTES) {
        let (answer, answers) = sync_channel(1);
        let item = Inbound::Request { link: id, bytes, answer };
        if inbound.try_send(item).is_err() {
            break;
        }
        if wake.is_some_and(|wake| wake.notify().is_err()) {
            break;
        }
        if !answered(&end, answers.recv()) {
            break;
        }
    }
    link::close(end);
    // Only I/O may wait for teardown admission; dispatch never waits.
    let _ = inbound.send(Inbound::Closed { link: id, _lease: lease });
    if let Some(wake) = wake {
        let _ = wake.notify();
    }
}

fn answered(
    end: &link::Link,
    answer: Result<Answer, std::sync::mpsc::RecvError>,
) -> bool {
    match answer {
        Ok(Answer::Send(Some(reply))) => {
            link::send(end, &reply, MAX_FRAME_BYTES).is_ok()
        }
        Ok(Answer::Send(None)) => true,
        Ok(Answer::Close) | Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reovim_kernel_interface::wire::{self, Message};

    pub(super) fn mailbox(
        capacity: usize,
        kernel: &Kernel,
    ) -> (SyncSender<Inbound>, Links) {
        let (inbound, receiver) = sync_channel(capacity);
        let (notifier, worker_pending) = worker_waker(&inbound, None);
        kernel.set_worker_waker(&notifier).unwrap();
        let links = Links {
            inbound: receiver,
            queued: None,
            connections: BTreeMap::new(),
            editors: BTreeMap::new(),
            exit_check: ExitCheck::Inactive,
            files: Files::default(),
            socket: String::new(),
            worker_pending,
        };
        (inbound, links)
    }

    fn request(
        inbound: &SyncSender<Inbound>,
        link: u64,
        seq: u64,
        message: &Message,
    ) -> Receiver<Answer> {
        let (answer, replies) = sync_channel(1);
        assert!(
            inbound
                .try_send(Inbound::Request {
                    link,
                    bytes: wire::encode(seq, message),
                    answer,
                })
                .is_ok()
        );
        replies
    }

    fn reply(answer: Answer) -> (u64, Message) {
        let Answer::Send(Some(bytes)) = answer else { panic!("no reply") };
        wire::decode(&bytes).unwrap()
    }

    fn connect() -> Message {
        Message::Connect { credential: Vec::new(), session: None }
    }

    #[test]
    fn ordinary_exit_only_queries_connected_editors() {
        let kernel = Kernel::new(clock::now, heap, Limits::default());
        let (inbound, mut links) = mailbox(2, &kernel);
        let tui =
            Message::Connect { credential: b"tui:42".to_vec(), session: None };
        let _pipe = request(&inbound, 1, 1, &connect());
        let _editor = request(&inbound, 2, 1, &tui);
        assert_eq!(links.closing_editors(), Vec::<Rd>::new());
        assert!(links.step(&kernel, Some(Duration::ZERO)));
        assert!(!links.recheck_editors());
        assert!(links.step(&kernel, Some(Duration::ZERO)));
        assert!(links.recheck_editors());
        let editor = links.connections[&2].client().unwrap();
        assert_eq!(links.closing_editors(), [editor]);
        assert!(!links.recheck_editors());
        links.ended(&kernel, 2);
        assert_eq!(links.closing_editors(), Vec::<Rd>::new());
    }

    #[test]
    fn observing_readiness_preserves_message_order_until_service() {
        let kernel = Kernel::new(clock::now, heap, Limits::default());
        let (inbound, mut links) = mailbox(2, &kernel);
        assert!(!links.has_message());
        let first = request(&inbound, 1, 1, &connect());
        let lookup =
            Message::Request(Op::Lookup { rd: ROOT, name: "sys".into() });
        let second = request(&inbound, 1, 2, &lookup);
        assert!(links.has_message());
        assert!(links.has_message());
        assert!(links.step(&kernel, Some(Duration::ZERO)));
        assert!(matches!(
            reply(first.recv().unwrap()),
            (1, Message::Reply(Reply::Ready(Ok(Out::Rds(_)))))
        ));
        assert!(links.step(&kernel, Some(Duration::ZERO)));
        assert!(matches!(
            reply(second.recv().unwrap()),
            (2, Message::Reply(Reply::Ready(Ok(Out::Rd(_)))))
        ));
        assert!(!links.has_message());
    }

    #[test]
    fn an_expired_dispatch_budget_leaves_the_request_for_the_next_turn() {
        let kernel = Kernel::new(clock::now, heap, Limits::default());
        let (inbound, mut links) = mailbox(1, &kernel);
        let answer = request(&inbound, 1, 1, &connect());
        links.drain_to(&kernel, Instant::now());
        assert!(matches!(
            answer.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        assert!(links.connections.is_empty());
        links.drain_to(&kernel, Instant::now() + Duration::from_secs(1));
        assert!(matches!(
            reply(answer.recv().unwrap()).1,
            Message::Reply(Reply::Ready(Ok(Out::Rds(_))))
        ));
    }

    #[test]
    fn dispatch_count_yields_with_the_next_clients_request_intact() {
        let kernel = Kernel::new(clock::now, heap, Limits::default());
        let (inbound, mut links) = mailbox(REMOTE_BATCH + 1, &kernel);
        let answers: Vec<_> = (0..=REMOTE_BATCH)
            .map(|id| request(&inbound, id as u64, 1, &connect()))
            .collect();
        links.drain_to(&kernel, Instant::now() + Duration::from_secs(1));
        assert!(matches!(
            answers[REMOTE_BATCH].try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        for answer in &answers[..REMOTE_BATCH] {
            assert!(matches!(
                reply(answer.try_recv().unwrap()).1,
                Message::Reply(Reply::Ready(Ok(Out::Rds(_))))
            ));
        }
        links.drain_to(&kernel, Instant::now() + Duration::from_secs(1));
        assert!(matches!(
            reply(answers[REMOTE_BATCH].try_recv().unwrap()).1,
            Message::Reply(Reply::Ready(Ok(Out::Rds(_))))
        ));
    }

    #[test]
    fn queue_overflow_closes_the_offending_socket_before_teardown_waits() {
        use std::io::{Read as _, Write as _};
        use std::os::unix::net::UnixStream;
        let name = std::env::temp_dir()
            .join(format!("reovim-queue-overflow-{}.sock", std::process::id()));
        let listener = link::listen(name.to_str().unwrap()).unwrap();
        let mut peer = UnixStream::connect(&name).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let end = link::accept(&listener).unwrap();
        std::fs::remove_file(name).unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let lease = Lease::take(&active).unwrap();
        let kernel = Kernel::new(clock::now, heap, Limits::default());
        let (inbound, mut links) = mailbox(1, &kernel);
        let first = request(&inbound, 1, 1, &connect());
        let worker = thread::spawn(move || {
            io_loop(2, end, &inbound, None, lease);
        });
        let bytes = wire::encode(1, &connect());
        peer.write_all(&u32::try_from(bytes.len()).unwrap().to_le_bytes())
            .unwrap();
        peer.write_all(&bytes).unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(links.step(&kernel, Some(Duration::ZERO)));
        assert!(matches!(
            reply(first.recv().unwrap()).1,
            Message::Reply(Reply::Ready(Ok(Out::Rds(_))))
        ));
        assert!(links.step(&kernel, Some(Duration::from_secs(2))));
        worker.join().unwrap();
        assert!(links.connections.contains_key(&1));
        assert!(!links.connections.contains_key(&2));
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn partial_frame_link_admission_is_bounded_until_teardown() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut held: Vec<_> =
            (0..MAX_LINKS).map(|_| Lease::take(&active).unwrap()).collect();
        assert!(Lease::take(&active).is_none());
        drop(held.pop());
        assert!(Lease::take(&active).is_some());
    }
}

#[cfg(test)]
#[path = "server/worker_tests.rs"]
mod worker_tests;

#[cfg(test)]
#[path = "server/spell_tests.rs"]
mod spell_tests;

#[cfg(test)]
#[path = "server/view_tests.rs"]
mod view_tests;

#[cfg(test)]
#[path = "server/wake_tests.rs"]
mod wake_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "server/frame_tests.rs"]
mod frame_tests;

#[cfg(test)]
mod quit_tests;

#[cfg(test)]
mod socket_tests;

#[cfg(test)]
mod rejoin_tests;

#[cfg(test)]
mod together_tests;

#[cfg(all(test, target_os = "linux"))]
mod signal_tests;
