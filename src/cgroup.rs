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

use crate::Error;
use std::fmt;
use std::fs;
use std::fs::File;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process;

/// A control group that may or may not exist on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CGroup(PathBuf);

/// A borrowed [`CGroup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CGroupBorrowed<'a>(&'a Path);

impl CGroup {
	/// Reads the control group of the current process and returns it.
	pub fn current() -> Result<Self, Error<'static>> {
		Self::from_proc_pid_cgroup(process::id())
	}

	/// Reads the control group of the given process ID and returns it.
	pub fn from_proc_pid_cgroup(pid: u32) -> Result<Self, Error<'static>> {
		let mut path = PathBuf::from("/proc");
		path.push(pid.to_string());
		path.push("cgroup");
		let file_contents = fs::read_to_string(&path).map_err(|e| Error::ReadProcCGroup(pid, e.into()))?;
		let Some(s) = file_contents.trim().strip_prefix("0::") else {
			return Err(Error::UnexpectedFormat(pid));
		};
		Ok(Self(PathBuf::from(s)))
	}

	/// Creates a [`CGroup`] from a path relative to the cgroup file system.
	pub fn from_cgroup_path(path: impl AsRef<Path>) -> Self {
		Self(PathBuf::from(path.as_ref()))
	}

	/// Returns this [`CGroup`] as a path relative to the cgroup file system.
	pub fn as_cgroup_path(&self) -> &Path {
		&self.0
	}

	/// Returns true if the cgroup was modified.
	///
	/// # Examples
	///
	/// ```
	/// use cg2tools::CGroup;
	///
	/// let mut cgroup = CGroup::from_cgroup_path("/a/b/c");
	/// assert_eq!(cgroup.append("d"), true);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/a/b/c/d"));
	/// assert_eq!(cgroup.append("/e"), true);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/e"));
	/// assert_eq!(cgroup.append("/e"), false);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/e"));
	/// ```
	pub fn append(&mut self, path: impl AsRef<Path>) -> bool {
		let new_path = self.0.join(path);
		if self.0 == new_path {
			return false;
		}
		self.0 = new_path;
		true
	}

	/// Returns the parent of this [`CGroup`] if there is one.
	pub fn parent(&self) -> Option<Self> {
		self.0.parent().map(Path::to_path_buf).map(Self)
	}

	/// Returns this [`CGroup`] as a [`CGroupBorrowed`], which has the methods that access the cgroup file system.
	pub fn as_borrowed(&self) -> CGroupBorrowed<'_> {
		CGroupBorrowed(&self.0)
	}
}

impl<'a> CGroupBorrowed<'a> {
	/// Returns the parent of this [`CGroupBorrowed`] if there is one.
	pub fn parent(self) -> Option<Self> {
		self.0.parent().map(Self)
	}

	fn cgroupfs_path(self) -> Result<PathBuf, Error<'a>> {
		Ok(Path::new("/sys/fs/cgroup").join(self.0.strip_prefix("/").map_err(|_| Error::NotAbsolute(self))?))
	}

	fn cgroupfs_path_if_exists(self) -> Result<Option<PathBuf>, Error<'a>> {
		let path = self.cgroupfs_path()?;
		Ok(path
			.try_exists()
			.map_err(|e| Error::CGroupFsIoError(self, e.into()))?
			.then_some(path))
	}

	/// Creates the CGroup on the filesystem if it doesn't exist yet. Returns true if it created it.
	pub fn create(self) -> Result<bool, Error<'a>> {
		let path = self.cgroupfs_path()?;
		let exists = path.try_exists().map_err(|e| Error::CGroupFsIoError(self, e.into()))?;
		if exists {
			// Nothing to do
			return Ok(false);
		}
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent).map_err(|e| Error::Create(self, e.into()))?;
		}
		match fs::create_dir(&path) {
			Ok(()) => Ok(true),
			Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
			Err(e) => Err(Error::Create(self, e.into())),
		}
	}

	/// Classifies the given process ID into this [`CGroup`].
	pub fn classify(self, pid: u32) -> Result<(), Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::NotFound(self));
		};
		path.push("cgroup.procs");
		let mut f = match File::options().append(true).open(&path) {
			Ok(f) => f,
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
				return Err(Error::AssignDenied(self));
			}
			Err(e) => return Err(Error::Assign(self, pid, e.into())),
		};
		match write!(&mut f, "{}", pid) {
			Ok(()) => Ok(()),
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(Error::DetachDenied),
			Err(e) => Err(Error::Assign(self, pid, e.into())),
		}
	}

	/// Classifies the current process into this [`CGroup`].
	pub fn classify_current(self) -> Result<(), Error<'a>> {
		self.classify(process::id())
	}

	/// Loads the controllers enabled for this [`CGroup`].
	pub fn controllers(self) -> Result<Vec<String>, Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::NotFound(self));
		};
		path.push("cgroup.controllers");
		let mut f = match File::options().read(true).open(&path) {
			Ok(f) => f,
			Err(e) => return Err(Error::LoadControllers(self, e.into())),
		};
		let mut contents = String::new();
		f.read_to_string(&mut contents)
			.map_err(|e| Error::LoadControllers(self, e.into()))?;
		Ok(contents.split_whitespace().map(ToString::to_string).collect())
	}

	/// Returns whether the cgroup directly owns any processes.
	pub fn has_processes(self) -> Result<bool, Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::NotFound(self));
		};
		path.push("cgroup.procs");
		let mut f = match File::options().read(true).open(&path) {
			Ok(f) => f,
			Err(e) => return Err(Error::LoadProcesses(self, e.into())),
		};
		let mut contents = String::new();
		f.read_to_string(&mut contents)
			.map_err(|e| Error::LoadProcesses(self, e.into()))?;
		Ok(!contents.trim().is_empty())
	}

	/// Allow children of the current [`CGroup`] to set restrictions on the given controllers.
	///
	/// Returns the groups where it enabled the controller, topmost first. The last one is always `self`, even if the controller was already enabled there.
	pub fn enable_subtree_control(self, controller: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let mut enabled = self.enable_controller(controller)?;
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::NotFound(self));
		};
		path.push("cgroup.subtree_control");
		let mut f = match File::options().append(true).open(&path) {
			Ok(f) => f,
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
				return Err(Error::SubtreeControlDenied(self));
			}
			Err(e) => return Err(Error::OpenSubtreeControl(self, e.into())),
		};
		// It seems that this needs to be written as one chunk
		let str_to_write = format!("+{controller}");
		match write!(&mut f, "{str_to_write}") {
			Ok(()) => {
				enabled.push(self);
				Ok(enabled)
			}
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
				Err(Error::EnableControllerDenied(self, controller))
			}
			Err(e) => Err(Error::WriteSubtreeControl(self, e.into())),
		}
	}

	/// Allow the current [`CGroup`] to set restrictions on the given controllers.
	///
	/// Returns the groups where the controller was newly enabled for their children, topmost first.
	pub fn enable_controller(self, controller: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let current_controllers = self.controllers()?;
		if current_controllers.iter().any(|c| c == controller) {
			// Nothing to do
			return Ok(Vec::new());
		}
		let Some(parent) = self.parent() else {
			return Err(Error::ControllerUnavailable(controller));
		};
		parent.enable_subtree_control(controller)
	}

	/// Allow the current [`CGroup`] to set the given restriction.
	///
	/// Returns the groups where the controller was newly enabled for their children, topmost first.
	pub fn enable_controller_for_restriction(self, key: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let controller = key.split_once('.').ok_or(Error::InvalidRestriction(key))?.0;
		self.enable_controller(controller)
	}

	/// Sets a restriction based on the key (file name, like "cpu.max") and value (like "90000 100000").
	///
	/// See <https://docs.kernel.org/admin-guide/cgroup-v2.html>
	pub fn set_restriction(self, key: &'a str, value: &str) -> Result<(), Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::NotFound(self));
		};
		path.push(key);
		let mut f = match File::options().write(true).open(&path) {
			Ok(f) => f,
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
				return Err(Error::RestrictionDenied(self, key));
			}
			Err(e) if e.kind() == io::ErrorKind::NotFound => {
				return Err(Error::RestrictionUnavailable(self, key));
			}
			Err(e) => return Err(Error::OpenRestriction(e.into())),
		};
		match write!(&mut f, "{}", value) {
			Ok(()) => Ok(()),
			Err(e) => Err(Error::WriteRestriction(self, key, e.into())),
		}
	}
}

impl AsRef<Path> for CGroup {
	fn as_ref(&self) -> &Path {
		&self.0
	}
}

impl fmt::Display for CGroup {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
		self.0.display().fmt(f)
	}
}

impl fmt::Display for CGroupBorrowed<'_> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
		self.0.display().fmt(f)
	}
}
