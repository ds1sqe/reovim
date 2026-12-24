use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};

use reovim_client::{Carrier, Client, Clip, Fault, Host, Rvm, bin};
use reovim_host::{clock, mem};
use reovim_kernel_interface::{Booted, ModuleId, Op};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, NoLoader};
use reovim_module_search::Search;
use reovim_module_text::Text;
use reovim_sdk::ops;

/// The process heap as the host counts it, in the Kernel's own shape.
/// The rig passes what the server passes, so a test reading `/sys/mem`
/// reads the same numbers the editor does.
fn heap() -> Heap {
    let counted = mem::heap();
    Heap { live: counted.live, peak: counted.peak, allocs: counted.allocs }
}

type Observer = Rc<RefCell<Option<Box<dyn Fn(&Op)>>>>;

type ReplyOverride = Rc<Cell<Option<Result<Vec<u8>, Fault>>>>;

/// A Carrier over a `Connection` on this thread, no link; every
/// message it moves is counted, which is how a case says an op reached
/// the server and how one says none did.
struct Local {
    kernel: Rc<Kernel>,
    connection: Rc<RefCell<Connection>>,
    sent: Rc<Cell<u32>>,
    /// The Hosts of this rig that were there before this Client, and
    /// never its own, whose wire is in use while it waits.
    others: Vec<Weak<Host>>,
    held: Rc<Cell<bool>>,
    held_paths: Rc<Cell<bool>>,
    lost_history: Rc<Cell<bool>>,
    reply: ReplyOverride,
    /// Whether the last reply was a substitute: such a link can be opened
    /// again, a lost one cannot.
    replaced: bool,
    observer: Observer,
    queued: Option<Vec<u8>>,
    ready: Option<Vec<u8>>,
    gated: bool,
}

impl Carrier for Local {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        // One thread cannot hold a reply and go on, so a waiting
        // caller is the failure: a real link would stand here.
        assert!(
            !(self.held_paths.get() && path_request(bytes)),
            "waited on a held path reply"
        );
        self.handled(bytes)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        if self.queued.is_some() || self.ready.is_some() {
            return Err(reovim_kernel_interface::Error::Busy.into());
        }
        self.queued = Some(bytes);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        if let Some(bytes) = self.queued.take() {
            self.dispatch_owned(&bytes)?;
        }
        if self.held.get() && self.gated {
            return Ok(None);
        }
        let Some(bytes) = self.ready.take() else { return Ok(None) };
        let substitute = self.reply.take();
        self.replaced = matches!(substitute, Some(Ok(_)));
        substitute.unwrap_or(Ok(bytes)).map(Some)
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        // A lost history reply stays parked while reconnect is pending.
        if self.ready.is_some() {
            return Err(reovim_kernel_interface::Error::Busy.into());
        }
        if !self.replaced {
            return Err(Fault::Carrier);
        }
        let mut connection = self.connection.borrow_mut();
        connection.end(&self.kernel);
        *connection = Connection::new();
        Ok(())
    }

    /// One turn of every Client that was here first, which is what
    /// makes two Clients on one thread able to wait on each other: the
    /// `Since` brings over what the server asks of them and `serve`
    /// answers it.
    fn pause(&mut self) {
        for host in self.others.iter().filter_map(Weak::upgrade) {
            let _ = ops::since(&host.own(), 0);
            host.serve();
        }
    }
}

fn flush_request(bytes: &[u8]) -> bool {
    use reovim_kernel_interface::Op;
    use reovim_kernel_interface::wire::{self, Message};
    matches!(wire::decode(bytes), Some((_, Message::Request(
        Op::Call { api, method: 1, .. }
    ))) if [reovim_text_api::text::hash(), reovim_text_api::seen::hash()]
        .contains(&api))
}

fn path_request(bytes: &[u8]) -> bool {
    use reovim_kernel_interface::Op;
    use reovim_kernel_interface::wire::{self, Message};
    matches!(
        wire::decode(bytes),
        Some((_, Message::Request(Op::Info { .. } | Op::Parent { .. })))
    )
}

fn history_request(bytes: &[u8]) -> bool {
    use reovim_kernel_interface::Op;
    use reovim_kernel_interface::wire::{self, Message};
    matches!(wire::decode(bytes), Some((_, Message::Request(
        Op::Call { api, method: 0, .. }
    ))) if api == reovim_text_api::seen::hash())
}

impl Local {
    fn dispatch_owned(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        self.gated = flush_request(bytes);
        self.ready = Some(self.handled(bytes)?);
        if self.lost_history.get() && history_request(bytes) {
            self.lost_history.set(false);
            return Err(Fault::Carrier);
        }
        Ok(())
    }

    fn handled(&self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        use reovim_kernel_interface::wire::{self, Message};
        self.sent.set(self.sent.get() + 1);
        let reply = self
            .connection
            .borrow_mut()
            .handle(&self.kernel, bytes, &mut NoLoader)
            .ok_or(Fault::Wire)?;
        if let Some(observe) = self.observer.borrow().as_ref()
            && let Some((_, Message::Request(op))) = wire::decode(bytes)
        {
            observe(&op);
        }
        Ok(reply)
    }
}

/// One Kernel with fs mirroring a fresh directory, text and the
/// Drivers under `/bin` the server links, beside a clipboard store of
/// its own a Client takes as its machine's; the directory goes with it.
pub struct Rig {
    dir: PathBuf,
    kernel: Rc<Kernel>,
    /// The text Module, and whom it calls as.
    text: (Weak<Text>, ModuleId),
    clipboard: Rc<RefCell<Vec<u8>>>,
    /// Messages every Client of this rig has put on the link.
    sent: Rc<Cell<u32>>,
    /// Every Host this rig has made, in the order it made them: what a
    /// later Client's waits answer.
    hosts: RefCell<Vec<Weak<Host>>>,
    /// The link of every Client, in the order they connected.
    links: RefCell<Vec<Rc<RefCell<Connection>>>>,
    held: Rc<Cell<bool>>,
    held_paths: Rc<Cell<bool>>,
    lost_history: Rc<Cell<bool>>,
    reply: ReplyOverride,
    observer: Observer,
}

impl Rig {
    /// For the test named `test`, with the default limits.
    ///
    /// # Panics
    /// When the directory cannot be made or a Module refuses to load.
    #[must_use]
    pub fn new(test: &str) -> Self {
        Self::with(test, Limits::default())
    }

    /// For the test named `test`, with `limits`.
    ///
    /// # Panics
    /// As [`Self::new`].
    #[must_use]
    pub fn with(test: &str, limits: Limits) -> Self {
        Self::built(test, limits, None)
    }

    /// For the test named `test`, whose text Module holds at most
    /// `bytes` across every state of every Buffer: what a case over a
    /// Buffer that refuses the state an edit would make stands on. A
    /// file of exactly `bytes` opens and leaves no room for a second
    /// state.
    ///
    /// # Panics
    /// As [`Self::new`].
    #[must_use]
    pub fn holding(test: &str, bytes: usize) -> Self {
        Self::built(test, Limits::default(), Some(bytes))
    }

    /// The three constructors in one; `held` is the limit the text
    /// Module is given, `None` being the Module's own.
    fn built(test: &str, limits: Limits, held: Option<usize>) -> Self {
        // Tests run side by side, and two may give one name: each has its
        // own files all the same.
        static BUILT: AtomicUsize = AtomicUsize::new(0);
        let (id, nth) =
            (std::process::id(), BUILT.fetch_add(1, Ordering::Relaxed));
        let name = format!("reovim-rig-{id}-{nth}-{test}");
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let kernel = Kernel::new(clock::now, heap, limits);
        let driver = Rc::new(held.map_or_else(Text::new, Text::with_limit));
        let module = Rc::downgrade(&driver);
        let booted = [
            ("fs", reovim_module_fs::boot(dir.to_str().unwrap())),
            ("text", Booted { module: driver.clone(), drivers: vec![driver] }),
            ("coreutils", reovim_module_coreutils::boot("")),
            ("sysutils", reovim_module_sysutils::boot("")),
        ];
        let ids = booted.map(|(name, module)| {
            kernel.load(name, module.module, module.drivers).unwrap()
        });
        let clipboard = Rc::new(RefCell::new(Vec::new()));
        let sent = Rc::new(Cell::new(0));
        let hosts = RefCell::new(Vec::new());
        Self {
            dir,
            kernel: Rc::new(kernel),
            text: (module, ids[1]),
            clipboard,
            sent,
            hosts,
            links: RefCell::default(),
            held: Rc::default(),
            held_paths: Rc::default(),
            lost_history: Rc::default(),
            reply: Rc::default(),
            observer: Rc::default(),
        }
    }

    /// Observe completed requests before the Client gets the reply.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("observe-requests");
    /// rig.observe(|_| {});
    /// ```
    pub fn observe(&self, observe: impl Fn(&Op) + 'static) {
        *self.observer.borrow_mut() = Some(Box::new(observe));
    }

    /// How many full trees the Server built for a shared Text Buffer.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let rig = reovim_rig::Rig::new("no-server-trees");
    /// assert_eq!(rig.history_tree_builds(Rd(0)), None);
    /// ```
    #[cfg(feature = "test-counters")]
    #[must_use]
    pub fn history_tree_builds(
        &self,
        rd: reovim_kernel_interface::Rd,
    ) -> Option<u64> {
        self.text.0.upgrade()?.history_tree_builds(rd)
    }

    /// Load a server-side test fixture under `/module/<name>`.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("server-fixture");
    /// rig.load("search", reovim_module_search::boot("")).unwrap();
    /// ```
    ///
    /// # Errors
    /// The Kernel's module installation error.
    pub fn load(
        &self,
        name: &str,
        booted: Booted,
    ) -> Result<(), reovim_kernel_interface::Error> {
        self.kernel.load(name, booted.module, booted.drivers).map(|_| ())
    }

    /// Unload a server fixture to exercise Resource disappearance.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("unload-fixture");
    /// rig.load("search", reovim_module_search::boot("")).unwrap();
    /// rig.unload("search").unwrap();
    /// ```
    ///
    /// # Errors
    /// The Kernel's module removal error.
    pub fn unload(
        &self,
        name: &str,
    ) -> Result<(), reovim_kernel_interface::Error> {
        self.kernel.unload(name)
    }

    /// What the clipboard holds.
    #[must_use]
    pub fn clipboard(&self) -> Vec<u8> {
        self.clipboard.borrow().clone()
    }

    /// The clipboard holds `bytes`, as if another program put them.
    pub fn clip(&self, bytes: &[u8]) {
        *self.clipboard.borrow_mut() = bytes.to_vec();
    }

    /// This store as the machine a Client is given, for `dev::boot`:
    /// what [`Self::clip`] sets and [`Self::clipboard`] reads back.
    #[must_use]
    pub fn clipping(&self) -> Clip {
        let (reads, writes) = (self.clipboard.clone(), self.clipboard.clone());
        Clip::new(
            Box::new(move || Ok(reads.borrow().clone())),
            Box::new(move |bytes: &[u8]| {
                *writes.borrow_mut() = bytes.to_vec();
                Ok(())
            }),
        )
    }

    /// Hold owned `text.replace_many` replies at the carrier boundary.
    /// An independent oracle Client remains available.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("owned-gate");
    /// rig.hold_flush(true);
    /// rig.hold_flush(false);
    /// ```
    pub fn hold_flush(&self, held: bool) {
        self.held.set(held);
    }

    /// Hold every reply that names a place in the tree (`Info` and
    /// `Parent`). A Client that waits for one fails the case at once,
    /// where a real link would stand until the Server answered. Reads
    /// of the held rds before this call are unaffected.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("held-paths");
    /// rig.hold_paths(true);
    /// rig.hold_paths(false);
    /// ```
    pub fn hold_paths(&self, held: bool) {
        self.held_paths.set(held);
    }

    /// Lose the next owned undo/redo reply after provider entry.
    /// Hold reconnect in flight while independent Clients keep working.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("lost-history");
    /// rig.lose_history_reply();
    /// ```
    pub fn lose_history_reply(&self) {
        self.lost_history.set(true);
    }

    /// Substitute the next owned reply after the Kernel handled the call.
    /// The link can be opened again after bytes, and not after a fault.
    ///
    /// ```
    /// use reovim_kernel_interface::Op;
    /// use reovim_client::ROOT;
    /// let rig = reovim_rig::Rig::new("broken-reply");
    /// let mut client = rig.client();
    /// rig.replace_owned_reply(Ok(Vec::new()));
    /// let id = client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    /// while client.owned_waiting() { client.poll_owned(); }
    /// assert_eq!(client.take_broken_reply(), Some("Info"));
    /// assert!(client.take_completion(id).unwrap().result.is_ok());
    /// ```
    pub fn replace_owned_reply(&self, reply: Result<Vec<u8>, Fault>) {
        self.reply.set(Some(reply));
    }

    /// A connected Client of its own.
    ///
    /// # Panics
    /// When the Kernel refuses the connection.
    #[must_use]
    pub fn client(&self) -> Client {
        let connection = Rc::new(RefCell::new(Connection::new()));
        self.links.borrow_mut().push(connection.clone());
        let kernel = self.kernel.clone();
        let sent = self.sent.clone();
        let others = self.hosts.borrow().clone();
        let carrier = Local {
            kernel,
            connection,
            sent,
            others,
            held: self.held.clone(),
            held_paths: self.held_paths.clone(),
            lost_history: self.lost_history.clone(),
            reply: self.reply.clone(),
            replaced: false,
            observer: self.observer.clone(),
            queued: None,
            ready: None,
            gated: false,
        };
        // Named as an app names itself, so that it can come back.
        let name = format!("rig:{}", self.links.borrow().len()).into_bytes();
        Client::connect(Box::new(carrier), name, None, clock::now).unwrap()
    }

    /// The link of the Client that connected as number `nth` ends, as
    /// when its process does. That Client sends nothing after.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("end-example");
    /// let _gone = rig.client();
    /// rig.end(0);
    /// ```
    ///
    /// # Panics
    /// When fewer Clients have connected.
    pub fn end(&self, nth: usize) {
        self.links.borrow()[nth].borrow_mut().end(&self.kernel);
    }

    /// The turn a server gives the saves that run, between requests.
    ///
    /// ```
    /// reovim_rig::Rig::new("pump-example").pump_saves();
    /// ```
    ///
    /// # Panics
    /// When a save cannot be advanced.
    pub fn pump_saves(&self) {
        let (text, id) = &self.text;
        let text = text.upgrade().unwrap();
        text.pump_saves(&self.kernel.calls(*id)).unwrap();
    }

    /// A Client of its own behind the one door, which is what
    /// everything above the Client takes its ops through: `/self/bin`
    /// served, with no `.rvm` files behind `-l` and no Module loaded
    /// of its own, so a typed line resolves at the server's `/bin` as
    /// it did before there was a Host. It is an `Rc`, a Driver of the
    /// Client's own holding the Host it speaks for.
    ///
    /// # Panics
    /// As [`Self::client`], and when `/self/bin` refuses the two names.
    #[must_use]
    pub fn host(&self) -> Rc<Host> {
        let host = Rc::new(Host::over(self.client(), clock::now));
        bin::boot(&host, Rvm::none()).unwrap();
        self.hosts.borrow_mut().push(Rc::downgrade(&host));
        host
    }

    /// A Client with the display-independent Fipe service loaded.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("scripted-example");
    /// let host = rig.scripted();
    /// assert!(reovim_sdk::cell::resolve(
    ///     &host.own(), reovim_sdk::walk::ROOT, "/self/fipe/exec",
    /// ).is_ok());
    /// ```
    ///
    /// # Panics
    /// When the service refuses to start.
    #[must_use]
    pub fn scripted(&self) -> Rc<Host> {
        let host = self.host();
        let term = reovim_sdk::env::surface();
        host.load("term", term.module, term.drivers).unwrap();
        let fipe = reovim_plugin_fipe::boot();
        host.load("fipe", fipe.module, fipe.drivers).unwrap();
        host
    }

    /// A scripted Client with the app's local command providers.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("utilities-example");
    /// let host = rig.utilities();
    /// let result = reovim_rig::bins::line(
    ///     &host.own(), "/self/term", "ls /module",
    /// ).unwrap();
    /// assert_eq!(result.tier, 0);
    /// ```
    ///
    /// # Panics
    /// If a command provider fails to start.
    #[must_use]
    pub fn utilities(&self) -> Rc<Host> {
        let host = self.scripted();
        for (name, booted) in [
            ("coreutils", reovim_module_coreutils::boot("")),
            ("sysutils", reovim_module_sysutils::boot("")),
        ] {
            host.load(name, booted.module, booted.drivers).unwrap();
        }
        host
    }

    /// A Client of its own with the search Module loaded under
    /// `/self`, as the app's Client loads it: what a case over a
    /// Plugin that searches comes by. `budget` is the work one slice
    /// may spend, `None` being the Module's own.
    ///
    /// [`Self::host`] stands as it is: seven cases of clients/core
    /// assert what `/self` lists, and nothing that does not search
    /// needs the Module.
    ///
    /// # Panics
    /// As [`Self::host`], and when the Module refuses to load.
    #[must_use]
    pub fn searching(&self, budget: Option<usize>) -> Rc<Host> {
        let host = self.utilities();
        let search =
            Rc::new(budget.map_or_else(Search::new, Search::with_budget));
        host.load("search", search.clone(), vec![search]).unwrap();
        host
    }

    /// How many messages the Clients of this rig have sent, which a
    /// case counts around what it claims costs none.
    #[must_use]
    pub fn sent(&self) -> u32 {
        self.sent.get()
    }

    /// The directory fs mirrors.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `name` in the directory holds `content`.
    ///
    /// # Panics
    /// When the file cannot be written.
    pub fn file(&self, name: &str, content: &[u8]) {
        std::fs::write(self.dir.join(name), content).unwrap();
    }

    /// Find an in-progress save in this rig's directory.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("staged-copy");
    /// rig.file("copy", b"original");
    /// assert_eq!(rig.staged("copy"), None);
    /// ```
    ///
    /// # Panics
    /// If the directory cannot be read.
    #[must_use]
    pub fn staged(&self, name: &str) -> Option<PathBuf> {
        let prefix = format!("{name}.{}.", std::process::id());
        std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                let name = path.file_name().unwrap().as_encoded_bytes();
                name.starts_with(prefix.as_bytes()) && name.ends_with(b"~")
            })
    }

    /// What `name` in the directory holds.
    ///
    /// # Panics
    /// When there is no such file.
    #[must_use]
    pub fn disk(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(name)).unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
