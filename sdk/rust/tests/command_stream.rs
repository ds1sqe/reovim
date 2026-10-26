//! Command streams reuse the granted-process observer's semantic values.
use reovim_kernel_interface::process::{Error, Read, Status, Stream};
use reovim_kernel_interface::{Rights, value};
use reovim_sdk::{Decode, Encode, Typed, command_stream, decode, encode};

fn round<T: core::fmt::Debug + PartialEq + Decode + Encode>(value: T) {
    assert_eq!(decode::<T>(&encode(&value)), Ok(value));
}

#[test]
fn process_values_keep_pending_eof_failure_and_nonzero_exit_distinct() {
    round(Read::Pending);
    round(Read::Eof);
    round(Read::Data(vec![0, 255, 10]));
    round(Stream::Out);
    round(Stream::Err);
    round(Status::Running);
    round(Status::Exited(0));
    round(Status::Exited(1));
    round(Status::Exited(2));
    round(Status::Signalled(15));
    for error in [
        Error::Denied,
        Error::Invalid,
        Error::NoSpace,
        Error::NotFound,
        Error::Io,
        Error::Unsupported,
        Error::Gone,
        Error::Cancelled,
        Error::TimedOut,
    ] {
        round(Status::Failed(error));
    }
}

#[test]
fn chunks_are_bounded_and_only_cancel_needs_write_authority() {
    let accepted = Read::Data(vec![b'x'; 65_536]);
    assert!(value::fits(&encode(&accepted), &Read::ty()));
    let refused = Read::Data(vec![b'x'; 65_537]);
    assert!(!value::fits(&encode(&refused), &Read::ty()));
    assert!(decode::<Read>(&[3]).is_err());
    assert!(decode::<Status>(&[4]).is_err());
    let decl = command_stream::decl();
    for method in &decl.methods {
        let wanted =
            if method.name == "cancel" { Rights::WRITE } else { Rights::READ };
        assert_eq!(method.right, wanted);
    }
    let read = decl.methods.iter().find(|m| m.name == "read").unwrap();
    assert_eq!(read.input, command_stream::Request::ty());
    assert_eq!(read.output, Read::ty());
    let wait = decl.methods.iter().find(|m| m.name == "wait").unwrap();
    assert_eq!(wait.output, Status::ty());
}
