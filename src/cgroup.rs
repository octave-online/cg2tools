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
use crate::Operation;
use std::fmt;
use std::fs;
use std::fs::File;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process;

/// Where cgroups v2 is mounted. Making one checks nothing: the methods of a [`CGroup`] do the check.
#[derive(Debug, Clone, Default)]
pub struct CGroupFs {
	/// If None, the default mount point, /sys/fs/cgroup.
	mount_point: Option<PathBuf>,
}

/// A control group that may or may not exist on disk, and the [`CGroupFs`] it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CGroup<'a> {
	mount_point: &'a Path,
	path: PathBuf,
}

/// A borrowed [`CGroup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CGroupBorrowed<'a> {
	path: &'a Path,
	mount_point: &'a Path,
}

impl CGroupFs {
	/// Creates a [`CGroupFs`] for cgroups v2 mounted at `dir`. It must be the top of the mount, because the paths of groups start there.
	pub fn from_mount_point(dir: impl Into<PathBuf>) -> Self {
		Self {
			mount_point: Some(dir.into()),
		}
	}

	/// Reads the control group of the current process and returns it.
	pub fn cgroup_for_current_process(&self) -> Result<CGroup<'_>, Error<'static>> {
		self.cgroup_for_process_id(process::id())
	}

	/// Reads the control group of the given process ID and returns it.
	pub fn cgroup_for_process_id(&self, pid: u32) -> Result<CGroup<'_>, Error<'static>> {
		let mut path = PathBuf::from("/proc");
		path.push(pid.to_string());
		path.push("cgroup");
		let file_contents = match fs::read_to_string(&path) {
			Ok(s) => s,
			Err(e) => {
				// The file is also missing if /proc isn't mounted or the kernel has no cgroups. Then the process does exist.
				let process_dir = PathBuf::from("/proc").join(pid.to_string());
				if Path::new("/proc/self").exists() && !process_dir.exists() {
					return Err(Error::ProcessNotFound(pid));
				}
				return Err(Error::ReadProcCGroup(pid, e.into()));
			}
		};
		let Some(s) = parse_proc_cgroup(&file_contents) else {
			return Err(Error::NoV2Group(pid));
		};
		Ok(CGroup {
			mount_point: self.mount_point_path(),
			path: PathBuf::from(s),
		})
	}

	/// Creates a [`CGroup`] from a path relative to the cgroup file system.
	///
	/// `.` and `..` are resolved, so "/a/b/../c" is "/a/c". A `..` above the root is kept, so "/../c" is accepted here, but the methods that use the file system refuse it.
	pub fn cgroup_for_path(&self, path: impl AsRef<Path>) -> CGroup<'_> {
		CGroup {
			mount_point: self.mount_point_path(),
			path: normalize(path.as_ref()),
		}
	}

	fn mount_point_path(&self) -> &Path {
		self.mount_point.as_deref().unwrap_or(Path::new("/sys/fs/cgroup"))
	}
}

impl<'a> CGroup<'a> {
	/// Returns this [`CGroup`] as a path relative to the cgroup file system.
	pub fn as_cgroup_path(&self) -> &Path {
		&self.path
	}

	/// Appends a path, resolving `.` and `..`, and returns true if the cgroup was modified. An empty path, or one that leads to the same group, changes nothing.
	///
	/// A `..` above the root is accepted here, but the methods that use the file system refuse it.
	///
	/// # Examples
	///
	/// ```
	/// use cg2tools::CGroupFs;
	///
	/// let cgroup_fs = CGroupFs::default();
	/// let mut cgroup = cgroup_fs.cgroup_for_path("/a/b/c");
	/// assert_eq!(cgroup.append("d"), true);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/a/b/c/d"));
	/// assert_eq!(cgroup.append("../e"), true);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/a/b/c/e"));
	/// assert_eq!(cgroup.append("."), false);
	/// assert_eq!(cgroup.append(""), false);
	/// assert_eq!(cgroup.append("/e"), true);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/e"));
	/// assert_eq!(cgroup.append("/e"), false);
	/// assert_eq!(cgroup.as_cgroup_path().to_str(), Some("/e"));
	/// ```
	pub fn append(&mut self, path: impl AsRef<Path>) -> bool {
		let new_path = normalize(&self.path.join(path));
		if self.path == new_path {
			return false;
		}
		self.path = new_path;
		true
	}

	/// Returns the parent of this [`CGroup`] if there is one. A path that ends in `..` has no parent, because the parent of "/.." isn't "/".
	pub fn parent(&self) -> Option<Self> {
		self.path.file_name()?;
		let path = self.path.parent()?.to_path_buf();
		Some(Self {
			mount_point: self.mount_point,
			path,
		})
	}

	/// Returns this [`CGroup`] as a [`CGroupBorrowed`], which has the methods that access the cgroup file system.
	pub fn as_borrowed(&self) -> CGroupBorrowed<'_> {
		CGroupBorrowed {
			path: &self.path,
			mount_point: self.mount_point,
		}
	}
}

#[cfg(feature = "implicit_cgroupfs")]
static IMPLICIT_CGROUPFS: CGroupFs = CGroupFs { mount_point: None };

#[cfg(feature = "implicit_cgroupfs")]
impl CGroup<'static> {
	/// Like [`CGroupFs::cgroup_for_current_process`], for cgroups v2 mounted at /sys/fs/cgroup. Needs the default feature `implicit_cgroupfs`.
	pub fn current() -> Result<Self, Error<'static>> {
		IMPLICIT_CGROUPFS.cgroup_for_current_process()
	}

	/// Like [`CGroupFs::cgroup_for_process_id`], for cgroups v2 mounted at /sys/fs/cgroup. Needs the default feature `implicit_cgroupfs`.
	pub fn from_proc_pid_cgroup(pid: u32) -> Result<Self, Error<'static>> {
		IMPLICIT_CGROUPFS.cgroup_for_process_id(pid)
	}

	/// Like [`CGroupFs::cgroup_for_path`], for cgroups v2 mounted at /sys/fs/cgroup. Needs the default feature `implicit_cgroupfs`.
	pub fn from_cgroup_path(path: impl AsRef<Path>) -> Self {
		IMPLICIT_CGROUPFS.cgroup_for_path(path)
	}
}

impl<'a> CGroupBorrowed<'a> {
	/// Returns this [`CGroupBorrowed`] as a path relative to the cgroup file system.
	pub fn as_cgroup_path(self) -> &'a Path {
		self.path
	}

	/// Returns the parent of this [`CGroupBorrowed`] if there is one. A path that ends in `..` has no parent, because the parent of "/.." isn't "/".
	pub fn parent(self) -> Option<Self> {
		self.path.file_name()?;
		self.path.parent().map(|path| Self {
			path,
			mount_point: self.mount_point,
		})
	}

	fn cgroupfs_path(self) -> Result<PathBuf, Error<'a>> {
		let relative = self.path.strip_prefix("/").map_err(|_| Error::NotAbsolute(self))?;
		if relative.starts_with("..") {
			return Err(Error::OutsideRoot(self));
		}
		let root = self.mount_point;
		let mounted = looks_like_v2_mount(root).map_err(|e| {
			CGroupBorrowed {
				path: Path::new("/"),
				mount_point: root,
			}
			.io_error(Operation::Read("cgroup.controllers"), e)
		})?;
		if !mounted {
			return Err(Error::NotMounted(root));
		}
		Ok(root.join(relative))
	}

	/// Returns what an error should name if `operation` fails on this group's directory: the parent, and this group's name. Without a parent or a usable name, that's this group and ".".
	fn locate(self, operation: fn(&'a str) -> Operation<'a>) -> (Self, Operation<'a>) {
		match (self.parent(), self.path.file_name().and_then(|name| name.to_str())) {
			(Some(parent), Some(name)) => (parent, operation(name)),
			_ => (self, operation(".")),
		}
	}

	fn io_error(self, operation: Operation<'a>, e: io::Error) -> Error<'a> {
		match (e.kind(), operation) {
			(io::ErrorKind::PermissionDenied, _) => Error::GroupPermissionDenied(self, operation),
			(io::ErrorKind::WouldBlock, Operation::Create(name)) => Error::GroupLimitReached(self, name),
			_ if e.raw_os_error() == Some(libc::EOPNOTSUPP) => Error::InvalidGroupType(self, operation),
			_ => Error::Io(self, operation, e.into()),
		}
	}

	fn cgroupfs_path_if_exists(self) -> Result<Option<PathBuf>, Error<'a>> {
		let path = self.cgroupfs_path()?;
		let (group, operation) = self.locate(Operation::Lookup);
		Ok(path
			.try_exists()
			.map_err(|e| group.io_error(operation, e))?
			.then_some(path))
	}

	/// Creates the CGroup on the filesystem if it doesn't exist yet. Returns true if it created it.
	pub fn create(self) -> Result<bool, Error<'a>> {
		let path = self.cgroupfs_path()?;
		let (group, operation) = self.locate(Operation::Lookup);
		let exists = path.try_exists().map_err(|e| group.io_error(operation, e))?;
		if exists {
			// Nothing to do
			return Ok(false);
		}
		if let Some(parent) = self.parent() {
			parent.create()?;
		}
		match fs::create_dir(&path) {
			Ok(()) => Ok(true),
			Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
			Err(e) => {
				let (group, operation) = self.locate(Operation::Create);
				Err(group.io_error(operation, e))
			}
		}
	}

	/// Classifies the given process ID into this [`CGroup`].
	pub fn classify(self, pid: u32) -> Result<(), Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		path.push("cgroup.procs");
		let mut f = File::options()
			.append(true)
			.open(&path)
			.map_err(|e| self.io_error(Operation::Write("cgroup.procs"), e))?;
		match write!(&mut f, "{}", pid) {
			Ok(()) => Ok(()),
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(Error::MovePermissionDenied(self, pid)),
			Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::OutsideNamespace(self, pid)),
			Err(e) if e.kind() == io::ErrorKind::ResourceBusy => Err(Error::GroupHasControllers(self)),
			Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Err(Error::ProcessNotFound(pid)),
			Err(e) => Err(self.io_error(Operation::Write("cgroup.procs"), e)),
		}
	}

	/// Classifies the current process into this [`CGroup`].
	pub fn classify_current(self) -> Result<(), Error<'a>> {
		self.classify(process::id())
	}

	/// Loads the controllers enabled for this [`CGroup`].
	pub fn controllers(self) -> Result<Vec<String>, Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		path.push("cgroup.controllers");
		let mut f = File::options()
			.read(true)
			.open(&path)
			.map_err(|e| self.io_error(Operation::Read("cgroup.controllers"), e))?;
		let mut contents = String::new();
		f.read_to_string(&mut contents)
			.map_err(|e| self.io_error(Operation::Read("cgroup.controllers"), e))?;
		Ok(contents.split_whitespace().map(ToString::to_string).collect())
	}

	/// Returns whether the cgroup directly owns any processes.
	pub fn has_processes(self) -> Result<bool, Error<'a>> {
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		path.push("cgroup.procs");
		let mut f = File::options()
			.read(true)
			.open(&path)
			.map_err(|e| self.io_error(Operation::Read("cgroup.procs"), e))?;
		let mut contents = String::new();
		f.read_to_string(&mut contents)
			.map_err(|e| self.io_error(Operation::Read("cgroup.procs"), e))?;
		Ok(!contents.trim().is_empty())
	}

	/// Allow children of the current [`CGroup`] to set restrictions on the given controllers.
	///
	/// Returns the groups where it enabled the controller, topmost first. The last one is always `self`, even if the controller was already enabled there.
	pub fn enable_subtree_control(self, controller: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let mut enabled = self.enable_controller(controller)?;
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		path.push("cgroup.subtree_control");
		let mut f = File::options()
			.append(true)
			.open(&path)
			.map_err(|e| self.io_error(Operation::Enable(controller), e))?;
		// It seems that this needs to be written as one chunk
		let str_to_write = format!("+{controller}");
		match write!(&mut f, "{str_to_write}") {
			Ok(()) => {
				enabled.push(self);
				Ok(enabled)
			}
			Err(e) if e.kind() == io::ErrorKind::ResourceBusy => Err(Error::GroupHasProcesses(self, controller)),
			Err(e) => Err(self.io_error(Operation::Enable(controller), e)),
		}
	}

	/// Allow the current [`CGroup`] to set restrictions on the given controllers.
	///
	/// Returns the groups where the controller was newly enabled for their children, topmost first.
	pub fn enable_controller(self, controller: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let current_controllers = self.controllers()?;
		if current_controllers.iter().any(|c| c == controller) {
			// The kernel lists a controller before it has created its files. If another process is enabling it right now, writing an empty line waits for that, and changes nothing. Errors don't matter, because the controller is already enabled; for example, the file system can be read-only.
			let path = self.cgroupfs_path()?.join("cgroup.subtree_control");
			let _ = File::options()
				.append(true)
				.open(path)
				.and_then(|mut f| f.write_all(b"\n"));
			return Ok(Vec::new());
		}
		let Some(parent) = self.parent() else {
			return Err(Error::ControllerUnavailable(controller));
		};
		parent.enable_subtree_control(controller)
	}

	/// Allow the current [`CGroup`] to set the given restriction.
	///
	/// Nothing is enabled if the restriction's file already exists in this group.
	///
	/// Returns the groups where the controller was newly enabled for their children, topmost first.
	pub fn enable_controller_for_restriction(self, key: &'a str) -> Result<Vec<CGroupBorrowed<'a>>, Error<'a>> {
		let controller = controller_of(key)?;
		let Some(path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		// Files such as cgroup.max.depth and cpu.pressure exist without a controller.
		let exists = path
			.join(key)
			.try_exists()
			.map_err(|e| self.io_error(Operation::Read(key), e))?;
		if exists {
			return Ok(Vec::new());
		}
		self.enable_controller(controller)
	}

	/// Sets a restriction based on the key (file name, like "cpu.max") and value (like "90000 100000").
	///
	/// The kernel decides what an empty value means. It takes an empty memory limit as 0; to remove a limit, set it to "max".
	///
	/// See <https://docs.kernel.org/admin-guide/cgroup-v2.html>
	pub fn set_restriction(self, key: &'a str, value: &'a str) -> Result<(), Error<'a>> {
		controller_of(key)?;
		let Some(mut path) = self.cgroupfs_path_if_exists()? else {
			return Err(Error::GroupNotFound(self));
		};
		path.push(key);
		let mut f = match File::options().write(true).open(&path) {
			Ok(f) => f,
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied && readonly(&path) => {
				return Err(Error::ReadOnlyRestriction(key));
			}
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
				return Err(Error::RestrictionPermissionDenied(self, key));
			}
			Err(e) if e.kind() == io::ErrorKind::NotFound => {
				return Err(Error::RestrictionUnavailable(self, key));
			}
			Err(e) => return Err(Error::Io(self, Operation::Write(key), e.into())),
		};
		// A write of zero bytes does nothing, so an empty value is written as an empty line.
		let text = if value.is_empty() { "\n" } else { value };
		match write!(&mut f, "{}", text) {
			Ok(()) => Ok(()),
			Err(e)
				if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput)
					&& readonly(&path) =>
			{
				Err(Error::ReadOnlyRestriction(key))
			}
			Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(Error::RestrictionPermissionDenied(self, key)),
			Err(e) if e.kind() == io::ErrorKind::InvalidInput || e.raw_os_error() == Some(libc::ERANGE) => {
				Err(Error::InvalidRestrictionValue(key, value))
			}
			Err(e) => Err(Error::Io(self, Operation::Write(key), e.into())),
		}
	}
}

/// Returns the controller of a restriction key such as "memory.max". The key must not contain "/", and both parts around the first "." must be non-empty, so that the file stays in the group.
fn controller_of(key: &str) -> Result<&str, Error<'_>> {
	let (controller, restriction) = key.split_once('.').ok_or(Error::InvalidRestriction(key))?;
	if key.contains('/') || controller.is_empty() || restriction.is_empty() {
		return Err(Error::InvalidRestriction(key));
	}
	Ok(controller)
}

/// Returns true if the file has no write permission bits, so that no one can write it. Only called after a failed write.
fn readonly(path: &Path) -> bool {
	fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
}

/// Resolves `.` and `..` by name. This is correct because the cgroup file system has no symbolic links. A `..` above the root is kept, as the kernel does in /proc/PID/cgroup.
fn normalize(path: &Path) -> PathBuf {
	let mut out = PathBuf::new();
	for component in path.components() {
		match component {
			Component::CurDir => (),
			Component::ParentDir if out.file_name().is_some() => {
				out.pop();
			}
			other => out.push(other),
		}
	}
	out
}

/// Returns the path of the cgroups v2 line in the contents of /proc/PID/cgroup. Lines are split at "\n", not trimmed or split with `lines()`, because a group's name can end in whitespace but can't contain a newline.
fn parse_proc_cgroup(contents: &str) -> Option<&str> {
	contents.split('\n').find_map(|line| line.strip_prefix("0::"))
}

/// Returns false if `dir` isn't on cgroups v2, where every directory has cgroup.controllers. True is only a hint, because the file system type isn't checked.
fn looks_like_v2_mount(dir: &Path) -> io::Result<bool> {
	dir.join("cgroup.controllers").try_exists()
}

impl AsRef<Path> for CGroup<'_> {
	fn as_ref(&self) -> &Path {
		&self.path
	}
}

impl fmt::Display for CGroup<'_> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
		self.path.display().fmt(f)
	}
}

impl fmt::Display for CGroupBorrowed<'_> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
		self.path.display().fmt(f)
	}
}

#[cfg(test)]
mod tests {
	use super::looks_like_v2_mount;
	use super::parse_proc_cgroup;
	#[cfg(feature = "implicit_cgroupfs")]
	use super::CGroup;
	use crate::CGroupFs;
	use std::fs;
	use std::path::Path;
	use std::path::PathBuf;
	#[cfg(feature = "implicit_cgroupfs")]
	use std::process;

	static CGROUPFS: CGroupFs = CGroupFs { mount_point: None };

	#[test]
	fn relative_path_is_not_absolute() {
		let cgroup = CGROUPFS.cgroup_for_path("relative");
		let e = cgroup.as_borrowed().controllers().unwrap_err();
		assert_eq!(e.to_string(), "control group relative is not an absolute path");
	}

	#[test]
	fn restriction_without_restriction_name_is_invalid() {
		let cgroup = CGROUPFS.cgroup_for_path("/a");
		let e = cgroup
			.as_borrowed()
			.enable_controller_for_restriction("memory")
			.unwrap_err();
		assert_eq!(
			e.to_string(),
			"restriction memory is not of the form CONTROLLER.RESTRICTION"
		);
	}

	#[test]
	fn process_above_highest_pid_does_not_exist() {
		let e = CGROUPFS.cgroup_for_process_id(4194305).unwrap_err();
		assert_eq!(e.to_string(), "process 4194305 does not exist");
	}

	#[test]
	fn dot_and_empty_components_are_resolved() {
		assert_eq!(
			CGROUPFS.cgroup_for_path("/a//b/./c/").as_cgroup_path().to_str(),
			Some("/a/b/c")
		);
	}

	#[test]
	fn dot_dot_is_resolved_by_name() {
		assert_eq!(
			CGROUPFS.cgroup_for_path("/a/main/../b").as_cgroup_path(),
			Path::new("/a/b")
		);
	}

	#[test]
	fn dot_dot_above_root_is_kept() {
		assert_eq!(
			CGROUPFS.cgroup_for_path("/a/../../x").as_cgroup_path(),
			Path::new("/../x")
		);
		assert_eq!(
			CGROUPFS.cgroup_for_path("a/../../x").as_cgroup_path(),
			Path::new("../x")
		);
	}

	#[test]
	fn append_reports_no_change_for_empty_dot_and_own_name() {
		let mut cgroup = CGROUPFS.cgroup_for_path("/a/b");
		assert!(!cgroup.append(""));
		assert!(!cgroup.append("."));
		assert!(!cgroup.append("../b"));
		assert_eq!(cgroup.as_cgroup_path(), Path::new("/a/b"));
	}

	#[test]
	fn parent_of_dot_dot_is_not_root() {
		let parent = CGROUPFS.cgroup_for_path("/../x").parent().unwrap();
		assert_eq!(parent.as_cgroup_path(), Path::new("/.."));
		assert_eq!(CGROUPFS.cgroup_for_path("/..").parent(), None);
		let group = CGROUPFS.cgroup_for_path("/../x");
		assert_eq!(group.as_borrowed().as_cgroup_path(), Path::new("/../x"));
	}

	#[test]
	fn outside_root_is_explained() {
		let cgroup = CGROUPFS.cgroup_for_path("/../b");
		let e = cgroup.as_borrowed().controllers().unwrap_err();
		assert_eq!(
			e.to_string(),
			"control group /../b is outside the root group; check its name and, if the name is relative, the current group in /proc/self/cgroup"
		);
	}

	#[test]
	fn parse_proc_cgroup_finds_v2_line() {
		assert_eq!(parse_proc_cgroup("0::/a/b\n"), Some("/a/b"));
	}

	#[test]
	fn parse_proc_cgroup_skips_v1_lines() {
		assert_eq!(parse_proc_cgroup("1:cpu:/x\n0::/a/b\n12:memory:/y\n"), Some("/a/b"));
	}

	#[test]
	fn parse_proc_cgroup_keeps_trailing_space_in_name() {
		assert_eq!(parse_proc_cgroup("0::/a/b \n"), Some("/a/b "));
	}

	#[test]
	fn parse_proc_cgroup_ignores_zero_colons_inside_v1_path() {
		assert_eq!(parse_proc_cgroup("1:cpu:/0::/x\n0::/a\n"), Some("/a"));
	}

	#[test]
	fn parse_proc_cgroup_without_v2_line_is_none() {
		assert_eq!(parse_proc_cgroup("1:cpu:/a\n2:memory:/b\n"), None);
	}

	#[test]
	fn looks_like_v2_mount_checks_for_controllers_file() {
		let dir = std::env::temp_dir().join(format!("cg2tools-test-{}", std::process::id()));
		// Unlike create_dir_all, this fails if anything is already at the path, even a symlink, so the test never writes through a path that someone else prepared.
		fs::create_dir(&dir).unwrap();
		let before = looks_like_v2_mount(&dir);
		fs::write(dir.join("cgroup.controllers"), "").unwrap();
		let after = looks_like_v2_mount(&dir);
		fs::remove_dir_all(&dir).unwrap();
		assert!(!before.unwrap());
		assert!(after.unwrap());
	}

	fn restriction_stand_in(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("cg2tools-{name}-{}", std::process::id()));
		fs::create_dir(&dir).unwrap();
		fs::write(dir.join("cgroup.controllers"), "cpu memory cpuset\n").unwrap();
		fs::create_dir(dir.join("a")).unwrap();
		dir
	}

	#[test]
	fn empty_restriction_value_writes_a_newline() {
		let dir = restriction_stand_in("empty-value");
		fs::write(dir.join("a/memory.high"), "").unwrap();
		let cgroupfs = CGroupFs::from_mount_point(&dir);
		let group = cgroupfs.cgroup_for_path("/a");
		let result = group.as_borrowed().set_restriction("memory.high", "");
		let contents = fs::read_to_string(dir.join("a/memory.high")).unwrap();
		fs::remove_dir_all(&dir).unwrap();
		result.unwrap();
		assert_eq!(contents, "\n");
	}

	#[test]
	fn keys_that_leave_the_group_are_refused() {
		let dir = restriction_stand_in("key-names");
		fs::write(dir.join("a/memory.max"), "64M").unwrap();
		let outside = dir.join("outside.max");
		fs::write(&outside, "64M").unwrap();
		let absolute = outside.display().to_string();
		let keys = ["../other/memory.max", absolute.as_str(), ".", "..", "memory.", ".max"];
		let cgroupfs = CGroupFs::from_mount_point(&dir);
		let group = cgroupfs.cgroup_for_path("/a");
		let enabled: Vec<String> = keys
			.iter()
			.map(|key| {
				group
					.as_borrowed()
					.enable_controller_for_restriction(key)
					.unwrap_err()
					.to_string()
			})
			.collect();
		let set: Vec<String> = keys
			.iter()
			.map(|key| group.as_borrowed().set_restriction(key, "1").unwrap_err().to_string())
			.collect();
		let contents = fs::read_to_string(dir.join("a/memory.max")).unwrap();
		let outside_contents = fs::read_to_string(&outside).unwrap();
		let other_exists = dir.join("other").exists();
		fs::remove_dir_all(&dir).unwrap();
		let expected: Vec<String> = keys
			.iter()
			.map(|key| format!("restriction {key} is not of the form CONTROLLER.RESTRICTION"))
			.collect();
		assert_eq!(enabled, expected);
		assert_eq!(set, expected);
		assert_eq!(contents, "64M");
		assert_eq!(outside_contents, "64M");
		assert!(!other_exists);
	}

	#[test]
	fn unreadable_restriction_file_names_the_key() {
		let dir = restriction_stand_in("long-key");
		let key = format!("memory.{}", "x".repeat(300));
		let cgroupfs = CGroupFs::from_mount_point(&dir);
		let group = cgroupfs.cgroup_for_path("/a");
		let result = group.as_borrowed().enable_controller_for_restriction(&key);
		fs::remove_dir_all(&dir).unwrap();
		assert_eq!(
			result.unwrap_err().to_string(),
			format!("unexpected error when reading {key} in control group /a: File name too long (os error 36)")
		);
	}

	#[test]
	fn mount_point_is_kept_and_reported_when_not_mounted() {
		let text =
			"cgroups v2 is not mounted at /cg2-no-such-dir; this system may use cgroups v1, or mount v2 somewhere else (see --cgroupfs-mount-point)";
		let cgroupfs = CGroupFs::from_mount_point("/cg2-no-such-dir");
		let group = cgroupfs.cgroup_for_path("/a/b");
		assert_eq!(group.as_borrowed().controllers().unwrap_err().to_string(), text);
		let mut appended = group.clone();
		appended.append("c");
		assert_eq!(appended.as_borrowed().controllers().unwrap_err().to_string(), text);
		let parent = group.parent().unwrap();
		assert_eq!(parent.as_borrowed().controllers().unwrap_err().to_string(), text);
		assert_eq!(group.clone().as_borrowed().controllers().unwrap_err().to_string(), text);
		let borrowed_parent = group.as_borrowed().parent().unwrap();
		assert_eq!(borrowed_parent.controllers().unwrap_err().to_string(), text);
	}

	#[test]
	fn mount_point_takes_part_in_equality() {
		let plain = CGROUPFS.cgroup_for_path("/a");
		assert_eq!(
			CGroupFs::from_mount_point("/sys/fs/cgroup").cgroup_for_path("/a"),
			plain
		);
		assert_ne!(
			CGroupFs::from_mount_point("/cg2-no-such-dir").cgroup_for_path("/a"),
			plain
		);
	}

	#[cfg(feature = "implicit_cgroupfs")]
	#[test]
	fn implicit_constructors_match_default_cgroupfs() {
		let default = CGroupFs::default();
		assert_eq!(CGroup::from_cgroup_path("/a/../b"), default.cgroup_for_path("/a/../b"));
		assert_eq!(CGroup::current().ok(), default.cgroup_for_current_process().ok());
		assert_eq!(
			CGroup::from_proc_pid_cgroup(process::id()).ok(),
			default.cgroup_for_process_id(process::id()).ok()
		);
	}
}
