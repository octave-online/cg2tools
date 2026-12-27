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

use std::process::Command;
use std::process::Output;

fn cg2exec(args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_cg2exec")).args(args).output().unwrap()
}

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
	];
	for cmd in cases {
		let expected = Command::new("env").args(*cmd).output().unwrap();
		let mut args = vec!["."];
		args.extend_from_slice(cmd);
		let actual = cg2exec(&args);
		assert_eq!(
			(expected.status.code(), &expected.stdout),
			(actual.status.code(), &actual.stdout),
			"env {cmd:?}"
		);
	}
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
