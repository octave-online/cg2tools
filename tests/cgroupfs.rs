// Copyright 2026 Octave Online LLC
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//    http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! These tests need a delegated cgroup, so they're ignored unless `--cfg cg2tools_delegate` is set.
//! First build them, which prints the path of the test program:
//!
//! RUSTFLAGS="--cfg cg2tools_delegate" cargo test --locked --test cgroupfs --no-run
//!
//! Then run that program in a temporary systemd unit:
//!
//! systemd-run --user --wait --pipe --collect -p Delegate=yes \
//!   -p MemoryMax=1536M -p MemorySwapMax=0 -p TasksMax=400 \
//!   --working-directory="$PWD" target/debug/deps/cgroupfs-<HASH>
//!
//! The limits protect the machine, since one test runs a command out of memory on purpose.

#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

const ESRCH: i32 = 3;

fn root() -> &'static PathBuf {
	static ROOT: OnceLock<PathBuf> = OnceLock::new();
	ROOT.get_or_init(|| {
		let me = fs::read_to_string("/proc/self/cgroup").unwrap();
		let path = me.trim().strip_prefix("0::").expect("cgroups v2 is required");
		let root = PathBuf::from(format!("/sys/fs/cgroup{path}"));
		let runner = root.join("runner");
		fs::create_dir(&runner).unwrap_or_else(|e| {
			panic!("cannot create {runner:?}: {e}. Run these tests in a delegated unit, see the module comment")
		});
		evacuate(&root, &runner);
		// Do this before any test runs. While one process enables a controller, the kernel already lists it for
		// sibling groups that don't have its files yet, and `cg2util restrict --auto` fails if it runs in that gap.
		fs::write(root.join("cgroup.subtree_control"), "+cpu +memory +pids").unwrap();
		root
	})
}

/// Moves every process out of `root` into `runner`, so that `root` can enable controllers for its children.
fn evacuate(root: &Path, runner: &Path) {
	for _ in 0..10 {
		let procs = fs::read_to_string(root.join("cgroup.procs")).unwrap();
		if procs.is_empty() {
			return;
		}
		for pid in procs.lines() {
			match fs::write(runner.join("cgroup.procs"), pid) {
				Ok(()) => (),
				Err(e) if e.raw_os_error() == Some(ESRCH) => (),
				Err(e) => panic!("cannot move process {pid} out of {root:?}: {e}"),
			}
		}
	}
	panic!("processes keep appearing in {root:?}");
}

fn cg2util(args: &[&str]) -> Output {
	root();
	Command::new(env!("CARGO_BIN_EXE_cg2util")).args(args).output().unwrap()
}

fn util(args: &[&str]) {
	let out = cg2util(args);
	assert!(out.status.success(), "cg2util {args:?}: {}", err(&out));
}

/// Checks that a tool failed with `code` and printed exactly one error line on stderr.
fn assert_error_line(o: &Output, tool: &str, code: i32) {
	let stderr = err(o);
	assert_eq!(o.status.code(), Some(code), "{stderr}");
	assert_eq!(stderr.lines().count(), 1, "{stderr}");
	assert!(stderr.starts_with(&format!("{tool}: ")), "{stderr}");
}

fn spawn_exec(args: &[&str]) -> Child {
	root();
	Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.args(args)
		.stdout(Stdio::piped())
		.spawn()
		.unwrap()
}

fn exec(args: &[&str]) -> Output {
	root();
	let o = Command::new(env!("CARGO_BIN_EXE_cg2exec")).args(args).output().unwrap();
	// Printed from here, it shows up only if the test fails.
	eprint!("{}", err(&o));
	o
}

fn read(path: &str) -> String {
	fs::read_to_string(root().join(path)).unwrap().trim().to_string()
}

/// The path that `/proc/self/cgroup` shows for a group under the test root.
fn proc_path(group: &str) -> String {
	format!(
		"0::/{}/{group}",
		root().strip_prefix("/sys/fs/cgroup").unwrap().display()
	)
}

/// A file that the command under test creates if it runs. Removed first so that a leftover can't pass the test.
fn marker(name: &str) -> PathBuf {
	let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
	fs::remove_file(&path).ok();
	path
}

fn out(o: &Output) -> String {
	String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn err(o: &Output) -> String {
	String::from_utf8_lossy(&o.stderr).to_string()
}

fn wait_for(cond: impl Fn() -> bool) {
	for _ in 0..500 {
		if cond() {
			return;
		}
		thread::sleep(Duration::from_millis(10));
	}
	panic!("timed out");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_sets_limits_and_places_command() {
	util(&["create", "../t1"]);
	assert_eq!(read("t1/cgroup.subtree_control"), "");
	util(&[
		"restrict",
		"--auto",
		"../t1/child",
		"cpu.max=50000",
		"memory.max=64M",
		"pids.max=20",
	]);
	assert_eq!(read("t1/cgroup.subtree_control"), "cpu memory pids");
	assert_eq!(read("t1/child/cpu.max"), "50000 100000");
	assert_eq!(read("t1/child/memory.max"), "67108864");
	assert_eq!(read("t1/child/pids.max"), "20");
	assert_eq!(
		out(&exec(&["../t1/child", "cat", "/proc/self/cgroup"])),
		proc_path("t1/child")
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn arguments_pass_through_unchanged() {
	util(&["create", "../t2"]);
	assert_eq!(out(&exec(&["../t2", "echo", "--", "x"])), "-- x");
	assert_eq!(out(&exec(&["--", "../t2", "echo", "x"])), "x");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn missing_group_does_not_run_command() {
	let marker = marker("t3");
	let o = exec(&["../t3-missing", "touch", marker.to_str().unwrap()]);
	assert_error_line(&o, "cg2exec", 125);
	assert!(err(&o).contains("t3-missing does not exist"));
	assert_eq!(out(&o), "");
	assert!(!marker.exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn rejected_move_does_not_run_command() {
	util(&["restrict", "--auto", "../busy/child", "memory.max=64M"]);
	assert!(read("busy/cgroup.subtree_control").contains("memory"));
	let marker = marker("t4");
	let o = exec(&["../busy", "touch", marker.to_str().unwrap()]);
	assert_error_line(&o, "cg2exec", 125);
	assert!(err(&o).contains("Device or resource busy"));
	assert_eq!(out(&o), "");
	assert!(!marker.exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn command_runs_with_pids_max_1() {
	util(&["restrict", "--auto", "../t5", "pids.max=1"]);
	assert_eq!(out(&exec(&["../t5", "echo", "ran"])), "ran");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn group_holds_only_the_command() {
	util(&["create", "../t6"]);
	let procs = root().join("t6/cgroup.procs");
	let child = spawn_exec(&["../t6", "cat", procs.to_str().unwrap()]);
	let pid = child.id();
	let o = child.wait_with_output().unwrap();
	assert_eq!(out(&o), pid.to_string());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn oom_kill_is_signal_9() {
	util(&["restrict", "--auto", "../t7", "memory.max=30M", "memory.swap.max=0"]);
	assert_eq!(read("t7/memory.max"), "31457280");
	assert_eq!(read("t7/memory.swap.max"), "0");
	let o = exec(&["../t7", "dd", "if=/dev/zero", "of=/dev/null", "bs=200M", "count=1"]);
	assert_eq!(o.status.signal(), Some(9), "{:?}", o.status);
	assert!(read("t7/memory.events").lines().any(|line| line == "oom_kill 1"));
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn sigterm_reaches_command() {
	util(&["create", "../t8"]);
	let procs = root().join("t8/cgroup.procs");
	let mut child = spawn_exec(&["../t8", "sleep", "60"]);
	let pid = child.id();
	wait_for(|| {
		let in_group = fs::read_to_string(&procs)
			.unwrap()
			.lines()
			.any(|line| line == pid.to_string());
		let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
		in_group && comm.trim() == "sleep"
	});
	assert!(Command::new("kill")
		.args(["-TERM", &pid.to_string()])
		.status()
		.unwrap()
		.success());
	assert_eq!(child.wait().unwrap().signal(), Some(15));
	assert!(fs::read_to_string(&procs).unwrap().trim().is_empty());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn classify_into_missing_group_fails() {
	let pid = std::process::id().to_string();
	let o = cg2util(&["classify", "../e1-missing", pid.as_str()]);
	assert_error_line(&o, "cg2util", 1);
	assert!(err(&o).contains("e1-missing does not exist"));
	assert!(!root().join("e1-missing").exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn control_prints_only_the_result_to_stdout() {
	let o = cg2util(&["control", "--auto", "../e6"]);
	assert!(o.status.success(), "{}", err(&o));
	assert_eq!(out(&o).lines().count(), 1, "{}", out(&o));
	assert!(out(&o).starts_with("Controllers enabled in "));
	assert!(err(&o).starts_with("Notice: Created control group "));
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn control_write_failure_is_an_error() {
	let o = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.args(["control", "."])
		.stdout(fs::OpenOptions::new().write(true).open("/dev/full").unwrap())
		.output()
		.unwrap();
	assert_error_line(&o, "cg2util", 1);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_survives_unwritable_stderr() {
	root();
	let status = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.args(["restrict", "--auto", "../e9/child", "memory.max=64M"])
		.stderr(fs::OpenOptions::new().write(true).open("/dev/full").unwrap())
		.status()
		.unwrap();
	assert_eq!(status.code(), Some(0));
	assert_eq!(read("e9/child/memory.max"), "67108864");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn concurrent_create_reports_one_creation() {
	root();
	for i in 0..60 {
		let name = format!("../race{i}");
		let children: Vec<Child> = (0..8)
			.map(|_| {
				Command::new(env!("CARGO_BIN_EXE_cg2util"))
					.args(["create", &name])
					.stderr(Stdio::piped())
					.spawn()
					.unwrap()
			})
			.collect();
		let created = children
			.into_iter()
			.map(|c| c.wait_with_output().unwrap())
			.filter(|o| err(o).contains("Notice: Created control group"))
			.count();
		assert_eq!(created, 1, "race{i}");
	}
}
