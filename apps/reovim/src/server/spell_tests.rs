//! The linked Spell provider uses the existing owned execution path.

use super::*;
use reovim_kernel_interface::{Caller, Handle, Rd};
use reovim_sdk::{decode, encode};
use reovim_spell_api::{spell, spell_open};

const AFF: &[u8] = b"SET UTF-8\nTRY abcdefghijklmnopqrstuvwxyz\n\
    SFX G Y 1\nSFX G 0 ing .\n";
const DIC: &[u8] = b"2\nreceive\nplay/G\n";

#[path = "spell_tests/source_cleanup.rs"]
mod source_cleanup;

fn settled(
    kernel: &Kernel,
    caller: Caller,
    sequence: &mut u64,
    mut reply: Reply<Out>,
) -> Out {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let token = match reply {
            Reply::Ready(outcome) => return outcome.unwrap(),
            Reply::Pending(token) => token,
        };
        assert!(Instant::now() < end, "owned Spell did not settle");
        kernel.poll_workers(REMOTE_BATCH);
        *sequence += 1;
        reply = kernel.submit(caller, *sequence, Op::Ask { token });
        thread::yield_now();
    }
}

fn request(kernel: &Kernel, caller: Caller, sequence: &mut u64, op: Op) -> Out {
    *sequence += 1;
    let reply = kernel.submit(caller, *sequence, op);
    settled(kernel, caller, sequence, reply)
}

fn path(
    kernel: &Kernel,
    caller: Caller,
    sequence: &mut u64,
    parts: &[&str],
) -> Rd {
    let mut rd = ROOT;
    for name in parts {
        let Out::Rd(next) = request(
            kernel,
            caller,
            sequence,
            Op::Lookup { rd, name: (*name).into() },
        ) else {
            panic!("lookup {name}");
        };
        rd = next;
    }
    rd
}

fn opened(
    kernel: &Kernel,
    caller: Caller,
    sequence: &mut u64,
    rd: Rd,
    rights: Rights,
) -> Handle {
    let Out::Handle(h) =
        request(kernel, caller, sequence, Op::Open { rd, rights })
    else {
        panic!("open {rd:?}");
    };
    h
}

#[test]
fn real_spell_load_is_owned_pending_then_checks_the_affix() {
    let root = std::env::temp_dir()
        .join(format!("reovim-spell-owned-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("en.aff"), AFF).unwrap();
    std::fs::write(root.join("en.dic"), DIC).unwrap();
    let (kernel, _modules) = boot(root.to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let caller = kernel.caller_new();
    let mut seq = 0;
    let aff =
        path(&kernel, caller, &mut seq, &["module", "fs", "root", "en.aff"]);
    let dic =
        path(&kernel, caller, &mut seq, &["module", "fs", "root", "en.dic"]);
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
    assert!(matches!(&reply, Reply::Pending(_)), "{reply:?}");
    let other = kernel.caller_new();
    assert!(matches!(
        kernel.submit(other, 1, Op::Info { rd: ROOT }),
        Reply::Ready(Ok(Out::Info(_)))
    ));
    kernel.caller_end(other);
    let Out::Bytes(bytes) = settled(&kernel, caller, &mut seq, reply) else {
        panic!("load reply");
    };
    let language: Rd = decode(&bytes).unwrap();
    request(&kernel, caller, &mut seq, Op::Close { h });
    let check = opened(&kernel, caller, &mut seq, language, Rights::READ);
    let Out::Bytes(bytes) = request(
        &kernel,
        caller,
        &mut seq,
        Op::Call {
            h: check,
            api: spell::hash(),
            method: 0,
            input: encode(&String::from("playing")),
        },
    ) else {
        panic!("check reply");
    };
    assert_eq!(decode::<bool>(&bytes), Ok(true));
    request(&kernel, caller, &mut seq, Op::Close { h: check });
    kernel.caller_end(caller);
    let end = Instant::now() + Duration::from_secs(10);
    while kernel.workers_active() {
        assert!(Instant::now() < end, "Spell close did not settle");
        kernel.poll_workers(REMOTE_BATCH);
        thread::yield_now();
    }
    assert_eq!(kernel.unload("spell"), Ok(()));
    let end = Instant::now() + Duration::from_secs(10);
    while kernel.workers_active() {
        assert!(Instant::now() < end, "Spell owner did not stop");
        kernel.poll_workers(REMOTE_BATCH);
        thread::yield_now();
    }
    std::fs::remove_dir_all(root).unwrap();
}
