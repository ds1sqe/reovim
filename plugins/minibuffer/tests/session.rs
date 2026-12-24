//! A non-Vim owner using only the public prompt and region doors.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip};
use reovim_client_api::chrome::{minibuffer, prompt, regions};
use reovim_client_api::{Key, NONE, keyboard, origin, resolver, window};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, ops, walk::ROOT};

#[derive(Default)]
struct Owner {
    completion: RefCell<Option<prompt::Completion>>,
    changed: RefCell<Vec<String>>,
    submitted: RefCell<Vec<String>>,
    cancelled: Cell<bool>,
    fail: Cell<bool>,
}

impl Module for Owner {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("prompt"))?;
        ctx.report(rd, Flags::READ.union(Flags::WRITE), &[prompt::decl()])
    }
}

impl Driver for Owner {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        _: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        prompt::dispatch(self, ctx, Rd(h), number, input).into()
    }
}

impl prompt::Api for Owner {
    fn changed(&self, _: &dyn Calls, _: Rd, text: String) -> Result<(), Error> {
        self.changed.borrow_mut().push(text);
        if self.fail.get() { Err(Error::Invalid) } else { Ok(()) }
    }

    fn submit(&self, _: &dyn Calls, _: Rd, text: String) -> Result<(), Error> {
        self.submitted.borrow_mut().push(text);
        if self.fail.get() { Err(Error::Invalid) } else { Ok(()) }
    }

    fn cancel(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        self.cancelled.set(true);
        Ok(())
    }

    fn complete(
        &self,
        _: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<prompt::Completion, Error> {
        if let Some(completion) = self.completion.borrow().clone() {
            return Ok(completion);
        }
        Ok(prompt::Completion {
            text,
            from: 0,
            candidates: vec!["set".into()],
            form: "set [option]".into(),
        })
    }
}

struct Scene {
    _rig: Rig,
    host: Rc<Host>,
    owner: Rc<Owner>,
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        let host = rig.utilities();
        dev::boot(&host, Box::new(|_| None), Clip::none(), "", None, None, "")
            .unwrap();
        let owner = Rc::new(Owner::default());
        host.load("owner", owner.clone(), vec![owner.clone()]).unwrap();
        let plugin = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", plugin.module, plugin.drivers).unwrap();
        Self { _rig: rig, host, owner }
    }

    fn at(&self, path: &str) -> Rd {
        cell::resolve(&self.host.own(), ROOT, path).unwrap()
    }

    fn open(&self, label: &str, text: &str) -> Result<(), Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let h = ctx.open(self.at("/self/minibuffer/line"), Rights::WRITE)?;
        let result = minibuffer::Call(&mut ctx, h).open(minibuffer::Open {
            owner: self.at("/self/owner/prompt"),
            prompt: label.into(),
            history: label.into(),
            text: text.into(),
        });
        ops::shut(ctx, &[h]);
        result
    }

    fn key(&self, key: Key) -> Result<bool, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let rd = self.at("/self/dev/regions");
        let h = ctx.open(rd, Rights::WRITE)?;
        let input = resolver::Input {
            press: keyboard::Press { key: key.code(), when: 27, source: rd },
            origin: origin::TYPED,
            released: false,
        };
        let result = regions::Call(&mut ctx, h).route(input);
        ops::shut(ctx, &[h]);
        result
    }

    fn shown(&self) -> String {
        let ctx = self.host.own();
        let bytes = ops::bytes(&ctx, self.at("/self/minibuffer/view")).unwrap();
        let view: window::View = decode(&bytes).unwrap();
        if view.over == NONE {
            return String::new();
        }
        String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap()
    }
}

#[test]
fn edits_completion_history_and_session_focus_use_the_owner() {
    let s = Scene::new("minibuffer-session");
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    s.open(":", "se").unwrap();
    assert_eq!(s.open("/", ""), Err(Error::Busy));
    assert_eq!(s.shown(), ":se");
    s.key(Key::Tab).unwrap();
    assert_eq!(s.shown(), ":set   set [option]");
    assert_eq!(*s.owner.changed.borrow(), ["set "]);
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.submitted.borrow(), ["set "]);
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    s.open(":", "").unwrap();
    s.key(Key::Up).unwrap();
    assert!(s.shown().starts_with(":set "));
    s.key(Key::Down).unwrap();
    assert_eq!(s.shown(), ":");
    s.key(Key::Esc).unwrap();
    assert!(s.owner.cancelled.get());
    assert_eq!(s.shown(), "");
    s.open("/", "").unwrap();
    s.key(Key::Up).unwrap();
    assert_eq!(s.shown(), "/");
}

/// A line left with Esc, Ctrl-C or an Alt key is there again on Up, and
/// was not submitted; an empty one is not kept.
#[test]
fn a_line_that_was_left_is_in_the_history() {
    let s = Scene::new("minibuffer-left");
    for (label, key) in
        [(":", Key::Esc), ("/", Key::Ctrl('c')), ("?", Key::Alt('j'))]
    {
        s.open(label, "left").unwrap();
        s.key(key).unwrap();
        s.open(label, "").unwrap();
        s.key(Key::Esc).unwrap();
        s.open(label, "").unwrap();
        s.key(Key::Up).unwrap();
        assert_eq!(s.shown(), format!("{label}left"));
        s.key(Key::Esc).unwrap();
    }
    assert!(s.owner.submitted.borrow().is_empty());
}

#[test]
fn rejected_edits_keep_the_line_and_submit_failure_still_ends_it() {
    let s = Scene::new("minibuffer-refused");
    s.open("/", "é").unwrap();
    s.owner.fail.set(true);
    assert_eq!(s.key(Key::Char('x')), Err(Error::Invalid));
    assert_eq!(s.shown(), "/é");
    assert_eq!(s.key(Key::Enter), Err(Error::Invalid));
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
}

#[test]
fn owner_removal_closes_the_session_and_releases_focus() {
    let s = Scene::new("minibuffer-owner-gone");
    s.open("/", "needle").unwrap();
    s.host.unload("owner").unwrap();
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
}

#[test]
fn completion_validates_the_normalized_utf8_offset_before_changing_the_line() {
    let s = Scene::new("minibuffer-completion-offset");
    s.open(":", "e é").unwrap();
    s.owner.completion.replace(Some(prompt::Completion {
        text: "edit é".into(),
        from: 6,
        candidates: vec!["else".into()],
        form: String::new(),
    }));
    assert_eq!(s.key(Key::Tab), Err(Error::Invalid));
    assert_eq!(s.shown(), ":e é");
    assert_eq!(*s.owner.changed.borrow(), Vec::<String>::new());
    s.owner.completion.replace(Some(prompt::Completion {
        text: "quit a".into(),
        from: 5,
        candidates: Vec::new(),
        form: String::new(),
    }));
    s.key(Key::Tab).unwrap();
    assert_eq!(s.shown(), ":quit a");
    assert_eq!(*s.owner.changed.borrow(), ["quit a"]);
}

#[test]
fn an_invalid_owner_does_not_open_a_session_or_take_focus() {
    let s = Scene::new("minibuffer-invalid-owner");
    let own = s.host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(s.at("/self/minibuffer/line"), Rights::WRITE).unwrap();
    let result = minibuffer::Call(&mut ctx, h).open(minibuffer::Open {
        owner: s.at("/self/dev/cwd"),
        prompt: ":".into(),
        history: "command".into(),
        text: "ignored".into(),
    });
    ops::shut(ctx, &[h]);
    assert_eq!(result, Err(Error::Invalid));
    assert_eq!(s.shown(), "");
    assert_eq!(s.key(Key::Char('x')), Ok(false));
    s.open(":", "").unwrap();
    s.key(Key::Enter).unwrap();
    assert_eq!(*s.owner.submitted.borrow(), [""]);
}
