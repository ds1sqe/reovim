use std::path::Path;
use std::process::Command;

pub fn process_exit(path: &Path) {
    let root = super::root();
    let binary = path.with_file_name("syntax-exit");
    let status = Command::new("cc")
        .args(["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-pthread"])
        .args(["-Wall", "-Wextra", "-Werror"])
        .arg("-I")
        .arg(root.join("kernel/abi/include"))
        .arg("-I")
        .arg(root.join("modules/syntax/vendor/tree-sitter/include"))
        .arg(root.join("modules/syntax/tests/exit.c"))
        .arg(path)
        .arg("-ldl")
        .arg("-o")
        .arg(&binary)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(Command::new(&binary).status().unwrap().success());
    std::fs::remove_file(binary).unwrap();
}
