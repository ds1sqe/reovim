use super::*;

#[test]
fn nested_host_calls_inherit_and_restore_the_callers_scope() {
    let scope = Scope::default();
    let outer = scope.enter(alloc::vec![("cwd".into(), "/outer".into())]);
    let empty = scope.enter(Vec::new());
    assert_eq!(scope.get("cwd").as_deref(), Some("/outer"));
    let inner = scope.enter(alloc::vec![("cwd".into(), String::new())]);
    assert_eq!(scope.get("cwd").as_deref(), Some(""));
    drop(inner);
    assert_eq!(scope.get("cwd").as_deref(), Some("/outer"));
    drop(empty);
    drop(outer);
    assert_eq!(scope.get("cwd"), None);
}
