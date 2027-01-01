//! `reovim server --sys NAME=VALUE`: the kernel command line, writing
//! `/sys/NAME` before the first Module loads. Through real processes.

mod common;

use std::io::{BufRead as _, BufReader};
use std::process::Stdio;

use common::{Server, place, serving};
use reovim_host::link;

#[test]
fn a_boot_parameter_is_set_before_the_first_module() {
    let sys = ["loglevel=debug", "limit/log_ring=256"];
    let server = Server::with("boot", &sys, false);
    // The level was already `debug` when the Modules loaded, so their
    // loading was traced; the ring was already 256, so it kept 256. Read
    // before anything else: at debug a run under `/bin` traces a couple
    // of dozen ops, and the ring keeps the boot for only a few of them.
    let said = server.out(&["dmesg", "-t"]);
    assert!(said.contains("load module=fs"), "{said}");
    assert!(said.lines().count() <= 256, "{said}");
    assert!(said.lines().any(|line| line.starts_with("op=")), "{said}");
    assert_eq!(server.out(&["cat", "/sys/loglevel"]), "debug");
    assert_eq!(server.out(&["cat", "/sys/limit/log_ring"]), "256");
}

#[test]
fn a_parameter_the_kernel_refuses_refuses_the_start() {
    let (dir, socket) = place("refused");
    let out = serving(&dir, &socket, &["limit/reentry=x"], false)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success(), "the server started anyway");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        "reovim: --sys limit/reentry=x: invalid"
    );
    // Nothing listens: the Kernel never reached its first Module.
    assert!(link::open(&socket).is_err());
    // A name that is no parameter is refused the same way.
    let out = serving(&dir, &socket, &["nothing=1"], false)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        "reovim: --sys nothing=1: invalid"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_server_leaves_the_socket_to_the_first() {
    // The second one is at `info`, so the level tells the two apart.
    let first = Server::with("taken", &["loglevel=debug"], false);
    let mut second = serving(&first.dir, &first.socket, &[], false)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let read =
        BufReader::new(second.stderr.take().unwrap()).read_line(&mut said);
    // One that took the socket says where it listens, and would stay.
    let refused = said.contains("a server answers there already");
    if !refused {
        second.kill().unwrap();
    }
    let ended = second.wait().unwrap();
    read.unwrap();
    assert!(refused, "{said}");
    assert_eq!(
        said,
        format!(
            "reovim: {}: a server answers there already, \
             `reovim tui --socket {}` attaches to it\n",
            first.socket, first.socket
        )
    );
    assert_eq!(ended.code(), Some(1));
    assert_eq!(first.out(&["cat", "/sys/loglevel"]), "debug");
}

#[test]
fn the_start_line_shows_the_control_characters_of_its_root() {
    let (dir, socket) = place("shown");
    let root = "r\x1b]2;T\x07";
    std::fs::create_dir(dir.join(root)).unwrap();
    let mut server = common::app(&dir)
        .current_dir(&dir)
        .args(["server", "--socket", &socket, "--root", root])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let read =
        BufReader::new(server.stderr.take().unwrap()).read_line(&mut said);
    server.kill().unwrap();
    server.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    read.unwrap();
    assert_eq!(said, format!("reovim server: {socket} root r^[]2;T^G\n"));
}
