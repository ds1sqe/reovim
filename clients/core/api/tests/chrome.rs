//! Chrome contracts from a consumer with no concrete Plugin dependency.

use core::fmt::Debug;

use reovim_client_api::NONE;
use reovim_client_api::chrome::{
    messages, minibuffer, notification, prompt, regions,
};
use reovim_kernel_interface::{Decl, Rd, Rights, Ty};
use reovim_sdk::{Decode, Encode, Typed, decode, encode};

fn round_trip<T: Debug + Decode + Encode + PartialEq>(value: &T) {
    let decoded: T = decode(&encode(value)).expect("one value");
    assert_eq!(&decoded, value);
}

#[test]
fn context_keeps_sources_distinct_from_values() {
    let context = regions::Context {
        mode: Rd(20),
        pending: Rd(21),
        recording: NONE,
        search: Rd(22),
        keymap: Rd(24),
        options: Rd(25),
        folds: Rd(26),
    };
    round_trip(&context);
    assert_eq!(decode::<Rd>(&encode(&NONE)), Ok(NONE));
    round_trip(&regions::Attachment {
        role: "statusline".into(),
        view: Rd(23),
    });
}

#[test]
fn prompt_keeps_owner_label_and_initial_line() {
    round_trip(&minibuffer::Open {
        owner: Rd(24),
        prompt: ":".into(),
        history: "command".into(),
        text: "'<,'>s/old/new/".into(),
    });
    round_trip(&minibuffer::Open {
        owner: Rd(24),
        prompt: "/".into(),
        history: "search".into(),
        text: "한글".into(),
    });
}

#[test]
fn messages_preserve_severity_sequence_and_repeated_text() {
    let first =
        messages::Message { seq: 40, level: 4, text: "missing parser".into() };
    let second = messages::Message { seq: 42, ..first.clone() };
    round_trip(&first);
    round_trip(&second);
    assert!(second.seq > first.seq + 1, "a trimmed gap stays visible");
    assert_eq!(first.text, second.text, "text does not identify an entry");
    let decl = messages::decl();
    assert!(decl.methods.is_empty(), "messages are read, never called");
    assert_eq!(
        decl.records,
        vec![("Message".into(), fields(messages::Message::ty()))]
    );
}

fn fields(ty: Ty) -> Vec<reovim_kernel_interface::Field> {
    let Ty::Record(_, fields) = ty else { panic!("a declared record") };
    fields
}

fn method(decl: &Decl, name: &str, number: u16, input: &Ty, output: &Ty) {
    let method = decl.methods.iter().find(|method| method.name == name);
    let method = method.expect("the declared operation");
    assert_eq!(method.number, number);
    assert_eq!(&method.input, input);
    assert_eq!(&method.output, output);
    assert_eq!(method.right, Rights::WRITE);
}

#[test]
fn attachments_and_focus_use_resource_identity() {
    let decl = regions::decl();
    assert_eq!(decl.ver, 3);
    method(&decl, "attach", 0, &regions::Attachment::ty(), &Ty::Rd);
    method(&decl, "focus", 1, &Ty::Rd, &Ty::Unit);
    method(
        &decl,
        "route",
        2,
        &reovim_client_api::resolver::Input::ty(),
        &Ty::Bool,
    );
    let context = fields(regions::Context::ty());
    for name in
        ["mode", "pending", "recording", "search", "keymap", "options", "folds"]
    {
        let field = context.iter().find(|field| field.name == name).unwrap();
        assert_eq!(field.ty, Ty::Rd);
    }
}

#[test]
fn minibuffer_and_callbacks_share_the_command_line_bound() {
    method(&minibuffer::decl(), "open", 0, &minibuffer::Open::ty(), &Ty::Unit);
    let decl = prompt::decl();
    method(&decl, "changed", 0, &Ty::Utf8(4096), &Ty::Unit);
    method(&decl, "submit", 1, &Ty::Utf8(4096), &Ty::Unit);
    method(&decl, "cancel", 2, &Ty::Unit, &Ty::Unit);
    let complete = decl.methods.iter().find(|m| m.name == "complete");
    let complete = complete.expect("owner supplies completion");
    assert_eq!(complete.number, 3);
    assert_eq!(complete.input, Ty::Utf8(4096));
    assert_eq!(complete.output, prompt::Completion::ty());
    assert_eq!(complete.right, Rights::READ);
    round_trip(&prompt::Completion {
        text: "set i".into(),
        from: 4,
        candidates: vec!["ignorecase".into(), "incsearch".into()],
        form: String::new(),
    });
}

#[test]
fn committed_renderings_match() {
    assert_eq!(
        include_str!("../client.notification.fipe"),
        notification::text("client")
    );
    assert_eq!(include_str!("../client.regions.fipe"), regions::text("client"));
    assert_eq!(
        include_str!("../client.minibuffer.fipe"),
        minibuffer::text("client"),
    );
    assert_eq!(include_str!("../client.prompt.fipe"), prompt::text("client"));
    assert_eq!(
        include_str!("../client.messages.fipe"),
        messages::text("client"),
    );
}

#[test]
fn notification_deadline_uses_host_nanoseconds_and_read_rights() {
    let decl = notification::decl();
    let method = &decl.methods[0];
    assert_eq!(method.name, "deadline");
    assert_eq!(method.number, 0);
    assert_eq!(method.input, Ty::Unit);
    assert_eq!(method.output, Ty::U64);
    assert_eq!(method.right, Rights::READ);
}
