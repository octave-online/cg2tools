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

use cg2tools::internal;
use cg2tools::CGroupFs;
use clap_lex::RawArgs;
use std::ffi::OsStr;
use std::fmt::Display;
use std::io;
use std::io::Write;
use std::process::Command;

const USAGE: &str = "Usage: cg2exec [OPTIONS] <CGROUP> <CMD> [ARGS]...";

const HELP: &str = "\
Runs a program with a specific control group

Usage: cg2exec [OPTIONS] <CGROUP> <CMD> [ARGS]...

Arguments:
  <CGROUP>   Name of the control group. May be relative (appended to the control group of the current process) or absolute (starting with \"/\")
  <CMD>      The subcommand to run
  [ARGS]...  Arguments to the subcommand

Options:
      --cgroupfs-mount-point <DIR>  Where cgroups v2 is mounted [default: /sys/fs/cgroup]
      --help                        Print help
      --version                     Print version
";

#[derive(Debug)]
struct Cli<'a> {
	mount_point: Option<&'a OsStr>,
	cgroup: &'a str,
	cmd: &'a OsStr,
	args: Vec<&'a OsStr>,
}

/// Exit code and the text to print. Code 0 prints to stdout, anything else to stderr.
type Exit = (i32, String);

fn usage_error(problem: impl Display) -> Exit {
	let text = format!("cg2exec: {problem}\n{USAGE}\nTry 'cg2exec --help' for more information.\n");
	(125, text)
}

/// Parses like env(1): options come only before CGROUP, and everything after CMD belongs to CMD.
fn parse(raw: &RawArgs) -> Result<Cli<'_>, Exit> {
	let mut cursor = raw.cursor();
	raw.next_os(&mut cursor);
	let mut mount_point = None;
	while let Some(arg) = raw.peek(&cursor) {
		match arg.to_long() {
			Some((Ok("help"), None)) => return Err((0, HELP.into())),
			Some((Ok("version"), None)) => return Err((0, format!("cg2exec {}\n", env!("CARGO_PKG_VERSION")))),
			Some((Ok("cgroupfs-mount-point"), value)) => {
				raw.next(&mut cursor);
				let dir = match value {
					Some(dir) => dir,
					None => raw
						.next_os(&mut cursor)
						.ok_or_else(|| usage_error("--cgroupfs-mount-point requires a value"))?,
				};
				if dir.is_empty() {
					return Err(usage_error("<DIR> is empty"));
				}
				if mount_point.replace(dir).is_some() {
					return Err(usage_error("--cgroupfs-mount-point is given more than once"));
				}
			}
			_ => break,
		}
	}
	let mut literal = false;
	if raw.peek(&cursor).is_some_and(|arg| arg.is_escape()) {
		raw.next(&mut cursor);
		literal = true;
	}
	let mut operand = |name| match raw.next_os(&mut cursor) {
		None => Err(usage_error(format_args!("missing {name}"))),
		Some(arg) if !literal && arg.as_encoded_bytes().starts_with(b"-") => {
			Err(usage_error(format_args!("unexpected argument {arg:?}")))
		}
		Some(arg) => Ok(arg),
	};
	let cgroup = match operand("<CGROUP>")?.to_str() {
		Some("") => return Err(usage_error("<CGROUP> is empty")),
		Some(name) => name,
		None => return Err(usage_error("<CGROUP> is not valid UTF-8")),
	};
	let cmd = operand("<CMD>")?;
	let args = raw.remaining(&mut cursor).collect();
	Ok(Cli {
		mount_point,
		cgroup,
		cmd,
		args,
	})
}

fn fatal<T>(e: impl Display) -> T {
	internal::print_stderr(format_args!("cg2exec: {e}"));
	std::process::exit(125)
}

fn main() {
	let raw = RawArgs::from_args();
	let args = match parse(&raw) {
		Ok(args) => args,
		Err((0, text)) => {
			return io::stdout()
				.write_all(text.as_bytes())
				.unwrap_or_else(|e| fatal(format_args!("write error: {e}")))
		}
		Err((code, text)) => {
			let _ = io::stderr().write_all(text.as_bytes());
			std::process::exit(code)
		}
	};
	internal::os_check().unwrap_or_else(fatal);
	let cgroupfs = args
		.mount_point
		.map_or_else(CGroupFs::default, CGroupFs::from_mount_point);
	let mut cgroup = cgroupfs.cgroup_for_current_process().unwrap_or_else(fatal);
	if cgroup.append(args.cgroup) {
		cgroup.as_borrowed().classify_current().unwrap_or_else(fatal);
	}
	let err = exec_command(Command::new(args.cmd).args(args.args));
	internal::print_stderr(format_args!("cg2exec: {:?}: {err}", args.cmd));
	let code = if err.kind() == io::ErrorKind::NotFound {
		127
	} else {
		126
	};
	std::process::exit(code)
}

#[cfg(unix)]
fn exec_command(command: &mut Command) -> io::Error {
	use std::os::unix::process::CommandExt;
	command.exec()
}

#[cfg(not(unix))]
fn exec_command(_command: &mut Command) -> io::Error {
	io::ErrorKind::Unsupported.into()
}

#[test]
fn test_cli() {
	use std::ffi::OsString;
	use std::os::unix::ffi::OsStringExt;
	fn cli(input: impl AsRef<[u8]>) -> Result<Cli<'static>, String> {
		let args = shlex::bytes::split(input.as_ref()).unwrap();
		let raw = RawArgs::new(args.into_iter().map(OsString::from_vec));
		parse(Box::leak(Box::new(raw))).map_err(|(_, text)| text)
	}
	insta::assert_debug_snapshot!(cli("cg2exec"));
	insta::assert_debug_snapshot!(cli("cg2exec grp"));
	insta::assert_debug_snapshot!(cli("cg2exec grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp cmd extra"));
	insta::assert_debug_snapshot!(cli("cg2exec --flag grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp --flag cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp cmd --flag"));
	insta::assert_debug_snapshot!(cli("cg2exec --help"));
	insta::assert_debug_snapshot!(cli("cg2exec -h"));
	insta::assert_debug_snapshot!(cli("cg2exec grp ls --version"));
	insta::assert_debug_snapshot!(cli("cg2exec grp ls --help"));
	insta::assert_debug_snapshot!(cli("cg2exec grp ls -h"));
	insta::assert_debug_snapshot!(cli("cg2exec grp echo -- x"));
	insta::assert_debug_snapshot!(cli("cg2exec grp echo a --"));
	insta::assert_debug_snapshot!(cli("cg2exec -- grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec -- -grp -cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp -- cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp -x"));
	insta::assert_debug_snapshot!(cli("cg2exec '' cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp cmd ''"));
	insta::assert_debug_snapshot!(cli("cg2exec grp 'my cmd' 'a b'"));
	insta::assert_debug_snapshot!(cli(b"cg2exec grp cmd \xff"));
	insta::assert_debug_snapshot!(cli(b"cg2exec grp \xff"));
	insta::assert_debug_snapshot!(cli(b"cg2exec \xff cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec -V"));
	insta::assert_debug_snapshot!(cli("cg2exec - cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp -"));
	insta::assert_debug_snapshot!(cli("cg2exec -- grp -- x"));
	insta::assert_debug_snapshot!(cli("cg2exec -- --help cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --help grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp ''"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point /x grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point=/x grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point= grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point '' grp cmd"));
	insta::assert_debug_snapshot!(cli(
		"cg2exec --cgroupfs-mount-point /x --cgroupfs-mount-point /y grp cmd"
	));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point /x --help"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point /x -- grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point -- grp cmd"));
	insta::assert_debug_snapshot!(cli(b"cg2exec --cgroupfs-mount-point \xff grp cmd"));
	insta::assert_debug_snapshot!(cli(b"cg2exec --cgroupfs-mount-point=\xff grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec grp --cgroupfs-mount-point /x cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --cgroupfs-mount-point-x /x grp cmd"));
	insta::assert_debug_snapshot!(cli("cg2exec --help=x"));
	insta::assert_debug_snapshot!(cli("cg2exec -- --cgroupfs-mount-point /x cmd"));
}
