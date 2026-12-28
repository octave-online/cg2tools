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

//! Internal shared functions

use core::fmt;
use std::io;
use std::io::Write;

/// Prints a line to stderr. Unlike eprintln!, it doesn't panic if that fails.
pub fn print_stderr(line: impl fmt::Display) {
	let _ = writeln!(io::stderr(), "{line}");
}

pub fn os_check() -> Result<(), &'static str> {
	if cfg!(not(target_os = "linux")) {
		return Err("this tool needs Linux, because it manages control groups (cgroups v2)");
	}
	Ok(())
}
