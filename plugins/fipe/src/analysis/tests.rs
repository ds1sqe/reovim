use super::*;
use reovim_kernel_interface::Rd;

fn input(text: &str) -> analysis::Input {
    analysis::Input {
        path: "/module/fs/root/main.fipe".into(),
        text: text.into(),
        options: String::new(),
        files: Vec::new(),
        previous: String::new(),
        previous_files: Vec::new(),
    }
}

fn interface() -> analysis::File {
    analysis::File {
        path: "/module/fs/root/interfaces/arithmetic.fipi".into(),
        source: Rd(42),
        version: 1,
        text: "pub inc: (x: U64) -> U64\n".into(),
    }
}

#[test]
fn core_type_error_has_a_local_byte_span_and_fix_clears_it() {
    let input = input("value = 1 + \"wrong\"\n");
    let output: analysis::Output =
        decode(&check(encode(&input)).unwrap()).unwrap();
    assert!(output.error.is_empty(), "{output:?}");
    let error = output.records.iter().find(|d| d.severity == 1).unwrap();
    let range = usize::try_from(error.from).unwrap()
        ..usize::try_from(error.to).unwrap();
    assert!(input.text.get(range).unwrap().contains("wrong"), "{error:?}");
    assert_eq!(error.code, [] as [String; 0]);
    let fixed = analyze(&super::tests::input("value = 1 + 2\n"));
    assert!(fixed.error.is_empty() && fixed.records.is_empty(), "{fixed:?}");
}

#[test]
fn selected_interface_is_declared_without_a_runtime_provider() {
    let mut input = input("use demo.math\nvalue = demo.math.inc 1\n");
    input.options = "demo.math /interfaces/arithmetic.fipi\n".into();
    let needed = analyze(&input);
    assert_eq!(needed.needed, ["/module/fs/root/interfaces/arithmetic.fipi"]);
    input.files.push(interface());
    let output = analyze(&input);
    assert!(output.accepted, "{output:?}");
    assert!(output.error.is_empty() && output.records.is_empty(), "{output:?}");
    input.text = "use demo.math\nvalue = demo.math.inc \"wrong\"\n".into();
    let error = analyze(&input);
    assert!(
        error.records.iter().any(|record| record.severity == 1),
        "{error:?}"
    );
}

#[test]
fn invalid_interface_update_keeps_the_last_accepted_declarations() {
    let mut input = input("use demo.math\nvalue = demo.math.inc 1\n");
    input.options = "demo.math /interfaces/arithmetic.fipi\n".into();
    input.previous.clone_from(&input.options);
    input.previous_files.push(interface());
    let mut broken = interface();
    broken.text = "pub inc: ->\n".into();
    broken.version += 1;
    input.files.push(broken);
    let output = analyze(&input);
    assert!(!output.accepted);
    assert!(output.error.is_empty(), "{output:?}");
    assert!(
        output
            .records
            .iter()
            .any(|record| record.message.contains("last accepted"))
    );
    assert!(
        output
            .records
            .iter()
            .all(|record| record.from == 0
                && record.message.contains("interface"))
    );
}
