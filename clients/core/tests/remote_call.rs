//! Calls through the public Host and the Kernel's Client mirror.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client::{Calls, Host, ROOT};
use reovim_kernel_interface::{
    Decl, Driver, DriverId, Error, Field, Flags, Hash, Method, Module, Op, Out,
    Rd, Reply, Rights, Ty,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops};

fn declaration() -> Decl {
    let mut methods: Vec<_> =
        [(0, "double", Rights::READ), (1, "change", Rights::WRITE)]
            .map(|(number, name, right)| Method {
                number,
                name: name.into(),
                input_name: Some("value".into()),
                input: Ty::U64,
                output: Ty::U64,
                right,
            })
            .into();
    for (number, name, input, output) in [
        (3, "reply", Ty::Unit, Ty::Rd),
        (4, "identity", Ty::Rd, Ty::Rd),
        (5, "global", Ty::Unit, Ty::Rd),
        (6, "malformed", Ty::Unit, Ty::U64),
        (7, "nested", nested(), nested()),
        (8, "previous", Ty::Unit, Ty::Rd),
    ] {
        methods.push(Method {
            number,
            name: name.into(),
            input_name: None,
            input,
            output,
            right: Rights::READ,
        });
    }
    Decl { api: "proxy.sample".into(), ver: 1, methods, records: vec![] }
}

#[derive(Default)]
struct Sample {
    called: Cell<u64>,
    replies: cell::Cells,
    last: Cell<u64>,
}

impl Module for Sample {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("value"))?;
        ctx.report(
            rd,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[declaration()],
        )
    }
}

impl Driver for Sample {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        _: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.called.set(self.called.get() + 1);
        match method {
            3 => self
                .replies
                .open(ctx, DriverId(0), Rd(h), b"answer".to_vec())
                .map(|rd| {
                    self.last.set(rd.0);
                    rd.0.to_le_bytes().to_vec()
                })
                .into(),
            4 | 7 => Reply::ok(input.to_vec()),
            5 => Reply::ok(ROOT.0.to_le_bytes().to_vec()),
            6 => Reply::ok(vec![1]),
            8 => Reply::ok(self.last.get().to_le_bytes().to_vec()),
            _ => doubled(input),
        }
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.replies.read(ctx, Rd(h), at, len).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        let _ = self.replies.close(ctx, Rd(h));
        Reply::ok(())
    }
}

fn loaded(rig: &Rig) -> (Rc<Host>, Rc<Sample>) {
    let host = rig.host();
    let sample = Rc::new(Sample::default());
    host.load("sample", sample.clone(), vec![sample.clone()]).unwrap();
    (host, sample)
}

fn a_remote_discovers_the_declaration_and_calls_the_same_provider_body() {
    let rig = Rig::new("remote-typed-call");
    let (host, sample) = loaded(&rig);
    let remote = rig.host();
    let ctx = remote.own();
    let there =
        cell::resolve(&ctx, ROOT, "/session/1/client/1/self/sample/value")
            .unwrap();
    let here = cell::resolve(&host.own(), ROOT, "/self/sample/value").unwrap();
    let decl = declaration();
    assert_eq!(ops::info(&ctx, there).unwrap().apis, [decl.hash()]);
    let input = 21_u64.to_le_bytes().to_vec();
    let near = ops::call(
        &host.own(),
        here,
        decl.hash(),
        &decl.methods[0],
        input.clone(),
    )
    .unwrap();
    let far =
        ops::call(&ctx, there, decl.hash(), &decl.methods[0], input).unwrap();
    assert_eq!(far, 42_u64.to_le_bytes());
    assert_eq!(far, near);
    assert_eq!(sample.called.get(), 2);
}

fn local_and_remote_refuse_the_same_bad_calls_before_the_driver_body() {
    let rig = Rig::new("remote-call-refusals");
    let (host, sample) = loaded(&rig);
    let remote = rig.host();
    let far = cell::resolve(
        &remote.own(),
        ROOT,
        "/session/1/client/1/self/sample/value",
    )
    .unwrap();
    let near = cell::resolve(&host.own(), ROOT, "/self/sample/value").unwrap();
    let hash = declaration().hash();
    let invalid = vec![0];
    let valid = 5_u64.to_le_bytes().to_vec();
    let cases = [
        (Hash(0), 0, valid.clone(), Error::Unsupported),
        (hash, 99, valid.clone(), Error::Unsupported),
        (hash, 0, invalid, Error::Invalid),
        (hash, 1, valid, Error::Denied),
    ];
    for (ctx, rd) in [(&host.own(), near), (&remote.own(), far)] {
        let h = ctx.open(rd, Rights::READ).unwrap();
        for (api, method, input, error) in &cases {
            let reply = ctx.submit(Op::Call {
                h,
                api: *api,
                method: *method,
                input: input.clone(),
            });
            assert_eq!(reply, Reply::err(*error));
        }
        assert_eq!(ctx.submit(Op::Close { h }), Reply::ok(Out::Unit));
    }
    assert_eq!(sample.called.get(), 0);
}

fn doubled(input: &[u8]) -> Reply<Vec<u8>> {
    let raw = input.try_into().unwrap();
    Reply::ok((u64::from_le_bytes(raw) * 2).to_le_bytes().to_vec())
}

fn nested() -> Ty {
    Ty::Record(
        "proxy.Identities".into(),
        vec![
            Field { name: "opaque".into(), ty: Ty::U64 },
            Field { name: "target".into(), ty: Ty::Rd },
        ],
    )
}

fn invoke(
    ctx: &dyn Calls,
    rd: Rd,
    number: u16,
    bytes: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let decl = declaration();
    let method = decl.method(number).unwrap();
    ops::call(ctx, rd, decl.hash(), method, bytes)
}

fn returned(bytes: &[u8]) -> Rd {
    Rd(u64::from_le_bytes(bytes.try_into().unwrap()))
}

fn a_returned_anonymous_resource_is_readable_at_its_real_parent_body() {
    let rig = Rig::new("remote-call-result");
    let (_host, _sample) = loaded(&rig);
    let remote = rig.host();
    let ctx = remote.own();
    let node =
        cell::resolve(&ctx, ROOT, "/session/1/client/1/self/sample/value")
            .unwrap();
    let result = returned(&invoke(&ctx, node, 3, vec![]).unwrap());
    assert!(result.0 < reovim_client::LOCAL_BASE);
    assert_eq!(ops::parent(&ctx, result), Ok(node));
    assert_eq!(ops::info(&ctx, result).unwrap().name, None);
    assert_eq!(
        returned(
            &invoke(&ctx, node, 4, result.0.to_le_bytes().to_vec()).unwrap()
        ),
        result
    );
    assert_eq!(returned(&invoke(&ctx, node, 5, vec![]).unwrap()), ROOT);
    assert_eq!(ops::bytes(&ctx, result), Ok(b"answer".to_vec()));
}

fn nested_identity_fields() {
    let rig = Rig::new("remote-call-nested");
    let (_host, _sample) = loaded(&rig);
    let remote = rig.host();
    let ctx = remote.own();
    let node =
        cell::resolve(&ctx, ROOT, "/session/1/client/1/self/sample/value")
            .unwrap();
    let result = returned(&invoke(&ctx, node, 3, vec![]).unwrap());
    let mut input = reovim_client::SELF.0.to_le_bytes().to_vec();
    input.extend(result.0.to_le_bytes());
    assert_eq!(invoke(&ctx, node, 7, input.clone()), Ok(input));
    assert_eq!(invoke(&ctx, node, 6, vec![]), Err(Error::Invalid));
}

fn equal_local_ids_from_two_clients_get_distinct_server_identities_body() {
    let rig = Rig::new("remote-call-two-namespaces");
    let (first, first_sample) = loaded(&rig);
    let (second, second_sample) = loaded(&rig);
    let local = |host: &Host| {
        let ctx = host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/sample/value").unwrap();
        returned(&invoke(&ctx, rd, 3, vec![]).unwrap())
    };
    assert_eq!(local(&first), local(&second));
    let remote = rig.host();
    let ctx = remote.own();
    let at = |client: u64| {
        let path =
            format!("/session/{client}/client/{client}/self/sample/value");
        let rd = cell::resolve(&ctx, ROOT, &path).unwrap();
        returned(&invoke(&ctx, rd, 8, vec![]).unwrap())
    };
    let a = at(1);
    let b = at(2);
    assert_ne!(a, b);
    assert_eq!(first_sample.last.get(), second_sample.last.get());
    assert_eq!(ops::bytes(&ctx, a), Ok(b"answer".to_vec()));
    assert_eq!(ops::bytes(&ctx, b), Ok(b"answer".to_vec()));
}

#[test]
fn a_remote_discovers_the_declaration_and_calls_the_same_provider() {
    bounded(
        a_remote_discovers_the_declaration_and_calls_the_same_provider_body,
    );
}

#[test]
fn local_and_remote_refuse_the_same_bad_calls_before_the_driver() {
    bounded(local_and_remote_refuse_the_same_bad_calls_before_the_driver_body);
}

#[test]
fn a_returned_anonymous_resource_is_readable_at_its_real_parent() {
    bounded(a_returned_anonymous_resource_is_readable_at_its_real_parent_body);
}

#[test]
fn nested_typed_ids_translate_in_both_directions_without_changing_integers() {
    bounded(nested_identity_fields);
}

#[test]
fn equal_local_ids_from_two_clients_get_distinct_server_identities() {
    bounded(
        equal_local_ids_from_two_clients_get_distinct_server_identities_body,
    );
}

fn bounded(run: fn()) {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        run();
        send.send(()).unwrap();
    });
    receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("remote Client call did not finish");
}

#[test]
fn a_declared_absent_resource_keeps_its_shared_sentinel() {
    bounded(absent_resource_body);
}

fn absent_resource_body() {
    let rig = Rig::new("remote-call-absent-resource");
    let (host, _sample) = loaded(&rig);
    let local = cell::resolve(&host.own(), ROOT, "/self/sample/value").unwrap();
    let remote = rig.host();
    let ctx = remote.own();
    let far =
        cell::resolve(&ctx, ROOT, "/session/1/client/1/self/sample/value")
            .unwrap();
    let input = reovim_client_api::NONE.0.to_le_bytes().to_vec();
    assert!(host.own().open(Rd::NONE, Rights::READ).is_err());
    assert!(ctx.open(Rd::NONE, Rights::READ).is_err());
    assert_eq!(invoke(&host.own(), local, 4, input.clone()), Ok(input.clone()));
    assert_eq!(invoke(&ctx, far, 4, input.clone()), Ok(input));
}
