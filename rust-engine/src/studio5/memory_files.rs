//! Files in the memory. A web page has no file system, so the file policy of a session keeps its files here.
//!
//! The window puts a picked file here, and the engine reads it by its path. A file that the engine writes stays here too.
//! If it is in the folder [`DOWNLOADS`], the window also offers it as a download. All files go away with the page.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The window offers each file in this folder as a download.
pub const DOWNLOADS: &str = "Downloads";

/// The largest number of bytes in all files together. A web page has at most 4 GiB of memory for everything.
const LIMIT: usize = 1 << 30;

#[derive(Default)]
struct Files {
    data: BTreeMap<PathBuf, Vec<u8>>,
    /// Files in the folder for downloads that the window did not take yet.
    written: Vec<PathBuf>,
}

static FILES: Mutex<Files> = Mutex::new(Files { data: BTreeMap::new(), written: Vec::new() });

fn files() -> MutexGuard<'static, Files> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// `./a` and `a` are the same file.
fn clean(path: &Path) -> PathBuf {
    path.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect()
}

/// Keeps a file that comes from outside, for example from the file window of the browser.
pub fn put(path: &Path, bytes: Vec<u8>) -> Result<PathBuf, String> {
    let path = clean(path);
    if path.file_name().is_none() {
        return Err(format!("Cannot write {}: the path has no file name", path.display()));
    }
    let mut f = files();
    let others: usize = f.data.iter().filter(|(p, _)| **p != path).map(|(_, b)| b.len()).sum();
    if others.saturating_add(bytes.len()) > LIMIT {
        return Err(format!("Cannot write {}: the files of this page need more than 1 GiB of memory", path.display()));
    }
    f.data.insert(path.clone(), bytes);
    Ok(path)
}

/// Keeps a file that the engine writes.
pub fn write(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let path = put(path, bytes.to_vec())?;
    let mut f = files();
    if path.starts_with(DOWNLOADS) && !f.written.contains(&path) {
        f.written.push(path.clone());
    }
    Ok(path)
}

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    files().data.get(&clean(path)).cloned().ok_or_else(|| format!("Cannot read {}: the file does not exist", path.display()))
}

pub fn size(path: &Path) -> Option<u64> {
    files().data.get(&clean(path)).map(|b| b.len() as u64)
}

pub fn is_file(path: &Path) -> bool {
    files().data.contains_key(&clean(path))
}

/// A folder exists when it has a file. The top folder and the folder for downloads always exist.
pub fn is_dir(path: &Path) -> bool {
    let path = clean(path);
    path.as_os_str().is_empty() || path == Path::new(DOWNLOADS) || files().data.keys().any(|p| *p != path && p.starts_with(&path))
}

/// The files and folders in a folder, sorted by name.
pub fn read_dir(path: &Path) -> Result<Vec<PathBuf>, String> {
    if !is_dir(path) {
        return Err(format!("Cannot list {}: the folder does not exist", path.display()));
    }
    let path = clean(path);
    let mut out: Vec<PathBuf> =
        files().data.keys().filter_map(|p| p.strip_prefix(&path).ok()?.components().next().map(|c| path.join(c.as_os_str()))).collect();
    out.sort();
    out.dedup();
    Ok(out)
}

pub fn remove(path: &Path) -> Result<(), String> {
    files().data.remove(&clean(path)).map(|_| ()).ok_or_else(|| format!("Cannot remove {}: the file does not exist", path.display()))
}

/// The new files in the folder for downloads. Each file comes one time.
pub fn take_written() -> Vec<(PathBuf, Vec<u8>)> {
    let mut f = files();
    let names = std::mem::take(&mut f.written);
    names.into_iter().filter_map(|p| f.data.get(&p).cloned().map(|b| (p, b))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All tests use the same store, so this is one test.
    #[test]
    fn files_are_found_listed_offered_and_removed() {
        let a = put(Path::new("./memory-test/a.png"), vec![1, 2, 3]).unwrap();
        assert_eq!(a, Path::new("memory-test/a.png"));
        assert_eq!(read(Path::new("memory-test/a.png")).unwrap(), [1, 2, 3]);
        assert_eq!(size(&a), Some(3));
        write(Path::new("memory-test/deep/b.txt"), b"b").unwrap();
        assert_eq!(read_dir(Path::new("memory-test")).unwrap(), [PathBuf::from("memory-test/a.png"), PathBuf::from("memory-test/deep")]);
        assert!(is_dir(Path::new("memory-test/deep")) && !is_file(Path::new("memory-test/deep")));
        assert!(is_dir(Path::new(DOWNLOADS)) && !is_dir(&a) && !is_dir(Path::new("memory-test/none")));
        assert!(read_dir(Path::new("memory-test/none")).is_err());
        // Only files in the folder for downloads go to the person, and each version goes one time.
        let out = Path::new(DOWNLOADS).join("memory-test.png");
        write(&out, b"one").unwrap();
        write(&out, b"two").unwrap();
        assert_eq!(take_written(), [(out.clone(), b"two".to_vec())]);
        assert!(take_written().is_empty());
        for p in [a.as_path(), Path::new("memory-test/deep/b.txt"), out.as_path()] {
            remove(p).unwrap();
            assert!(read(p).is_err() && remove(p).is_err());
        }
        assert!(put(Path::new(""), Vec::new()).is_err());
    }
}
