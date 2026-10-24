use fipe::embed::{Outcome, Reply, Request};
use fipe::value::Value;

#[test]
fn declarations_and_shadow_imports_check() {
    let mut declared = fipe::decl::Declarations::new();
    super::declarations(&mut declared).unwrap();
    let imports = super::imports(&declared, "/self/term");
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
        let imports = super::imports(&declarations, surface);
        assert!(imports.contains("use sysutils.log\n"), "{surface}");
        let mut session = super::session(declarations, surface).unwrap();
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
        assert_eq!(tables.namespaces[declaration.namespace], "sysutils");
        assert_eq!(declaration.label, "log");
        assert_eq!(arguments, [Value::Int(5)]);
        assert_eq!(environment, alloc::vec![]);
        drop(tables);
        assert!(matches!(
            machine
                .reply(&program, Reply::Value(Ok(Value::seq(alloc::vec![])))),
            Outcome::Done(Ok(Value::Seq(_)))
        ));
    }
}

#[test]
fn vim_names_are_imported_and_listed_only_at_the_vim_surface() {
    let mut declared = fipe::decl::Declarations::new();
    super::declarations(&mut declared).unwrap();
    for surface in ["/self/term", "/self/cli", "/self/vim"] {
        let imports = super::imports(&declared, surface);
        assert_eq!(imports.contains("use vim.write\n"), surface == "/self/vim");
        let commands = super::metadata(&declared, surface);
        assert_eq!(
            commands.iter().any(|command| command.name == "write"),
            surface == "/self/vim"
        );
        assert!(imports.contains("use cli.cd\n"));
        assert!(commands.iter().any(|command| command.name == "cd"));
    }
}

#[test]
fn notebook_commands_are_imported_documented_and_completed_at_vim() {
    let mut declared = fipe::decl::Declarations::new();
    super::declarations(&mut declared).unwrap();
    let imports = super::imports(&declared, "/self/vim");
    let commands = super::metadata(&declared, "/self/vim");
    for name in ["FipeRun", "FipeRunNext", "FipeRunAll", "FipeRestart"] {
        assert!(imports.contains(&alloc::format!("use notebook.{name}\n")));
        let command = commands.iter().find(|c| c.name == name).unwrap();
        assert_eq!(command.form, name);
        assert_ne!(command.doc, "");
    }
    assert!(super::session(declared, "/self/vim").is_ok());
}
