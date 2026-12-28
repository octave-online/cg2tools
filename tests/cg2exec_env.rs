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

use std::fs::File;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

fn cg2exec(args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_cg2exec")).args(args).output().unwrap()
}

const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

#[test]
fn same_as_env() {
	let cases: &[&[&str]] = &[
		&["echo", "hi"],
		&["echo", "a", "--"],
		&["echo", ""],
		&["echo", "a b"],
		&["sh", "-c", "exit 3"],
		&["echo", "--", "x"],
		&["echo", "--help"],
		&["echo", "-h"],
		&["ls", "--version"],
		&["sh", "-c", "kill -9 $$"],
		&["sh", "-c", "kill -TERM $$"],
		&["no-such-command-cg2"],
		&[NOT_EXECUTABLE],
		&["/"],
		&["/etc/passwd/x"],
		&[""],
	];
	for cmd in cases {
		let expected = Command::new("env").args(*cmd).output().unwrap();
		let mut args = vec!["."];
		args.extend_from_slice(cmd);
		let actual = cg2exec(&args);
		assert_eq!(
			(expected.status, &expected.stdout),
			(actual.status, &actual.stdout),
			"env {cmd:?}"
		);
	}
}

#[test]
fn failures_to_run_exit_like_env() {
	let cases: &[(&str, i32)] = &[
		("no-such-command-cg2", 127),
		(NOT_EXECUTABLE, 126),
		("/", 126),
		("/etc/passwd/x", 126),
		("", 127),
	];
	for (cmd, code) in cases {
		let out = cg2exec(&[".", cmd]);
		let stderr = String::from_utf8_lossy(&out.stderr);
		assert_eq!(out.status.code(), Some(*code), "{cmd:?}");
		assert!(stderr.starts_with("cg2exec:"), "{cmd:?}: {stderr}");
		assert!(!stderr.contains("panicked"), "{cmd:?}: {stderr}");
		assert!(out.stdout.is_empty(), "{cmd:?}");
	}
}

#[test]
fn replaces_itself() {
	let child = Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.args([".", "sh", "-c", "echo $$"])
		.stdout(Stdio::piped())
		.spawn()
		.unwrap();
	let pid = child.id();
	let out = child.wait_with_output().unwrap();
	assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), pid.to_string());
}

#[test]
fn help_and_version_go_to_stdout() {
	for flag in ["--help", "--version"] {
		let out = cg2exec(&[flag]);
		assert!(out.status.success(), "{flag}");
		assert!(!out.stdout.is_empty(), "{flag}");
		assert!(out.stderr.is_empty(), "{flag}");
	}
}

fn assert_one_error_line(out: &Output) {
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert_eq!(out.status.code(), Some(125), "{stderr}");
	assert_eq!(stderr.lines().count(), 1, "{stderr}");
	assert!(stderr.starts_with("cg2exec: "), "{stderr}");
	assert!(out.stdout.is_empty());
}

#[test]
fn missing_group_is_an_error() {
	let out = cg2exec(&["no-such-group", "echo", "ran"]);
	assert_one_error_line(&out);
}

#[test]
fn help_write_failure_is_an_error() {
	let out = Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.arg("--help")
		.stdout(File::options().write(true).open("/dev/full").unwrap())
		.output()
		.unwrap();
	assert_one_error_line(&out);
}

#[test]
fn usage_errors_go_to_stderr() {
	let cases: &[&[&str]] = &[
		&[],
		&["grp"],
		&["--bogus"],
		&["--flag", "grp", "cmd"],
		&["grp", "--flag", "cmd"],
		&["-h"],
		&["-V"],
		&["grp", "--", "cmd"],
		&["", "cmd"],
	];
	for args in cases {
		let out = cg2exec(args);
		assert_eq!(out.status.code(), Some(125), "{args:?}");
		assert!(out.stdout.is_empty(), "{args:?}");
		assert!(!out.stderr.is_empty(), "{args:?}");
	}
}

fn dev_full() -> File {
	File::options().write(true).open("/dev/full").unwrap()
}

#[test]
fn unwritable_stderr_keeps_cg2exec_exit_code() {
	let usage = Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.stderr(dev_full())
		.status()
		.unwrap();
	assert_eq!(usage.code(), Some(125));
	let missing = Command::new(env!("CARGO_BIN_EXE_cg2exec"))
		.args(["/no-such-group", "true"])
		.stderr(dev_full())
		.status()
		.unwrap();
	assert_eq!(missing.code(), Some(125));
}

#[test]
fn unwritable_stderr_keeps_cg2util_exit_code() {
	let out = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.args(["control", "/no-such-group"])
		.stderr(dev_full())
		.status()
		.unwrap();
	assert_eq!(out.code(), Some(1));
}

#[test]
fn help_write_failure_is_an_error_cg2util() {
	let out = Command::new(env!("CARGO_BIN_EXE_cg2util"))
		.arg("--help")
		.stdout(dev_full())
		.output()
		.unwrap();
	assert_eq!(out.status.code(), Some(1));
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(stderr.starts_with("cg2util: write error: "), "{stderr}");
}
