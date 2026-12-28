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

/// An error from a control group operation. Its messages borrow the control group path and any names in the operation.
#[derive(Debug, Clone, Copy, Display)]
#[non_exhaustive]
pub enum Error<'a> {
	/// While reading /proc/{0}/cgroup: {1}
	ReadProcCGroup(u32, IoError),
	/// Unexpected format in /proc/{0}/cgroup. Are you using cgroups v1?
	UnexpectedFormat(u32),
	/// Control group {0} is not an absolute path
	NotAbsolute(CGroupBorrowed<'a>),
	/// While accessing control group {0}: {1}
	CGroupFsIoError(CGroupBorrowed<'a>, IoError),
	/// Control group {0} does not exist
	NotFound(CGroupBorrowed<'a>),
	/// While creating control group {0}: {1}
	Create(CGroupBorrowed<'a>, IoError),
	/// Permission denied: cannot assign to control group {0}
	AssignDenied(CGroupBorrowed<'a>),
	/// Permission denied: cannot detach process from existing cgroup
	DetachDenied,
	/// While assigning {1} to control group {0}: {2}
	Assign(CGroupBorrowed<'a>, u32, IoError),
	/// While loading the controllers of {0}: {1}
	LoadControllers(CGroupBorrowed<'a>, IoError),
	/// While loading the processes of {0}: {1}
	LoadProcesses(CGroupBorrowed<'a>, IoError),
	/// Permission denied: cannot change cgroup.subtree_control for control group {0}
	SubtreeControlDenied(CGroupBorrowed<'a>),
	/// Opening "/sys/fs/cgroup{0}/cgroup.subtree_control": {1}
	OpenSubtreeControl(CGroupBorrowed<'a>, IoError),
	/// Permission denied: cannot enable controller "{1}" in control group {0}
	EnableControllerDenied(CGroupBorrowed<'a>, &'a str),
	/// Writing to "/sys/fs/cgroup{0}/cgroup.subtree_control": {1}
	WriteSubtreeControl(CGroupBorrowed<'a>, IoError),
	/// Controller "{0}" not available on this system
	ControllerUnavailable(&'a str),
	/// Restriction {0} is not of the form CONTROLLER.RESTRICTION
	InvalidRestriction(&'a str),
	/// Permission denied: cannot set restriction {1} in control group {0}
	RestrictionDenied(CGroupBorrowed<'a>, &'a str),
	/// Restriction {1} is unavailable for control group {0}
	RestrictionUnavailable(CGroupBorrowed<'a>, &'a str),
	/// {0}
	OpenRestriction(IoError),
	/// While writing to "/sys/fs/cgroup{0}/{1}": {2}
	WriteRestriction(CGroupBorrowed<'a>, &'a str, IoError),
}

impl std::error::Error for Error<'_> {}

#[cfg(test)]
mod tests {
	use super::IoError;
	use std::io;

	#[test]
	fn io_error_display_matches_os_error() {
		let e = IoError::from(io::Error::from_raw_os_error(13));
		assert_eq!(e.to_string(), io::Error::from_raw_os_error(13).to_string());
	}
}
