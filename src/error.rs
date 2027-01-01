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

use crate::CGroupBorrowed;
use displaydoc::Display;
use std::fmt;
use std::io;
use std::path::Path;

/// An I/O error from a control group file. Unlike [`io::Error`], it is [`Copy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoError {
	kind: io::ErrorKind,
	raw_os_error: Option<i32>,
}

impl IoError {
	/// Returns the kind of the error.
	pub fn kind(&self) -> io::ErrorKind {
		self.kind
	}

	/// Returns the raw OS error code, if the error came from the operating system.
	pub fn raw_os_error(&self) -> Option<i32> {
		self.raw_os_error
	}
}

impl From<io::Error> for IoError {
	fn from(e: io::Error) -> Self {
		Self {
			kind: e.kind(),
			raw_os_error: e.raw_os_error(),
		}
	}
}

impl fmt::Display for IoError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self.raw_os_error {
			Some(code) => fmt::Display::fmt(&io::Error::from_raw_os_error(code), f),
			None => fmt::Display::fmt(&self.kind, f),
		}
	}
}

/// What was being done in a control group when an error occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
#[non_exhaustive]
pub enum Operation<'a> {
	/// creating control group {0}
	Create(&'a str),
	/// looking up control group {0}
	Lookup(&'a str),
	/// reading {0}
	Read(&'a str),
	/// writing {0}
	Write(&'a str),
	/// enabling controller {0}
	Enable(&'a str),
}

/// An error from a control group operation. Each variant stands for one cause, and its message says what to check.
#[derive(Debug, Clone, Copy, Display)]
#[non_exhaustive]
pub enum Error<'a> {
	/// unexpected error when reading /proc/{0}/cgroup: {1}
	ReadProcCGroup(u32, IoError),
	/// /proc/{0}/cgroup has no cgroups v2 line (0::); check that cgroups v2 is mounted on this system
	NoV2Group(u32),
	/// cgroups v2 is not mounted at {0}; this system may use cgroups v1, or mount v2 somewhere else (see --cgroupfs-mount-point)
	NotMounted(&'a Path),
	/// control group {0} is not an absolute path
	NotAbsolute(CGroupBorrowed<'a>),
	/// control group {0} is outside the root group; check its name and, if the name is relative, the current group in /proc/self/cgroup
	OutsideRoot(CGroupBorrowed<'a>),
	/// control group {0} does not exist
	GroupNotFound(CGroupBorrowed<'a>),
	/// process {0} does not exist
	ProcessNotFound(u32),
	/// controller {0} is not available; check its name, and that the kernel or container provides it
	ControllerUnavailable(&'a str),
	/// restriction {0} is not of the form CONTROLLER.RESTRICTION
	InvalidRestriction(&'a str),
	/// restriction {1} doesn't exist in control group {0}; check its name, and that its controller is enabled there
	RestrictionUnavailable(CGroupBorrowed<'a>, &'a str),
	/// invalid value "{1}" for restriction {0}
	InvalidRestrictionValue(&'a str, &'a str),
	/// restriction {0} is read-only
	ReadOnlyRestriction(&'a str),
	/// permission denied when {1} in control group {0}
	GroupPermissionDenied(CGroupBorrowed<'a>, Operation<'a>),
	/// permission denied when writing {1} in control group {0}; if the group is delegated to you, its limits still belong to its parent, so set them on a child group instead
	RestrictionPermissionDenied(CGroupBorrowed<'a>, &'a str),
	/// permission denied when moving process {1} into control group {0}; this needs write access to cgroup.procs in the closest common ancestor of its old and new groups
	MovePermissionDenied(CGroupBorrowed<'a>, u32),
	/// process {1} can't be moved into control group {0}, because its old or new group is outside this cgroup namespace; move it from a namespace that contains both, such as the host's
	OutsideNamespace(CGroupBorrowed<'a>, u32),
	/// control group {0} contains processes, so it can't enable controller {1} for its child groups; move them to a child group first, for example with `cg2util classify --auto {0}/main <PID>`
	GroupHasProcesses(CGroupBorrowed<'a>, &'a str),
	/// control group {0} can't hold processes because it enables controllers for its child groups; use a child group instead
	GroupHasControllers(CGroupBorrowed<'a>),
	/// the type of control group {0} doesn't allow {1}; see its cgroup.type
	InvalidGroupType(CGroupBorrowed<'a>, Operation<'a>),
	/// can't create control group {1} in control group {0}, because cgroup.max.descendants or cgroup.max.depth is reached there or in a parent group
	GroupLimitReached(CGroupBorrowed<'a>, &'a str),
	/// unexpected error when {1} in control group {0}: {2}
	Io(CGroupBorrowed<'a>, Operation<'a>, IoError),
}

impl std::error::Error for Error<'_> {}

#[cfg(test)]
mod tests {
	use super::Error;
	use super::IoError;
	use super::Operation;
	use crate::CGroupFs;
	use std::io;
	use std::path::Path;

	#[test]
	fn io_error_display_matches_os_error() {
		let e = IoError::from(io::Error::from_raw_os_error(13));
		assert_eq!(e.to_string(), io::Error::from_raw_os_error(13).to_string());
	}

	#[test]
	fn outside_namespace_text() {
		assert_eq!(
			Error::OutsideNamespace(CGroupFs::default().cgroup_for_path("/a/b").as_borrowed(), 42).to_string(),
			"process 42 can't be moved into control group /a/b, because its old or new group is outside this cgroup namespace; move it from a namespace that contains both, such as the host's"
		);
	}

	#[test]
	fn operation_texts() {
		assert_eq!(Operation::Create("b").to_string(), "creating control group b");
		assert_eq!(Operation::Lookup("b").to_string(), "looking up control group b");
		assert_eq!(Operation::Read("cgroup.procs").to_string(), "reading cgroup.procs");
		assert_eq!(Operation::Write("memory.max").to_string(), "writing memory.max");
		assert_eq!(Operation::Enable("io").to_string(), "enabling controller io");
	}

	#[test]
	fn proc_cgroup_texts() {
		let e = Error::ReadProcCGroup(42, IoError::from(io::Error::from_raw_os_error(13)));
		assert_eq!(
			e.to_string(),
			"unexpected error when reading /proc/42/cgroup: Permission denied (os error 13)"
		);
		assert_eq!(
			Error::NoV2Group(42).to_string(),
			"/proc/42/cgroup has no cgroups v2 line (0::); check that cgroups v2 is mounted on this system"
		);
		assert_eq!(
			Error::NotMounted(Path::new("/sys/fs/cgroup")).to_string(),
			"cgroups v2 is not mounted at /sys/fs/cgroup; this system may use cgroups v1, or mount v2 somewhere else (see --cgroupfs-mount-point)"
		);
	}
}
