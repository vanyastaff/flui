//! What `flui_driver::process_tree` ends, and what it lets go.

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};

use flui_driver::process_tree;
use rustix::process::{Pid, Signal, getpgid, kill_process};

use super::launch::{assert_ends, is_alive};

/// The process that ends a tree with its owner can itself be killed, by a system short of memory or
/// a `pkill`: a tree that is ended is still ended whole.
#[test]
fn a_tree_without_its_keeper_ends_with_what_it_started() {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "sleep 600 & echo $!; wait"])
        .stdout(Stdio::piped());
    let (mut child, tree) = process_tree::spawn(&mut command).expect("the shell starts");
    let mut started = String::new();
    BufReader::new(child.stdout.take().expect("its output is piped"))
        .read_line(&mut started)
        .expect("it says what it started");
    let started = started.trim();

    let keeper = getpgid(Some(Pid::from_child(&child))).expect("the shell is in a group");
    kill_process(keeper, Signal::KILL).expect("the keeper is killed");
    assert_ends(&keeper.as_raw_nonzero().to_string());
    assert!(is_alive(started), "the keeper alone was killed");

    tree.end(&mut child);
    assert_ends(started);
}
