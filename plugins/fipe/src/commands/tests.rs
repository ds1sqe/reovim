use fipe::embed::{Outcome, Reply, Request};
use fipe::value::Value;

#[test]
fn declarations_and_shadow_imports_check() {
    let mut declared = fipe::decl::Declarations::new();
    super::declarations(&mut declared).unwrap();
    let imports = super::imports(&declared);
    assert!(imports.contains("use cli.cd\n"));
    let mut session = fipe::session::Session::new(declared);
    let fipe::embed::Outcome::Done(report) = session.line(&imports) else {
        panic!("an import requested a file")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

#[test]
fn each_surface_imports_a_declared_log_before_the_prelude() {
    for surface in ["/self/term", "/self/colon"] {
        let mut declarations = fipe::decl::Declarations::new();
        super::declarations(&mut declarations).unwrap();
        declarations.module("cli", "pub log: (from: U64 = 0) -> U64").unwrap();
        let imports = super::imports(&declarations);
        assert!(imports.contains("use cli.log\n"), "{surface}");
        let mut session = super::session(declarations).unwrap();
        let Outcome::Done(report) = session.line("log 5") else {
            panic!("log requested a file")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let program = fipe::compile::compile(report.unit.as_ref().unwrap());
        let mut machine = fipe::vm::Machine::new(Some(1000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            environment,
        }) = machine.run(&program)
        else {
            panic!("log missed the host")
        };
        let tables = program.tables.borrow();
        let declaration = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "cli");
        assert_eq!(declaration.label, "log");
        assert_eq!(arguments, [Value::Int(5)]);
        assert_eq!(environment, alloc::vec![]);
        drop(tables);
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(99)))),
            Outcome::Done(Ok(Value::Int(99)))
        ));
    }
}
