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

use cg2tools::CGroupFs;
use std::fs;
use std::os::unix::fs::MetadataExt;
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
use std::time::Instant;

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
		// sibling groups that don't have its files yet, so a test that uses such a file without `--auto` could fail in that gap.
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

/// Checks the exit code, and that the last line of stderr is `tool: message`.
fn assert_failure(o: &Output, tool: &str, code: i32, message: &str) {
	let stderr = err(o);
	assert_eq!(o.status.code(), Some(code), "{stderr}");
	let expected = format!("{tool}: {message}");
	assert_eq!(stderr.lines().last(), Some(expected.as_str()), "{stderr}");
}

/// Runs the command that cg2util suggests at the end of its error, with <PID> replaced, through sh. The cg2util built for the tests comes first in PATH.
fn run_suggested_command(o: &Output, pid: &str) -> Output {
	let line = err(o).lines().last().unwrap().to_string();
	let start = line.find('`').unwrap() + 1;
	let end = line.rfind('`').unwrap();
	let command = line[start..end].replace("<PID>", pid);
	let bin_dir = Path::new(env!("CARGO_BIN_EXE_cg2util")).parent().unwrap();
	let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap_or_default());
	Command::new("sh")
		.arg("-c")
		.arg(&command)
		.env("PATH", path)
		.output()
		.unwrap()
}

/// The path that a tool shows for a group that the test named as `../NAME`. The tools resolve `..` by name, so `runner` doesn't appear.
fn group_path(name: &str) -> String {
	format!("/{}/{name}", root().strip_prefix("/sys/fs/cgroup").unwrap().display())
}

/// The user ID that owns `/proc/PID`, which is the user the process runs as.
fn owner(pid: &str) -> u32 {
	fs::metadata(format!("/proc/{pid}")).unwrap().uid()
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
	assert_failure(
		&o,
		"cg2exec",
		125,
		&format!(
			"control group {} can't hold processes because it enables controllers for its child groups; use a child group instead",
			group_path("busy")
		),
	);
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

struct Kill(Child);

impl Drop for Kill {
	fn drop(&mut self) {
		let _ = self.0.kill();
		let _ = self.0.wait();
	}
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn enable_controller_waits_until_its_files_exist() {
	util(&["control", "--auto", "../auto-race", "+memory"]);
	fs::write(root().join("auto-race/cgroup.subtree_control"), "+memory").unwrap();
	let cgroupfs = CGroupFs::default();
	let mut missing = 0;
	for i in 0..200 {
		let parent = format!("../auto-race/q{i}");
		let child = format!("{parent}/c");
		util(&["create", parent.as_str()]);
		util(&["create", child.as_str()]);
		let parent_file = root().join(format!("auto-race/q{i}/cgroup.subtree_control"));
		let writer = thread::spawn(move || fs::write(parent_file, "+memory").unwrap());
		let listed = root().join(format!("auto-race/q{i}/c/cgroup.controllers"));
		let start = Instant::now();
		while !fs::read_to_string(&listed)
			.unwrap_or_default()
			.split_whitespace()
			.any(|c| c == "memory")
		{
			assert!(
				start.elapsed() < Duration::from_secs(10),
				"memory is never listed in {listed:?}"
			);
		}
		cgroupfs
			.cgroup_for_path(group_path(&format!("auto-race/q{i}/c")))
			.as_borrowed()
			.enable_controller("memory")
			.unwrap();
		if !root().join(format!("auto-race/q{i}/c/memory.max")).exists() {
			missing += 1;
		}
		writer.join().unwrap();
	}
	assert_eq!(missing, 0, "memory.max was missing in {missing} of 200 tries");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn classify_nonexistent_pid_fails() {
	util(&["create", "../e2"]);
	let o = cg2util(&["classify", "../e2", "4194304"]);
	assert_error_line(&o, "cg2util", 1);
	assert_eq!(err(&o), "cg2util: process 4194304 does not exist\n");
	assert_eq!(read("e2/cgroup.procs"), "");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_refuses_group_with_processes() {
	util(&["create", "../e3"]);
	let sleeper = Kill(Command::new("sleep").arg("60").spawn().unwrap());
	let pid = sleeper.0.id().to_string();
	util(&["classify", "../e3", pid.as_str()]);
	let o = cg2util(&["restrict", "--auto", "../e3/child", "memory.max=64M"]);
	let main = format!("{}/main", group_path("e3"));
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"control group {} contains processes, so it can't enable controller memory for its child groups; move them to a child group first, for example with `cg2util classify --auto {main} <PID>`",
			group_path("e3")
		),
	);
	assert_eq!(read("e3/cgroup.subtree_control"), "");
	let fixed = run_suggested_command(&o, &pid);
	assert!(fixed.status.success(), "{}", err(&fixed));
	assert_eq!(read("e3/main/cgroup.procs"), pid);
	util(&["restrict", "--auto", "../e3/child", "memory.max=64M"]);
	assert_eq!(read("e3/child/memory.max"), "67108864");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn suggested_command_works_for_name_with_space_and_backslash() {
	let name = r"sp ace\x2db";
	let parent = format!("../{name}");
	let child = format!("{parent}/child");
	util(&["create", parent.as_str()]);
	let sleeper = Kill(Command::new("sleep").arg("60").spawn().unwrap());
	let pid = sleeper.0.id().to_string();
	util(&["classify", parent.as_str(), pid.as_str()]);
	let mount = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cg2 mount {}", std::process::id()));
	std::os::unix::fs::symlink("/sys/fs/cgroup", &mount).unwrap();
	let mount_str = mount.to_str().unwrap();
	let mount_arg = format!("--cgroupfs-mount-point={mount_str}");
	let o = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.args([
			mount_arg.as_str(),
			"restrict",
			"--auto",
			child.as_str(),
			"memory.max=64M",
		])
		.output()
		.unwrap();
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"control group {g} contains processes, so it can't enable controller memory for its child groups; move them to a child group first, for example with `cg2util --cgroupfs-mount-point='{mount_str}' classify --auto '{g}/main' <PID>`",
			g = group_path(name),
		),
	);
	let fixed = run_suggested_command(&o, &pid);
	let retry = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.args([
			mount_arg.as_str(),
			"restrict",
			"--auto",
			child.as_str(),
			"memory.max=64M",
		])
		.output()
		.unwrap();
	fs::remove_file(&mount).unwrap();
	assert!(fixed.status.success(), "{}", err(&fixed));
	assert_eq!(read(&format!("{name}/main/cgroup.procs")), pid);
	assert!(retry.status.success(), "{}", err(&retry));
	assert_eq!(read(&format!("{name}/child/memory.max")), "67108864");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_file_must_exist() {
	util(&["create", "../e4"]);
	let o = cg2util(&["restrict", "../e4", "memory.bogus=1"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"restriction memory.bogus doesn't exist in control group {}; check its name, and that its controller is enabled there",
			group_path("e4")
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_of_disabled_controller_is_unknown() {
	util(&["create", "../e10"]);
	let o = cg2util(&["restrict", "../e10", "io.weight=100"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"restriction io.weight doesn't exist in control group {}; check its name, and that its controller is enabled there",
			group_path("e10")
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_value_that_is_not_a_number_is_invalid() {
	let o = cg2util(&["restrict", "--auto", "../e11", "memory.max=banana"]);
	assert_failure(&o, "cg2util", 1, r#"invalid value "banana" for restriction memory.max"#);
	assert_eq!(read("e11/memory.max"), "max");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_value_out_of_range_is_invalid() {
	let o = cg2util(&["restrict", "--auto", "../e12", "cpu.weight=0"]);
	assert_failure(&o, "cg2util", 1, r#"invalid value "0" for restriction cpu.weight"#);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_of_read_only_file_is_read_only() {
	util(&["create", "../e13"]);
	let o = cg2util(&["restrict", "../e13", "memory.current=1"]);
	assert_failure(&o, "cg2util", 1, "restriction memory.current is read-only");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn empty_restriction_value_is_written_with_a_warning() {
	util(&["restrict", "--auto", "../g31", "memory.high=64M"]);
	let o = cg2util(&["restrict", "../g31", "memory.high="]);
	assert!(o.status.success(), "{}", err(&o));
	assert_eq!(read("g31/memory.high"), "0");
	let lines: Vec<String> = err(&o).lines().map(String::from).collect();
	assert_eq!(lines.len(), 2, "{lines:?}");
	assert_eq!(
		lines[0],
		"Warning: The value for restriction memory.high is empty. Depending on the restriction, the kernel can take this as 0, clear the setting, or refuse it"
	);
	assert!(lines[1].starts_with("Notice: Restriction memory.high=\"\" set in control group "));
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn empty_restriction_value_is_refused_by_the_kernel() {
	util(&["restrict", "--auto", "../g32", "pids.max=50"]);
	let o = cg2util(&["restrict", "../g32", "pids.max="]);
	assert_failure(&o, "cg2util", 1, r#"invalid value "" for restriction pids.max"#);
	assert_eq!(read("g32/pids.max"), "50");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_with_capital_letters_is_unavailable() {
	util(&["create", "../g22"]);
	let o = cg2util(&["restrict", "../g22", "hugetlb.2MB.max=0"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"restriction hugetlb.2MB.max doesn't exist in control group {}; check its name, and that its controller is enabled there",
			group_path("g22")
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_named_with_only_dots_is_refused() {
	util(&["create", "../g30"]);
	let o = cg2util(&["restrict", "../g30", "..=1"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		"restriction .. is not of the form CONTROLLER.RESTRICTION",
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_sets_a_cgroup_file_without_enabling_a_controller() {
	let o = cg2util(&["restrict", "--auto", "../g23/child", "cgroup.max.depth=3"]);
	assert!(o.status.success(), "{}", err(&o));
	assert_eq!(read("g23/child/cgroup.max.depth"), "3");
	let stderr = err(&o);
	assert_eq!(stderr.lines().count(), 2, "{stderr}");
	assert!(
		stderr
			.lines()
			.next()
			.unwrap()
			.starts_with("Notice: Created control group "),
		"{stderr}"
	);
	assert!(
		stderr
			.lines()
			.last()
			.unwrap()
			.starts_with("Notice: Restriction cgroup.max.depth=\"3\" set in control group "),
		"{stderr}"
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_enables_memory_below_a_fresh_parent() {
	let o = cg2util(&["restrict", "--auto", "../g24/child", "memory.max=64M"]);
	assert!(o.status.success(), "{}", err(&o));
	assert_eq!(read("g24/child/memory.max"), "67108864");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn move_outside_delegation_is_permission_denied() {
	if owner("self") == 0 || owner("1") == owner("self") {
		return;
	}
	util(&["create", "../e14"]);
	let o = cg2util(&["classify", "../e14", "1"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"permission denied when moving process 1 into control group {}; this needs write access to cgroup.procs in the closest common ancestor of its old and new groups",
			group_path("e14")
		),
	);
	assert_eq!(read("e14/cgroup.procs"), "");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn create_outside_delegation_is_permission_denied() {
	if owner("self") == 0 {
		return;
	}
	let o = cg2util(&["create", "/nope-9c/x"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		"permission denied when creating control group nope-9c in control group /",
	);
	assert!(!Path::new("/sys/fs/cgroup/nope-9c").exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn group_under_a_file_is_unexpected_error() {
	util(&["create", "../e16"]);
	let o = cg2util(&["create", "../e16/cgroup.procs/x"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"unexpected error when looking up control group x in control group {}: Not a directory (os error 20)",
			group_path("e16/cgroup.procs")
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn unknown_controller_fails() {
	util(&["create", "../e7"]);
	let o = cg2util(&["control", "../e7", "+bogus"]);
	assert_error_line(&o, "cg2util", 1);
	assert_eq!(
		err(&o),
		"cg2util: controller bogus is not available; check its name, and that the kernel or container provides it\n"
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn invalid_group_type_is_explained() {
	util(&["create", "../e8/threaded"]);
	util(&["create", "../e8/invalid"]);
	fs::write(root().join("e8/threaded/cgroup.type"), "threaded").unwrap();
	assert_eq!(read("e8/invalid/cgroup.type"), "domain invalid");
	let o = exec(&["../e8/invalid", "echo", "ran"]);
	assert_failure(
		&o,
		"cg2exec",
		125,
		&format!(
			"the type of control group {} doesn't allow writing cgroup.procs; see its cgroup.type",
			group_path("e8/invalid")
		),
	);
	assert_eq!(out(&o), "");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn cg2exec_refuses_root_group_for_ordinary_user() {
	if owner("self") == 0 {
		return;
	}
	let o = exec(&["/", "echo", "ran"]);
	assert_failure(
		&o,
		"cg2exec",
		125,
		"permission denied when writing cgroup.procs in control group /",
	);
	assert_eq!(out(&o), "");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_of_ancestor_is_permission_denied() {
	if owner("self") == 0 {
		return;
	}
	let me = owner("self");
	let ancestor = root()
		.ancestors()
		.skip(1)
		.find(|dir| fs::metadata(dir.join("memory.max")).is_ok_and(|m| m.uid() != me));
	let Some(ancestor) = ancestor else {
		return;
	};
	let group = format!("/{}", ancestor.strip_prefix("/sys/fs/cgroup").unwrap().display());
	let o = cg2util(&["restrict", &group, "memory.max=max"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"permission denied when writing memory.max in control group {group}; if the group is delegated to you, its limits still belong to its parent, so set them on a child group instead"
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn group_limit_is_explained() {
	util(&["create", "../e22"]);
	fs::write(root().join("e22/cgroup.max.descendants"), "0").unwrap();
	let o = cg2util(&["create", "../e22/child"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"can't create control group child in control group {}, because cgroup.max.descendants or cgroup.max.depth is reached there or in a parent group",
			group_path("e22")
		),
	);
	assert!(!root().join("e22/child").exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn threaded_domain_cannot_enable_children_controllers() {
	util(&["create", "../e21"]);
	util(&["create", "../e21/sub"]);
	fs::write(root().join("e21/sub/cgroup.type"), "threaded").unwrap();
	assert_eq!(read("e21/cgroup.type"), "domain threaded");
	let o = cg2util(&["restrict", "--auto", "../e21/child", "memory.max=64M"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!(
			"the type of control group {} doesn't allow enabling controller memory; see its cgroup.type",
			group_path("e21")
		),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn enable_without_permission_is_denied() {
	if owner("self") == 0 {
		return;
	}
	let top = fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").unwrap();
	let unit = fs::read_to_string(root().join("cgroup.controllers")).unwrap();
	let Some(controller) = top
		.split_whitespace()
		.find(|c| !unit.split_whitespace().any(|u| u == *c))
	else {
		return;
	};
	if fs::metadata("/sys/fs/cgroup/cgroup.subtree_control").unwrap().uid() == owner("self") {
		return;
	}
	let o = cg2util(&["control", "..", &format!("+{controller}")]);
	assert_failure(
		&o,
		"cg2util",
		1,
		&format!("permission denied when enabling controller {controller} in control group /"),
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restriction_of_root_group_is_unknown() {
	if Path::new("/sys/fs/cgroup/memory.max").exists() {
		return;
	}
	let o = cg2util(&["restrict", "/", "memory.max=1G"]);
	assert_failure(
		&o,
		"cg2util",
		1,
		"restriction memory.max doesn't exist in control group /; check its name, and that its controller is enabled there",
	);
}

/// A name that goes one `..` above the root from the test's own group, then to `cg2-escape`.
fn escape_name() -> String {
	root();
	let me = fs::read_to_string("/proc/self/cgroup").unwrap();
	let path = me.trim().strip_prefix("0::").unwrap();
	let depth = path.split('/').filter(|part| !part.is_empty()).count();
	format!("{}cg2-escape", "../".repeat(depth + 1))
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn restrict_auto_resolves_dot_dot() {
	util(&["create", "../t9"]);
	util(&["create", "../t9/g/sub"]);
	util(&["restrict", "--auto", "../t9/g/sub/..", "memory.max=64M"]);
	assert_eq!(read("t9/g/memory.max"), "67108864");
	assert_eq!(read("t9/g/cgroup.subtree_control"), "");
	assert_eq!(read("t9/g/sub/cgroup.subtree_control"), "");
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn create_above_root_is_outside_root() {
	let name = escape_name();
	let o = cg2util(&["create", &name]);
	assert_failure(
		&o,
		"cg2util",
		1,
		"control group /../cg2-escape is outside the root group; check its name and, if the name is relative, the current group in /proc/self/cgroup",
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn exec_above_root_is_outside_root_and_does_not_run() {
	let name = escape_name();
	let marker = marker("t10");
	let o = exec(&[name.as_str(), "touch", marker.to_str().unwrap()]);
	assert_failure(
		&o,
		"cg2exec",
		125,
		"control group /../cg2-escape is outside the root group; check its name and, if the name is relative, the current group in /proc/self/cgroup",
	);
	assert_eq!(out(&o), "");
	assert!(!marker.exists());
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn empty_group_name_is_rejected() {
	let o = cg2util(&["create", ""]);
	assert_eq!(o.status.code(), Some(2), "{}", err(&o));
	assert_eq!(
		err(&o),
		"error: invalid value '' for '<CGROUP>': the name is empty\n\nFor more information, try '--help'.\n"
	);
}

#[test]
#[cfg_attr(not(cg2tools_delegate), ignore = "needs a delegated cgroup")]
fn group_name_with_trailing_space_is_kept() {
	util(&["create", "../t11 "]);
	let o = exec(&["../t11 ", env!("CARGO_BIN_EXE_cg2util"), "create", "child"]);
	assert!(o.status.success(), "{}", err(&o));
	assert!(root().join("t11 ").join("child").is_dir());
	assert!(!root().join("t11").exists());
}
