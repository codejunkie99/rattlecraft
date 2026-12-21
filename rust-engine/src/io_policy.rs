//! File-system policy for one session.
//!
//! Every engine command that reads or writes a file calls [`IoPolicy`]. An
//! unrestricted policy resolves paths as the operating system does. A confined
//! policy has one read root and one write root, and it rejects each path outside
//! these roots. The check covers paths from command parameters, default paths,
//! paths in replayed actions, `..` components and symbolic links.
//!
//! Writes are atomic: the policy writes a temporary file in the target directory
//! and then renames it. A crash does not leave a partial file, and a symbolic link
//! at the target path is replaced instead of followed.
//!
//! A web page has no file system. There the policy keeps the files in the memory, see
//! [`crate::studio5::memory_files`].

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::studio5::clock::{self, IN_BROWSER};
use crate::studio5::memory_files;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Read and write limits for the file commands of one session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IoPolicy {
    read_root: Option<PathBuf>,
    write_root: Option<PathBuf>,
}

impl IoPolicy {
    /// A policy without roots, for the desktop application and the CLI.
    pub fn unrestricted() -> Self {
        Self::default()
    }

    /// A policy that limits reads to `read_root` and writes to `write_root`.
    /// Both roots must be absolute paths of directories that exist.
    pub fn confined(read_root: &Path, write_root: &Path) -> Result<Self, String> {
        Ok(Self {
            read_root: Some(canonical_root(read_root)?),
            write_root: Some(canonical_root(write_root)?),
        })
    }

    pub fn is_confined(&self) -> bool {
        self.read_root.is_some() || self.write_root.is_some()
    }

    pub fn read_root(&self) -> Option<&Path> {
        self.read_root.as_deref()
    }

    pub fn write_root(&self) -> Option<&Path> {
        self.write_root.as_deref()
    }

    /// Returns true when a command may start another program, for example `lp`.
    /// A confined session never starts another program.
    pub fn allows_external_process(&self) -> bool {
        !IN_BROWSER && !self.is_confined()
    }

    /// The error text for a command that needs another program and cannot start it.
    pub fn external_process_error(&self) -> &'static str {
        if IN_BROWSER { "Other programs are not available in the browser" } else { "This session cannot start other programs" }
    }

    /// Checks a path that the caller wants to read, and returns the path to use.
    pub fn resolve_read(&self, path: impl AsRef<Path>) -> Result<PathBuf, String> {
        match &self.read_root {
            None => Ok(path.as_ref().to_path_buf()),
            Some(root) => resolve_inside(path.as_ref(), root),
        }
    }

    /// Checks a path that the caller wants to write, and returns the path to use.
    pub fn resolve_write(&self, path: impl AsRef<Path>) -> Result<PathBuf, String> {
        match &self.write_root {
            None => Ok(path.as_ref().to_path_buf()),
            Some(root) => resolve_inside(path.as_ref(), root),
        }
    }

    pub fn read(&self, path: impl AsRef<Path>) -> Result<Vec<u8>, String> {
        let p = self.resolve_read(path)?;
        if IN_BROWSER {
            return memory_files::read(&p);
        }
        fs::read(&p).map_err(|e| format!("Cannot read {}: {e}", p.display()))
    }

    pub fn read_to_string(&self, path: impl AsRef<Path>) -> Result<String, String> {
        let p = self.resolve_read(path)?;
        if IN_BROWSER {
            return String::from_utf8(memory_files::read(&p)?).map_err(|e| format!("Cannot read {}: {e}", p.display()));
        }
        fs::read_to_string(&p).map_err(|e| format!("Cannot read {}: {e}", p.display()))
    }

    /// Lists the files and directories in `path`, sorted by name.
    pub fn read_dir(&self, path: impl AsRef<Path>) -> Result<Vec<PathBuf>, String> {
        let p = self.resolve_read(path)?;
        if IN_BROWSER {
            return memory_files::read_dir(&p);
        }
        let entries = fs::read_dir(&p).map_err(|e| format!("Cannot list {}: {e}", p.display()))?;
        let mut out = Vec::new();
        for entry in entries {
            out.push(entry.map_err(|e| format!("Cannot list {}: {e}", p.display()))?.path());
        }
        out.sort();
        Ok(out)
    }

    /// Writes `bytes` to `path` atomically and creates missing parent directories.
    /// Returns the path that the policy wrote.
    pub fn write(&self, path: impl AsRef<Path>, bytes: &[u8]) -> Result<PathBuf, String> {
        let target = self.resolve_write(path)?;
        if IN_BROWSER {
            return memory_files::write(&target, bytes);
        }
        let name = target
            .file_name()
            .ok_or_else(|| format!("Cannot write {}: the path has no file name", target.display()))?
            .to_os_string();
        let parent = match target.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        fs::create_dir_all(&parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        if let Some(root) = &self.write_root {
            // Check again after the directories exist, because a link can change the location.
            let real = fs::canonicalize(&parent).map_err(|e| format!("Cannot resolve {}: {e}", parent.display()))?;
            if !real.starts_with(root) {
                return Err(denied(&target, root));
            }
        }
        if target.is_dir() {
            return Err(format!("Cannot write {}: the path is a directory", target.display()));
        }
        let mut temp_name = std::ffi::OsString::from(".");
        temp_name.push(&name);
        temp_name.push(format!(
            ".{}-{}.tmp",
            clock::process_id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = parent.join(temp_name);
        let result = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut f| f.write_all(bytes).and_then(|()| f.flush()))
            .and_then(|()| fs::rename(&temp, &target));
        if let Err(e) = result {
            let _ = fs::remove_file(&temp);
            return Err(format!("Cannot write {}: {e}", target.display()));
        }
        Ok(target)
    }

    pub fn create_dir_all(&self, path: impl AsRef<Path>) -> Result<PathBuf, String> {
        let p = self.resolve_write(path)?;
        if IN_BROWSER {
            // A folder in the memory exists when it has a file.
            return Ok(p);
        }
        fs::create_dir_all(&p).map_err(|e| format!("Cannot create {}: {e}", p.display()))?;
        Ok(p)
    }

    pub fn remove_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = self.resolve_write(path)?;
        if IN_BROWSER {
            return memory_files::remove(&p);
        }
        fs::remove_file(&p).map_err(|e| format!("Cannot remove {}: {e}", p.display()))
    }

    /// The location for a file when the caller gives no path. A confined policy uses
    /// the write root. An unrestricted policy uses the temporary directory of the system.
    pub fn default_output(&self, file_name: &str) -> PathBuf {
        match &self.write_root {
            Some(root) => root.join(file_name),
            None => clock::output_dir().join(file_name),
        }
    }
}

fn denied(path: &Path, root: &Path) -> String {
    format!("Access denied: {} is outside the allowed root {}", path.display(), root.display())
}

fn canonical_root(root: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err(format!("The root {} must be an absolute path", root.display()));
    }
    let real = fs::canonicalize(root).map_err(|e| format!("Cannot use the root {}: {e}", root.display()))?;
    if !real.is_dir() {
        return Err(format!("The root {} is not a directory", root.display()));
    }
    Ok(real)
}

/// Resolves `path` against `root`. The part of the path that exists is resolved with
/// all its links. The part that does not exist must contain only plain names.
fn resolve_inside(path: &Path, root: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    let mut resolved = PathBuf::new();
    let mut exists = true;
    for component in absolute.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !exists {
                    return Err(format!("Access denied: {} has `..` after a missing directory", path.display()));
                }
                resolved.pop();
            }
            Component::Normal(name) => {
                let candidate = resolved.join(name);
                if exists && fs::symlink_metadata(&candidate).is_ok() {
                    resolved = fs::canonicalize(&candidate)
                        .map_err(|e| format!("Access denied: {} is a broken link: {e}", candidate.display()))?;
                } else {
                    exists = false;
                    resolved = candidate;
                }
            }
        }
    }
    if resolved.starts_with(root) { Ok(resolved) } else { Err(denied(path, root)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rc_io_{name}_{}_{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&d).unwrap();
        fs::canonicalize(d).unwrap()
    }

    #[test]
    fn confined_policy_accepts_paths_inside_and_rejects_paths_outside() {
        let base = temp("confined");
        let root = base.join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        let io = IoPolicy::confined(&root, &root).unwrap();
        let written = io.write(root.join("sub/new/a.bin"), b"abc").unwrap();
        assert_eq!(io.read(&written).unwrap(), b"abc");
        assert_eq!(io.read("sub/new/a.bin").unwrap(), b"abc", "a relative path starts at the root");
        assert!(io.write(base.join("escape.bin"), b"x").is_err());
        assert!(io.write(root.join("sub/../../escape.bin"), b"x").is_err());
        assert!(io.write(root.join("missing/../../escape.bin"), b"x").is_err());
        assert!(io.read(base.join("escape.bin")).is_err());
        assert!(!base.join("escape.bin").exists());
        // A sibling directory with the same prefix is outside the root.
        fs::create_dir_all(base.join("root2")).unwrap();
        assert!(io.write(base.join("root2/a.bin"), b"x").is_err());
        assert_eq!(io.default_output("out.pdf"), root.join("out.pdf"));
        assert!(!io.allows_external_process());
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn confined_policy_rejects_symbolic_link_escapes() {
        use std::os::unix::fs::symlink;
        let base = temp("links");
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        symlink(&outside, root.join("dir_link")).unwrap();
        symlink(outside.join("secret.txt"), root.join("file_link")).unwrap();
        symlink(outside.join("not_yet.txt"), root.join("dangling")).unwrap();
        let io = IoPolicy::confined(&root, &root).unwrap();
        assert!(io.read(root.join("file_link")).is_err());
        assert!(io.read(root.join("dir_link/secret.txt")).is_err());
        assert!(io.write(root.join("dir_link/new.txt"), b"x").is_err());
        assert!(io.write(root.join("dangling"), b"x").is_err());
        assert!(!outside.join("not_yet.txt").exists());
        assert!(!outside.join("new.txt").exists());
        // A link that stays inside the root is valid.
        fs::write(root.join("real.txt"), b"ok").unwrap();
        symlink(root.join("real.txt"), root.join("inner")).unwrap();
        assert_eq!(io.read(root.join("inner")).unwrap(), b"ok");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temporary_file() {
        let base = temp("atomic");
        let io = IoPolicy::unrestricted();
        let p = base.join("a/b/c.txt");
        io.write(&p, b"one").unwrap();
        io.write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::read_dir(base.join("a/b")).unwrap().count(), 1);
        assert!(io.write(base.join("a/b"), b"x").is_err(), "a directory is not a valid target");
        assert_eq!(fs::read_dir(base.join("a")).unwrap().count(), 1);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn roots_must_be_absolute_directories() {
        assert!(IoPolicy::confined(Path::new("relative"), Path::new("/")).is_err());
        let base = temp("roots");
        let file = base.join("file");
        fs::write(&file, b"x").unwrap();
        assert!(IoPolicy::confined(&file, &base).is_err());
        assert!(IoPolicy::confined(&base.join("missing"), &base).is_err());
        fs::remove_dir_all(&base).unwrap();
    }
}
