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

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process;
use std::process::Command;
use std::process::Output;

/// A directory of ordinary files that stands in for cgroups v2. It is named with the process ID, and `create_dir` refuses a path that already exists.
fn stand_in(name: &str) -> PathBuf {
	let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mount-point-{}-{name}", process::id()));
	fs::create_dir(&dir).unwrap();
	dir
}

/// An absolute group for this test, with the process ID in its name. It is absolute because the process's own group can be outside its cgroup namespace. The ID keeps even a broken flag, run as root, from touching an existing group.
fn test_group() -> String {
	format!("/cg2-mount-test-{}", process::id())
}

/// A child of the test group, such as "/cg2-mount-test-123/x".
fn child(name: &str) -> String {
	format!("{}/{name}", test_group())
}

/// The directory in the stand-in for a group path such as "/cg2-mount-test-123/x".
fn in_stand_in(stand: &Path, group: &str) -> PathBuf {
	stand.join(group.trim_start_matches('/'))
}

fn cg2util(stand: &Path, args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.arg(format!("--cgroupfs-mount-point={}", stand.display()))
		.args(args)
		.output()
		.unwrap()
}

fn cg2exec(stand: &Path, args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.arg("--cgroupfs-mount-point")
		.arg(stand)
		.args(args)
		.output()
		.unwrap()
}

fn text(bytes: &[u8]) -> String {
	String::from_utf8_lossy(bytes).into_owned()
}

fn not_mounted(stand: &Path) -> String {
	format!(
		"cgroups v2 is not mounted at {}; this system may use cgroups v1, or mount v2 somewhere else (see --cgroupfs-mount-point)",
		stand.display()
	)
}

#[test]
fn not_mounted_create_fails_and_creates_nothing() {
	let stand = stand_in("not-mounted-create");
	let x = child("x");
	let o = cg2util(&stand, &["create", &x]);
	assert_eq!(o.status.code(), Some(1));
	assert_eq!(text(&o.stderr), format!("cg2util: {}\n", not_mounted(&stand)));
	assert_eq!(fs::read_dir(&stand).unwrap().count(), 0);
	fs::remove_dir(&stand).unwrap();
}

#[test]
fn not_mounted_exec_fails_and_does_not_run() {
	let stand = stand_in("not-mounted-exec");
	let x = child("x");
	let o = cg2exec(&stand, &[&x, "echo", "ran"]);
	assert_eq!(o.status.code(), Some(125));
	assert_eq!(text(&o.stderr), format!("cg2exec: {}\n", not_mounted(&stand)));
	assert_eq!(text(&o.stdout), "");
	assert_eq!(fs::read_dir(&stand).unwrap().count(), 0);
	fs::remove_dir(&stand).unwrap();
}

#[test]
fn mount_point_is_used_by_every_operation() {
	let stand = stand_in("mounted");
	let own = test_group();
	let x = child("x");
	let y = child("y");
	let own_dir = in_stand_in(&stand, &own);
	let x_dir = own_dir.join("x");
	let y_dir = own_dir.join("y");
	fs::write(stand.join("cgroup.controllers"), "cpu memory\n").unwrap();

	let o = cg2util(&stand, &["create", &x]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	assert!(x_dir.is_dir());
	fs::write(own_dir.join("cgroup.controllers"), "cpu memory\n").unwrap();
	fs::write(own_dir.join("cgroup.subtree_control"), "").unwrap();
	fs::write(x_dir.join("cgroup.controllers"), "cpu memory\n").unwrap();
	fs::write(x_dir.join("cgroup.procs"), "").unwrap();
	fs::write(x_dir.join("cgroup.subtree_control"), "").unwrap();
	fs::write(x_dir.join("memory.max"), "").unwrap();

	let o = cg2util(&stand, &["control", &x]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	assert_eq!(
		text(&o.stdout),
		format!(
			"Controllers enabled in {}: [\"cpu\", \"memory\"]\n",
			Path::new(&own).join("x").display()
		)
	);

	let o = cg2util(&stand, &["restrict", &x, "memory.max=64M"]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	assert_eq!(fs::read_to_string(x_dir.join("memory.max")).unwrap(), "64M");

	let pid = process::id().to_string();
	let o = cg2util(&stand, &["classify", &x, &pid]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	assert_eq!(fs::read_to_string(x_dir.join("cgroup.procs")).unwrap(), pid);

	let before = fs::read_to_string(x_dir.join("cgroup.procs")).unwrap();
	let o = cg2exec(&stand, &[&x, "echo", "ran"]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	assert_eq!(text(&o.stdout), "ran\n");
	let after = fs::read_to_string(x_dir.join("cgroup.procs")).unwrap();
	assert!(after.len() > before.len() && after.starts_with(&before), "{after}");

	let o = cg2util(&stand, &["create", &y]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	fs::write(y_dir.join("cgroup.controllers"), "").unwrap();
	fs::write(y_dir.join("cgroup.procs"), "").unwrap();
	fs::write(y_dir.join("cgroup.subtree_control"), "").unwrap();
	let o = cg2util(&stand, &["control", &y, "--inherit", &x]);
	assert!(o.status.success(), "{}", text(&o.stderr));
	let subtree = fs::read_to_string(own_dir.join("cgroup.subtree_control")).unwrap();
	assert!(subtree.contains("+cpu") && subtree.contains("+memory"), "{subtree}");

	fs::remove_dir_all(&stand).unwrap();
}
