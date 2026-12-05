//! Real Fs leases through the owned Spell loader.

use super::*;
use reovim_kernel_interface::{Calls, Driver, DriverId, Flags, Hash, Module};
use reovim_sdk::{source, source2};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

const DIC_LIMIT: usize = 8 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    DenyOpen,
    FirstRead,
    FinalRead,
}

struct Trace {
    leases: RefCell<Vec<Rd>>,
    apis: RefCell<Vec<Hash>>,
    fault: Cell<Fault>,
    selected: Cell<Option<u64>>,
    aff: PathBuf,
}

impl Trace {
    fn first(&self) -> Rd {
        *self.leases.borrow().first().expect("real Source lease")
    }

    fn clear(&self) {
        self.leases.borrow_mut().clear();
        self.apis.borrow_mut().clear();
        self.selected.set(None);
    }

    fn first_optional(&self) -> Option<Rd> {
        self.leases.borrow().first().copied()
    }
}

struct ObservedFs {
    real: Rc<dyn Driver>,
    trace: Rc<Trace>,
}

impl Driver for ObservedFs {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.real.lookup(ctx, rd, name)
    }

    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        if Some(rd) == self.trace.first_optional()
            && self.trace.fault.get() == Fault::DenyOpen
        {
            self.trace.fault.set(Fault::None);
            return Reply::err(Error::Denied);
        }
        let reply = self.real.open(ctx, rd, rights);
        if Some(rd) == self.trace.first_optional()
            && let Reply::Ready(Ok(cookie)) = &reply
        {
            self.trace.selected.set(Some(*cookie));
        }
        reply
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let selected = self.trace.selected.get() == Some(h);
        let fault = self.trace.fault.get();
        if selected
            && ((fault == Fault::FirstRead && at == 0 && len > 0)
                || (fault == Fault::FinalRead && len == 0))
        {
            self.trace.fault.set(Fault::None);
            std::fs::write(&self.trace.aff, b"changed extent").unwrap();
        }
        self.real.read(ctx, h, at, len)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let reply = self.real.call(ctx, h, api, method, input);
        if (api == source::hash() || api == source2::hash())
            && let Reply::Ready(Ok(bytes)) = &reply
        {
            let over = observed_over(api, bytes);
            self.trace.leases.borrow_mut().push(over);
            self.trace.apis.borrow_mut().push(api);
        }
        reply
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.real.close(ctx, h)
    }
}

fn observed_over(api: Hash, bytes: &[u8]) -> Rd {
    if api == source::hash() {
        decode::<source::Lease>(bytes).unwrap().over
    } else {
        decode::<source2::Lease>(bytes).unwrap().over
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("reovim-spell-source-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("en.aff"), AFF).unwrap();
        std::fs::write(path.join("en.dic"), DIC).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("failed Spell source fixture: {}", self.0.display());
            return;
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Scene {
    dir: Dir,
    kernel: Kernel,
    caller: Caller,
    seq: u64,
    aff: Rd,
    dic: Rd,
    opener: Rd,
    spell: Rd,
    trace: Rc<Trace>,
}

impl Scene {
    fn new(name: &str, fault: Fault) -> Self {
        let dir = Dir::new(name);
        let trace = Rc::new(Trace {
            leases: RefCell::new(Vec::new()),
            apis: RefCell::new(Vec::new()),
            fault: Cell::new(fault),
            selected: Cell::new(None),
            aff: dir.path("en.aff"),
        });
        let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
        let fs = reovim_module_fs::boot(dir.0.to_str().unwrap());
        let wrapped = Rc::new(ObservedFs {
            real: fs.drivers.into_iter().next().unwrap(),
            trace: trace.clone(),
        });
        kernel.load("fs", fs.module, vec![wrapped]).unwrap();
        let endpoint =
            provider::owner(|| reovim_module_spell::boot("")).unwrap();
        let module = kernel.load_provider("spell", 1, endpoint).unwrap();
        pump(&kernel, || kernel.provider_ready(module).unwrap());
        let caller = kernel.caller_new();
        let mut seq = 0;
        let aff = path(
            &kernel,
            caller,
            &mut seq,
            &["module", "fs", "root", "en.aff"],
        );
        let dic = path(
            &kernel,
            caller,
            &mut seq,
            &["module", "fs", "root", "en.dic"],
        );
        let spell = path(&kernel, caller, &mut seq, &["module", "spell"]);
        let opener =
            path(&kernel, caller, &mut seq, &["module", "spell", "open"]);
        Self { dir, kernel, caller, seq, aff, dic, opener, spell, trace }
    }

    fn load(&mut self, lang: &str) -> Result<Rd, Error> {
        let h = opened(
            &self.kernel,
            self.caller,
            &mut self.seq,
            self.opener,
            Rights::WRITE,
        );
        self.seq += 1;
        let reply = self.kernel.submit(
            self.caller,
            self.seq,
            Op::Call {
                h,
                api: spell_open::hash(),
                method: 0,
                input: encode(&spell_open::Load {
                    lang: lang.into(),
                    aff: self.aff,
                    dic: self.dic,
                }),
            },
        );
        assert!(matches!(&reply, Reply::Pending(_)), "owned Spell Call");
        let result =
            settled_result(&self.kernel, self.caller, &mut self.seq, reply);
        request(&self.kernel, self.caller, &mut self.seq, Op::Close { h });
        let Out::Bytes(bytes) = result? else { return Err(Error::Invalid) };
        decode(&bytes).map_err(|_| Error::Invalid)
    }

    fn quiet(&self) {
        pump(&self.kernel, || !self.kernel.workers_active());
    }

    fn missing(&mut self, lang: &str) {
        self.seq += 1;
        let op = Op::Lookup { rd: self.spell, name: lang.into() };
        let reply = self.kernel.submit(self.caller, self.seq, op);
        let result =
            settled_result(&self.kernel, self.caller, &mut self.seq, reply);
        assert!(result.is_err(), "language was published");
    }

    fn gone(&mut self, over: Rd) {
        self.seq += 1;
        assert_eq!(
            self.kernel.submit(self.caller, self.seq, Op::Info { rd: over }),
            Reply::err(Error::Invalid)
        );
        self.seq += 1;
        let op = Op::Open { rd: over, rights: Rights::READ };
        assert_eq!(
            self.kernel.submit(self.caller, self.seq, op),
            Reply::err(Error::Invalid)
        );
    }

    fn retired(&mut self) {
        self.quiet();
        let overs = self.trace.leases.borrow().clone();
        for over in overs {
            self.gone(over);
        }
    }

    fn check_playing(&mut self, language: Rd) {
        let h = opened(
            &self.kernel,
            self.caller,
            &mut self.seq,
            language,
            Rights::READ,
        );
        let out = request(
            &self.kernel,
            self.caller,
            &mut self.seq,
            Op::Call {
                h,
                api: spell::hash(),
                method: 0,
                input: encode(&String::from("playing")),
            },
        );
        let Out::Bytes(bytes) = out else { panic!("check reply") };
        assert_eq!(decode::<bool>(&bytes), Ok(true));
        request(&self.kernel, self.caller, &mut self.seq, Op::Close { h });
    }

    fn finish(self) {
        self.kernel.caller_end(self.caller);
        self.quiet();
        assert_eq!(self.kernel.unload("spell"), Ok(()));
        self.quiet();
        assert_eq!(self.kernel.unload("fs"), Ok(()));
    }
}

fn settled_result(
    kernel: &Kernel,
    caller: Caller,
    seq: &mut u64,
    mut reply: Reply<Out>,
) -> Result<Out, Error> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let token = match reply {
            Reply::Ready(result) => return result,
            Reply::Pending(token) => token,
        };
        assert!(Instant::now() < end, "owned Spell did not settle");
        kernel.poll_workers(REMOTE_BATCH);
        *seq += 1;
        reply = kernel.submit(caller, *seq, Op::Ask { token });
        thread::yield_now();
    }
}

fn pump(kernel: &Kernel, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "provider did not settle");
        kernel.poll_workers(REMOTE_BATCH);
        thread::yield_now();
    }
}

#[test]
fn refused_first_over_open_retires_its_fs_lease() {
    let mut scene = Scene::new("denied-open", Fault::DenyOpen);
    assert_eq!(scene.load("en"), Err(Error::Denied));
    scene.quiet();
    let over = scene.trace.first();
    scene.gone(over);
    assert_eq!(scene.trace.apis.borrow().first(), Some(&source2::hash()));
    scene.missing("en");
    scene.trace.clear();
    let lang = scene.load("en").unwrap();
    scene.retired();
    scene.check_playing(lang);
    scene.finish();
}

#[test]
fn source_read_failures_retire_overs_and_allow_same_language_retry() {
    for (name, fault) in
        [("first", Fault::FirstRead), ("final", Fault::FinalRead)]
    {
        let mut scene = Scene::new(name, fault);
        assert_eq!(scene.load("en"), Err(Error::Stale));
        scene.retired();
        scene.missing("en");
        std::fs::write(scene.dir.path("en.aff"), AFF).unwrap();
        scene.trace.clear();
        let lang = scene.load("en").unwrap();
        scene.retired();
        scene.check_playing(lang);
        scene.finish();
    }
}

#[test]
fn rejected_size_encoding_and_dictionary_do_not_publish_language() {
    let oversized = vec![b'x'; DIC_LIMIT + 1];
    for (name, aff, dic, error) in [
        ("size", AFF, oversized.as_slice(), Error::NoSpace),
        ("encoding", b"SET ISO-8859-1\n", DIC, Error::Unsupported),
        ("invalid", AFF, b"\xff", Error::Invalid),
    ] {
        let mut scene = Scene::new(name, Fault::None);
        std::fs::write(scene.dir.path("en.aff"), aff).unwrap();
        std::fs::write(scene.dir.path("en.dic"), dic).unwrap();
        assert_eq!(scene.load("en"), Err(error));
        scene.retired();
        scene.missing("en");
        std::fs::write(scene.dir.path("en.aff"), AFF).unwrap();
        std::fs::write(scene.dir.path("en.dic"), DIC).unwrap();
        scene.trace.clear();
        let lang = scene.load("en").unwrap();
        scene.retired();
        scene.check_playing(lang);
        scene.finish();
    }
}

#[test]
fn repeated_refused_first_opens_reuse_the_source_lease_budget() {
    let mut scene = Scene::new("budget", Fault::None);
    for _ in 0..=64 {
        scene.trace.fault.set(Fault::DenyOpen);
        assert_eq!(scene.load("en"), Err(Error::Denied));
        scene.quiet();
        let over = scene.trace.first();
        scene.gone(over);
        scene.missing("en");
        scene.trace.clear();
    }
    let lang = scene.load("en").unwrap();
    scene.retired();
    scene.check_playing(lang);
    scene.finish();
}

struct Source1Only;

impl Module for Source1Only {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        for name in ["aff", "dic"] {
            let rd = ctx.register(DriverId(0), home, Some(name))?;
            ctx.report(rd, Flags::READ, &[source::decl()])?;
        }
        Ok(())
    }
}

impl Driver for Source1Only {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        _: Hash,
        _: u16,
        _: &[u8],
    ) -> Reply<Vec<u8>> {
        panic!("Spell must not fall back to Source/1")
    }

    fn close(&self, _: &dyn Calls, _: u64) -> Reply<()> {
        Reply::ok(())
    }
}

#[test]
fn source1_only_files_refuse_without_a_fallback_or_language() {
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let old = Rc::new(Source1Only);
    kernel.load("old", old.clone(), vec![old]).unwrap();
    let endpoint = provider::owner(|| reovim_module_spell::boot("")).unwrap();
    let module = kernel.load_provider("spell", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).unwrap());
    let caller = kernel.caller_new();
    let mut seq = 0;
    let aff = path(&kernel, caller, &mut seq, &["module", "old", "aff"]);
    let dic = path(&kernel, caller, &mut seq, &["module", "old", "dic"]);
    let spell = path(&kernel, caller, &mut seq, &["module", "spell"]);
    let open = path(&kernel, caller, &mut seq, &["module", "spell", "open"]);
    let h = opened(&kernel, caller, &mut seq, open, Rights::WRITE);
    seq += 1;
    let reply = kernel.submit(
        caller,
        seq,
        Op::Call {
            h,
            api: spell_open::hash(),
            method: 0,
            input: encode(&spell_open::Load { lang: "en".into(), aff, dic }),
        },
    );
    assert_eq!(
        settled_result(&kernel, caller, &mut seq, reply),
        Err(Error::Unsupported)
    );
    request(&kernel, caller, &mut seq, Op::Close { h });
    seq += 1;
    let lookup = Op::Lookup { rd: spell, name: "en".into() };
    let reply = kernel.submit(caller, seq, lookup);
    assert!(
        settled_result(&kernel, caller, &mut seq, reply).is_err(),
        "language was published"
    );
    kernel.caller_end(caller);
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("spell"), Ok(()));
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("old"), Ok(()));
}
