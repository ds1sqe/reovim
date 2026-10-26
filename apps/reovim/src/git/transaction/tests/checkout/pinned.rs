//! Public picker consumer, owned native mutation and remaining-draft refresh.

use super::{fixture, git, mounted, retired, wrapper};
use reovim_client_api::{
    buffers,
    chrome::{pick_owner, picker},
    draft,
};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Picker {
    epoch: Cell<u64>,
    owner: Cell<Option<Rd>>,
    items: RefCell<Vec<picker::Item>>,
    done: Cell<bool>,
}

impl Module for Picker {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(rd, Flags::WRITE, &[picker::decl()])
    }
}

impl Driver for Picker {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        hash: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if hash == picker::hash() {
            return picker::dispatch(self, ctx, Rd(rd), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl picker::Api for Picker {
    fn children(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: picker::Open,
    ) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn items(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: picker::Items,
    ) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
    fn start(
        &self,
        _: &dyn Calls,
        _: Rd,
        start: picker::Start,
    ) -> Result<u64, Error> {
        self.owner.set(Some(start.owner));
        self.epoch.set(self.epoch.get() + 1);
        Ok(self.epoch.get())
    }
    fn append(
        &self,
        _: &dyn Calls,
        _: Rd,
        batch: picker::Batch,
    ) -> Result<(), Error> {
        assert_eq!(self.owner.get(), Some(batch.owner));
        self.items.borrow_mut().extend(batch.items);
        self.done.set(batch.done);
        Ok(())
    }
    fn replace(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: picker::Replacement,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn preview(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: picker::Preview,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn cancel(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: picker::Cancel,
    ) -> Result<(), Error> {
        Ok(())
    }
}

fn buffer(ctx: &dyn Calls, file: &str) -> Rd {
    let source =
        cell::resolve(ctx, ROOT, &format!("/module/fs/root/{file}")).unwrap();
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let rd = buffers::Call(&mut &*ctx, h).open(source).unwrap();
    ops::close(ctx, h).unwrap();
    rd
}

#[test]
fn app_pin_keeps_checkout_and_refresh_after_origin_close() {
    let fixture = fixture();
    for (branch, bytes) in [("main", b"old\n"), ("other", b"new\n")] {
        git(&fixture.root, &["checkout", "-q", branch]);
        for file in ["remaining", "dirty"] {
            std::fs::write(fixture.root.join(file), bytes).unwrap();
        }
        git(&fixture.root, &["add", "remaining", "dirty"]);
        git(&fixture.root, &["commit", "-qm", "more files"]);
    }
    git(&fixture.root, &["checkout", "-q", "main"]);
    let checkout = wrapper(
        &fixture,
        concat!(
            "printf started > .checkout-started\n",
            "while [ ! -f .checkout-release ]; do /bin/sleep 0.01; done\n",
        ),
    );
    let (_rig, host, repo) = mounted(&fixture, checkout);
    let picker = Rc::new(Picker::default());
    host.load("picker", picker.clone(), vec![picker.clone()]).unwrap();
    let (service, module) = crate::tui::git_service(&host).unwrap();
    let own = host.own();
    let ctx = &own as &dyn Calls;
    let origin = buffer(ctx, "file");
    let remaining = buffer(ctx, "remaining");
    let dirty = buffer(ctx, "dirty");
    let dirty_h = ctx.open(dirty, Rights::READ | Rights::WRITE).unwrap();
    reovim_module_text::text::Call(&mut &*ctx, dirty_h)
        .replace(reovim_module_text::text::Edit {
            at: 0,
            len: 0,
            text: "typed ".into(),
        })
        .unwrap();
    let name = ops::info(ctx, origin).unwrap().name.unwrap();
    let node = cell::resolve(ctx, ROOT, &format!("/self/git/{name}")).unwrap();
    let h = ctx.open(node, Rights::WRITE).unwrap();
    reovim_client_api::git::Call(&mut &*ctx, h).branches().unwrap();
    ops::close(ctx, h).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut now = 0;
    while !picker.done.get() {
        tick(&service, &host, module, &mut now, deadline);
    }
    let id = picker
        .items
        .borrow()
        .iter()
        .find(|item| item.text.contains("heads/other"))
        .unwrap()
        .id;
    let owner = ctx.open(picker.owner.get().unwrap(), Rights::WRITE).unwrap();
    pick_owner::Call(&mut &*ctx, owner)
        .choose(pick_owner::Choice { epoch: picker.epoch.get(), id })
        .unwrap();
    ops::close(ctx, owner).unwrap();
    while !fixture.root.join(".checkout-started").exists() {
        tick(&service, &host, module, &mut now, deadline);
    }
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    buffers::Call(&mut &*ctx, h).close(origin).unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(host.unload("git"), Err(Error::Denied));
    std::fs::write(fixture.root.join(".checkout-release"), b"release").unwrap();
    while ops::bytes(ctx, remaining).unwrap() != b"new\n"
        || !external_notice(ctx)
    {
        tick(&service, &host, module, &mut now, deadline);
    }
    assert_eq!(ops::bytes(ctx, dirty).unwrap(), b"typed old\n");
    assert_eq!(draft::Call(&mut &*ctx, dirty_h).sync(), Err(Error::Stale));
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/other\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("dirty")).unwrap(), b"new\n");
    ops::close(ctx, dirty_h).unwrap();
    ops::close(ctx, repo).unwrap();
    retired();
}

fn tick(
    service: &reovim_plugin_git::Git,
    host: &reovim_client::Host,
    module: reovim_kernel_interface::ModuleId,
    now: &mut u64,
    deadline: Instant,
) {
    assert!(Instant::now() < deadline, "owned checkout/refresh stalled");
    *now += 1_000_000;
    service.tick(&host.calls(module), *now).unwrap();
    std::thread::sleep(Duration::from_millis(1));
}

fn external_notice(ctx: &dyn Calls) -> bool {
    let rd = cell::resolve(ctx, ROOT, "/self/git/messages").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let bytes = ops::read(ctx, h, 1, 65536).unwrap();
    ops::close(ctx, h).unwrap();
    let messages: Vec<reovim_client_api::chrome::messages::Message> =
        reovim_client_region::messages::parse(&bytes).unwrap();
    messages.iter().any(|message| message.text.contains("external change"))
}
