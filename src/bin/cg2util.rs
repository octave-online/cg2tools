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
use cg2tools::CGroup;
use cg2tools::CGroupBorrowed;
use cg2tools::CGroupFs;
use clap::Args;
use clap::Parser;
use clap::Subcommand;
use std::fmt::Display;
use std::io;
use std::io::Write;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(version, about = "Manipulates settings for unified control groups (cgroups v2)")]
struct Cli {
	/// Where cgroups v2 is mounted [default: /sys/fs/cgroup]
	#[arg(long, value_name = "DIR")]
	cgroupfs_mount_point: Option<PathBuf>,

	#[command(subcommand)]
	command: Command,
}

#[derive(Args, Debug)]
struct CreateCommand {
	/// Name of the control group. May be relative (appended to the control group of the current process) or absolute (starting with "/").
	#[arg(value_parser = parse_name)]
	cgroup: String,
}

#[derive(Args, Debug)]
struct ClassifyCommand {
	/// Name of the control group. May be relative (appended to the control group of the current process) or absolute (starting with "/").
	#[arg(value_parser = parse_name)]
	cgroup: String,

	/// Process IDs to reclassify.
	#[arg(value_delimiter = ',', required = true)]
	pids: Vec<u32>,

	/// Create the control group if it doesn't exist yet.
	#[arg(long)]
	auto: bool,
}

#[derive(Args, Debug)]
struct ControlCommand {
	/// Name of the control group. May be relative (appended to the control group of the current process) or absolute (starting with "/").
	#[arg(value_parser = parse_name)]
	cgroup: String,

	#[command(flatten)]
	control: ControlList,

	/// Create the control group if it doesn't exist yet.
	#[arg(long)]
	auto: bool,
}

#[derive(Args, Debug)]
#[group(multiple = false)]
struct ControlList {
	/// List of control to enable in the new control group.
	#[arg(value_delimiter = ',', allow_hyphen_values(true), value_parser = parse_controller_flag)]
	controllers: Vec<ControllerFlag>,

	/// Inherit all control from the specified control group, relative to the control group of the current process.
	#[arg(long, value_name = "CGROUP", value_parser = parse_name)]
	inherit: Option<String>,
}

#[derive(Debug, Clone)]
struct ControllerFlag {
	pub name: String,
	pub _enable: bool,
}

fn parse_controller_flag(input: &str) -> Result<ControllerFlag, &'static str> {
	if let Some(name) = input.strip_prefix('+') {
		Ok(ControllerFlag {
			name: name.to_string(),
			_enable: true,
		})
	} else {
		Err("controllers may only be enabled for now. Pass them with +, as in: +cpu +memory")
	}
}

#[derive(Args, Debug)]
struct RestrictCommand {
	/// Name of the control group. May be relative (appended to the control group of the current process) or absolute (starting with "/").
	#[arg(value_parser = parse_name)]
	cgroup: String,

	/// Restrictions to apply in file=value format, such as "cpu.weight=150". See <https://docs.kernel.org/admin-guide/cgroup-v2.html>
	#[arg(value_parser = parse_key_value, required = true)]
	restrictions: Vec<(String, String)>,

	/// Create the control group if it doesn't exist yet and enable the required controllers if they aren't enabled yet.
	#[arg(long)]
	auto: bool,
}

fn parse_name(input: &str) -> Result<String, &'static str> {
	if input.is_empty() {
		return Err("the name is empty");
	}
	Ok(input.to_string())
}

fn parse_key_value(input: &str) -> Result<(String, String), &'static str> {
	let (key, value) = input.split_once('=').ok_or("expected key=value")?;
	if !key
		.chars()
		.all(|c| matches!(c, '_' | '.' | '0'..='9' | 'a'..='z' | 'A'..='Z'))
	{
		return Err("key contains invalid characters");
	}
	if !key.contains('.') {
		return Err("key must be of the form CONTROLLER.RESTRICTION");
	}
	Ok((key.to_string(), value.to_string()))
}

#[derive(Subcommand, Debug)]
enum Command {
	/// Creates a new control group
	Create(CreateCommand),
	/// Moves a running process to a different control group
	Classify(ClassifyCommand),
	/// Recursively lists or enables controllers in a control group
	Control(ControlCommand),
	/// Sets restrictions in a control group
	Restrict(RestrictCommand),
}

fn fatal<T>(e: impl Display) -> T {
	internal::print_stderr(format_args!("cg2util: {e}"));
	std::process::exit(1)
}

fn main() {
	let args = match Cli::try_parse() {
		Ok(args) => args,
		Err(e) => {
			let printed = e.print().and(io::stdout().flush());
			match printed {
				Err(err) if e.exit_code() == 0 => fatal(format_args!("write error: {err}")),
				_ => std::process::exit(e.exit_code()),
			}
		}
	};
	internal::os_check().unwrap_or_else(fatal);
	let cgroupfs = args
		.cgroupfs_mount_point
		.map_or_else(CGroupFs::default, CGroupFs::from_mount_point);
	let mut cgroup = cgroupfs.cgroup_for_current_process().unwrap_or_else(fatal);
	match args.command {
		Command::Create(cmd_args) => {
			cgroup.append(&cmd_args.cgroup);
			let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
			if created {
				print_group_created(&cgroup);
			}
		}
		Command::Classify(cmd_args) => {
			cgroup.append(&cmd_args.cgroup);
			if cmd_args.auto {
				let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
				if created {
					print_group_created(&cgroup);
				}
			}
			for pid in cmd_args.pids {
				cgroup.as_borrowed().classify(pid).unwrap_or_else(fatal);
			}
		}
		Command::Control(
			ref cmd_args @ ControlCommand {
				control: ControlList {
					inherit: Some(ref inherit_cgroup_name),
					..
				},
				..
			},
		) => {
			let mut inherit_cgroup = cgroup.clone();
			inherit_cgroup.append(inherit_cgroup_name);
			let controllers = inherit_cgroup.as_borrowed().controllers().unwrap_or_else(fatal);
			cgroup.append(&cmd_args.cgroup);
			if cmd_args.auto {
				let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
				if created {
					print_group_created(&cgroup);
				}
			}
			for controller in controllers {
				let groups = cgroup
					.as_borrowed()
					.enable_controller(&controller)
					.unwrap_or_else(fatal);
				for group in groups {
					print_controller_enabled(group, &controller);
				}
			}
		}
		Command::Control(cmd_args) if cmd_args.control.controllers.is_empty() => {
			cgroup.append(&cmd_args.cgroup);
			if cmd_args.auto {
				let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
				if created {
					print_group_created(&cgroup);
				}
			}
			let controllers = cgroup.as_borrowed().controllers().unwrap_or_else(fatal);
			writeln!(io::stdout(), "Controllers enabled in {cgroup}: {controllers:?}")
				.unwrap_or_else(|e| fatal(format_args!("write error: {e}")));
		}
		Command::Control(cmd_args) => {
			cgroup.append(&cmd_args.cgroup);
			if cmd_args.auto {
				let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
				if created {
					print_group_created(&cgroup);
				}
			}
			for controller in cmd_args.control.controllers {
				let groups = cgroup
					.as_borrowed()
					.enable_controller(&controller.name)
					.unwrap_or_else(fatal);
				for group in groups {
					print_controller_enabled(group, &controller.name);
				}
			}
		}
		Command::Restrict(cmd_args) => {
			cgroup.append(&cmd_args.cgroup);
			if cmd_args.auto {
				let created = cgroup.as_borrowed().create().unwrap_or_else(fatal);
				if created {
					print_group_created(&cgroup);
				}
			}
			for (key, value) in cmd_args.restrictions.iter() {
				if cmd_args.auto {
					let controller = key.split_once('.').map_or(key.as_str(), |(c, _)| c);
					let groups = cgroup
						.as_borrowed()
						.enable_controller_for_restriction(key)
						.unwrap_or_else(fatal);
					for group in groups {
						print_controller_enabled(group, controller);
					}
				}
				if value.trim().is_empty() {
					// Before the write, because a memory limit of 0 can get this process killed.
					internal::print_stderr(format_args!(
						"Warning: The value for restriction {key} is empty. Depending on the restriction, the kernel can take this as 0, clear the setting, or refuse it"
					));
				}
				cgroup.as_borrowed().set_restriction(key, value).unwrap_or_else(fatal);
				internal::print_stderr(format_args!(
					"Notice: Restriction {key}=\"{value}\" set in control group {cgroup}"
				));
			}
		}
	}
}

fn print_group_created(cgroup: &CGroup) {
	internal::print_stderr(format_args!("Notice: Created control group {cgroup}"));
}

fn print_controller_enabled(group: CGroupBorrowed<'_>, controller: &str) {
	if matches!(group.has_processes(), Ok(true)) {
		internal::print_stderr(format_args!("Warning: Control group {group} owns one or more processes. Enabling controllers in children of nonempty control groups can cause unexpected behavior. For example, a domain cgroup might turned into a threaded domain. See <https://docs.kernel.org/admin-guide/cgroup-v2.html>"));
	}
	internal::print_stderr(format_args!(
		"Notice: Enabled controller \"{controller}\" for subgroups of {group}"
	));
}

#[test]
fn test_cli_create() {
	fn cli(input: &str) -> Result<Cli, String> {
		Cli::try_parse_from(shlex::split(input).unwrap()).map_err(|e| format!("{e}"))
	}
	insta::assert_debug_snapshot!(cli("cg2util"));
	insta::assert_debug_snapshot!(cli("cg2util xyz"));
	insta::assert_debug_snapshot!(cli("cg2util create"));
	insta::assert_debug_snapshot!(cli("cg2util create grp"));
	insta::assert_debug_snapshot!(cli("cg2util create grp extra"));
	insta::assert_debug_snapshot!(cli("cg2util --auto create grp"));
	insta::assert_debug_snapshot!(cli("cg2util create --auto grp"));
	insta::assert_debug_snapshot!(cli("cg2util create grp --auto"));
	insta::assert_debug_snapshot!(cli("cg2util create \"\""));
	insta::assert_debug_snapshot!(cli("cg2util --cgroupfs-mount-point /x create grp"));
	insta::assert_debug_snapshot!(cli("cg2util --cgroupfs-mount-point=/x create grp"));
	insta::assert_debug_snapshot!(cli("cg2util create grp --cgroupfs-mount-point /x"));
	insta::assert_debug_snapshot!(cli("cg2util --cgroupfs-mount-point '' create grp"));
	insta::assert_debug_snapshot!(cli(
		"cg2util --cgroupfs-mount-point /x --cgroupfs-mount-point /y create grp"
	));
}

#[test]
fn test_cli_classify() {
	fn cli(input: &str) -> Result<Cli, String> {
		Cli::try_parse_from(shlex::split(input).unwrap()).map_err(|e| format!("{e}"))
	}
	insta::assert_debug_snapshot!(cli("cg2util classify"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp pid"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp 123"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp 123 456"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp 123,456"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp 123 extra"));
	insta::assert_debug_snapshot!(cli("cg2util --auto classify grp 123"));
	insta::assert_debug_snapshot!(cli("cg2util classify --auto grp 123"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp --auto 123"));
	insta::assert_debug_snapshot!(cli("cg2util classify grp 123 --auto"));
	insta::assert_debug_snapshot!(cli("cg2util classify \"\" 123"));
}

#[test]
fn test_cli_control() {
	fn cli(input: &str) -> Result<Cli, String> {
		Cli::try_parse_from(shlex::split(input).unwrap()).map_err(|e| format!("{e}"))
	}
	insta::assert_debug_snapshot!(cli("cg2util control"));
	insta::assert_debug_snapshot!(cli("cg2util control grp"));
	insta::assert_debug_snapshot!(cli("cg2util control grp +cpu"));
	insta::assert_debug_snapshot!(cli("cg2util control grp +cpu +memory"));
	insta::assert_debug_snapshot!(cli("cg2util control grp +cpu,+memory"));
	insta::assert_debug_snapshot!(cli("cg2util control grp -cpu +memory"));
	insta::assert_debug_snapshot!(cli("cg2util --auto control grp"));
	insta::assert_debug_snapshot!(cli("cg2util control --auto grp"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --auto"));
	insta::assert_debug_snapshot!(cli("cg2util --auto control grp +cpu +memory"));
	insta::assert_debug_snapshot!(cli("cg2util control --auto grp +cpu +memory"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --auto +cpu +memory"));
	insta::assert_debug_snapshot!(cli("cg2util control grp +cpu --auto +memory"));
	insta::assert_debug_snapshot!(cli("cg2util --inherit igrp control grp"));
	insta::assert_debug_snapshot!(cli("cg2util control --inherit igrp grp"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --inherit igrp"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --inherit=igrp"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --inherit igrp +cpu"));
	insta::assert_debug_snapshot!(cli("cg2util control grp --inherit +cpu"));
	insta::assert_debug_snapshot!(cli("cg2util control \"\""));
	insta::assert_debug_snapshot!(cli("cg2util control grp --inherit \"\""));
}

#[test]
fn test_cli_restrict() {
	fn cli(input: &str) -> Result<Cli, String> {
		Cli::try_parse_from(shlex::split(input).unwrap()).map_err(|e| format!("{e}"))
	}
	insta::assert_debug_snapshot!(cli("cg2util restrict"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu.max"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu.max=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu.max=90000 cpu.weight=100"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp a.b=c,d"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu.max=90000 extra"));
	insta::assert_debug_snapshot!(cli("cg2util --auto restrict grp cpu.max=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict --auto grp cpu.max=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp --auto cpu.max=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp cpu.max=90000 --auto"));
	insta::assert_debug_snapshot!(cli("cg2util restrict \"\" cpu.max=90000"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp hugetlb.2MB.max=0"));
	insta::assert_debug_snapshot!(cli("cg2util restrict grp ../h/memory.max=1"));
}
