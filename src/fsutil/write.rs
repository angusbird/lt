// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every write lt makes: a directory made, a file removed, renamed, replaced by a rename or appended to, a link, a lock.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{may_write_in, named};
use crate::error::{Error, Result, io};

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// A directory made, with any that lead to it, where the rule allows.
pub fn make_dir(dir: &Path) -> Result<()> {
    // There already: nothing is made (a file named by itself is written in a directory that
    // is no place of its own).
    if dir.is_dir() {
        return Ok(());
    }
    may_write_in(dir, dir)?;
    fs::create_dir_all(dir).map_err(|e| io(dir, &e))
}

/// A directory made only where none is, readable by the user alone (0700): true where this
/// call made it, false where one was there (another writer's, as a rule). The system makes it
/// or refuses whole, so two writers asking for one name at once get one each of true and
/// false: a name taken without a lock.
pub fn make_dir_new(dir: &Path) -> Result<bool> {
    use std::os::unix::fs::DirBuilderExt;
    may_write_in(parent_of(dir), dir)?;
    make_dir(parent_of(dir))?;
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(io(dir, &e)),
    }
}

/// A file (or a link: never what it leads to) removed, where the rule allows. One that is not
/// there is no error.
pub fn remove(path: &Path) -> Result<()> {
    may_write_in(parent_of(path), path)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(path, &e)),
        _ => Ok(()),
    }
}

/// An empty directory removed, where the rule allows.
pub fn remove_dir(path: &Path) -> Result<()> {
    may_write_in(parent_of(path), path)?;
    fs::remove_dir(path).map_err(|e| io(path, &e))
}

/// A directory and all it holds removed, where the rule allows it and the directory itself
/// (a link is removed as itself, never what it leads to).
pub fn remove_dir_all(path: &Path) -> Result<()> {
    may_write_in(parent_of(path), path)?;
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return remove(path);
    }
    may_write_in(path, path)?;
    fs::remove_dir_all(path).map_err(|e| io(path, &e))
}

/// A log cut, in place, to its last `keep` bytes (from the first line that begins within them)
/// once it is past `over`: the same file, so a writer holding it open for appending goes on
/// writing to it. False where it was not past (or is not there).
pub fn cut_to_tail(path: &Path, over: u64, keep: u64) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let Ok(m) = fs::metadata(path) else {
        return Ok(false);
    };
    if m.len() <= over {
        return Ok(false);
    }
    may_write_in(parent_of(path), path)?;
    let mut f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| io(path, &e))?;
    let mut tail = vec![];
    f.seek(SeekFrom::Start(m.len().saturating_sub(keep)))
        .and_then(|_| f.read_to_end(&mut tail))
        .map_err(|e| io(path, &e))?;
    let start = tail.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1);
    f.set_len(0)
        .and_then(|()| f.seek(SeekFrom::Start(0)))
        .and_then(|_| f.write_all(&tail[start..]))
        .map_err(|e| io(path, &e))?;
    Ok(true)
}

/// A directory moved by one rename, where the rule allows both ends (`lt state adopt`).
pub fn rename_dir(from: &Path, to: &Path) -> Result<()> {
    may_write_in(parent_of(from), from)?;
    may_write_in(parent_of(to), to)?;
    make_dir(parent_of(to))?;
    fs::rename(from, to).map_err(|e| io(from, &e))
}

/// A file replaced whole: written beside it (a `tempfile` named in its own directory, so the
/// rename never crosses file systems) and renamed over it, so no reader ever sees half of
/// one, and a script being run from it keeps the copy it began with. The mode of the file
/// replaced is kept.
pub fn write_by_rename(path: &Path, text: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).ok().map(|m| m.permissions().mode());
    write_replacing(path, text, mode)
}

/// As `write_by_rename`, the new file given this mode before it takes the name (a script is
/// never seen there unable to run).
pub fn write_by_rename_mode(path: &Path, text: &[u8], mode: u32) -> Result<()> {
    write_replacing(path, text, Some(mode))
}

fn write_replacing(path: &Path, text: &[u8], mode: Option<u32>) -> Result<()> {
    write_through(path, mode, |f| f.write_all(text).map_err(|e| io(path, &e)))
}

/// A file replaced whole, as `write_by_rename`, its bytes written by `write` into the temporary
/// file beside it (open for reading too, so `write` may read back what it wrote): what is too
/// large to build in memory first, as an archive. Where `write` fails, the temporary file goes
/// and the target is left as it was.
pub fn write_by_rename_with(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).ok().map(|m| m.permissions().mode());
    write_through(path, mode, write)
}

fn write_through(
    path: &Path,
    mode: Option<u32>,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = parent_of(path);
    may_write_in(dir, path)?;
    make_dir(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut f = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(TEMP_SUFFIX)
        .tempfile_in(dir)
        .map_err(|e| io(dir, &e))?;
    write(f.as_file_mut())?;
    // On disk before it takes the name, so a crash leaves the old file or the new, whole.
    f.as_file().sync_all().ok();
    if let Some(m) = mode {
        fs::set_permissions(f.path(), fs::Permissions::from_mode(m)).ok();
    }
    f.persist(path).map_err(|e| io(path, &e.error))?;
    Ok(())
}

/// A file written whole under a name only where none is there (written beside it, then linked
/// into place without replacing: the system gives the name to one caller alone), readable by
/// the user alone: true where this call made it, false where one was there.
pub fn write_new(path: &Path, text: &[u8]) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let dir = parent_of(path);
    may_write_in(dir, path)?;
    make_dir(dir)?;
    let mut f = tempfile::Builder::new()
        .prefix(".new.")
        .suffix(TEMP_SUFFIX)
        .tempfile_in(dir)
        .map_err(|e| io(dir, &e))?;
    f.write_all(text).map_err(|e| io(f.path(), &e))?;
    f.as_file().sync_all().ok();
    fs::set_permissions(f.path(), fs::Permissions::from_mode(0o600)).ok();
    match f.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(io(path, &e.error)),
    }
}

/// A file opened to be appended to (made where it is not there, readable by the user alone),
/// where the rule allows: what a child's output is written to.
pub fn open_append(path: &Path) -> Result<File> {
    may_write_in(parent_of(path), path)?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| io(path, &e))
}

/// A directory's entries put on disk (the renames and removals made in it): before what depends
/// on them is done elsewhere. Best effort: a file system that cannot is no reason to stop. Each
/// directory synced is traced to `LINEAR_TIME_TRACE_SYNC`'s file, in a debug build, for tests.
pub fn sync_dir(dir: &Path) {
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    if let Some(t) = crate::test_var("LINEAR_TIME_TRACE_SYNC") {
        named(Path::new(&t), false);
        let _ = append_line(Path::new(&t), &dir.display().to_string());
    }
}

/// The end of the name of a temporary file this module makes beside its target
/// (`.<name>.<random>.tmp`), renamed over the target once whole.
const TEMP_SUFFIX: &str = ".tmp";

/// Whether a file's name is one of this module's temporary files: one a write cut short
/// leaves behind, which nothing reads.
pub fn is_temporary(name: &str) -> bool {
    name.starts_with('.') && name.len() > 1 + TEMP_SUFFIX.len() && name.ends_with(TEMP_SUFFIX)
}

/// A link made beside `link` and renamed over it, so the name always resolves to the old
/// target or the new one.
pub fn link_by_rename(target: &Path, link: &Path) -> Result<()> {
    let dir = parent_of(link);
    may_write_in(dir, link)?;
    make_dir(dir)?;
    let name = link
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(TEMP_SUFFIX)
        .make_in(dir, |p| std::os::unix::fs::symlink(target, p))
        .map_err(|e| io(dir, &e))?;
    tmp.persist(link).map_err(|e| io(link, &e.error))?;
    Ok(())
}

/// One line added to the end of a file in a single write.
///
/// What holds, and where: on a local file system (APFS, ext4, XFS and the like) the system
/// places a write made with `O_APPEND` whole at the end, so any number of processes append at
/// once without a lock and none tears another's line, for a line of the size lt writes (the
/// record keeps its lines under `LINE_CAP`). A network file system (NFS, SMB) promises less.
/// A write can still be cut short (a full disk, a process killed in the write): such a torn
/// line has no newline at its end, so where the file does not end in one, the line written
/// next begins with one, and the torn line costs only itself, never the line after it. Only
/// a second torn write landing between that look and this write (both within microseconds)
/// is not covered. A reader that meets a line being written skips it and has it whole next
/// time; readers pass over a line that is not whole, and over a blank line. The look can leave
/// one: on Linux another writer's line that crosses a page boundary becomes visible a page at a
/// time, so the look may see half of it, and the newline put before this line then follows a
/// line that was whole by the time it lands. A blank line costs a byte and nothing else.
pub fn append_line(path: &Path, line: &str) -> Result<()> {
    use std::os::unix::fs::FileExt;
    let dir = parent_of(path);
    may_write_in(dir, path)?;
    make_dir(dir)?;
    let mut buf = Vec::with_capacity(line.len() + 2);
    // Never through a link at the last component: a record's file committed as a link by a
    // cloned repository would otherwise have lt append to whatever it points at.
    let mut f = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) {
                Error(format!(
                    "{} is a link: lt writes its record into files of its own, never through a link (remove it, and lt makes the file)",
                    path.display()
                ))
            } else {
                io(path, &e)
            }
        })?;
    // A file that does not end in a newline ends in a torn line: begin on a line of our own.
    let size = f.metadata().map_err(|e| io(path, &e))?.len();
    let mut last = *b"\n";
    if size > 0 {
        f.read_exact_at(&mut last, size - 1)
            .map_err(|e| io(path, &e))?;
    }
    if last[0] != b'\n' {
        buf.push(b'\n');
    }
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    let n = f.write(&buf).map_err(|e| io(path, &e))?;
    if n != buf.len() {
        return Err(Error(format!(
            "{}: a short write ({n} of {} bytes)",
            path.display(),
            buf.len()
        )));
    }
    Ok(())
}

/// A lock held while the value lives: an advisory lock on a file, which the system releases
/// when the holder exits or dies, so a killed process can never keep it.
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Whether another holds the lock this instant. Changes nothing: the file is opened to read
    /// (not made where it is not there), and a lock had is let go at once.
    pub fn held(path: &Path) -> bool {
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
        else {
            return false;
        };
        matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
    }

    /// Wait for the lock up to `wait`; None if another holds it all that time. The file is
    /// made where it is not there, never followed through a link, and nothing is written
    /// into it (nothing reads it: the lock is the system's, on the open file).
    pub fn take(path: &Path, wait: Duration) -> Result<Option<Lock>> {
        let file = Self::open(path)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Lock { _file: file })),
                Err(fs::TryLockError::WouldBlock) => {
                    if start.elapsed() >= wait {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(fs::TryLockError::Error(e)) => return Err(io(path, &e)),
            }
        }
    }

    /// Wait for the lock for as long as another holds it, asleep: the system wakes this one
    /// when it is let go. The file as `take` makes it.
    pub fn wait_for(path: &Path) -> Result<Lock> {
        let file = Self::open(path)?;
        file.lock().map_err(|e| io(path, &e))?;
        Ok(Lock { _file: file })
    }

    /// The lock's file, made where it is not there, never followed through a link.
    fn open(path: &Path) -> Result<File> {
        let dir = parent_of(path);
        may_write_in(dir, path)?;
        make_dir(dir)?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| {
                if e.raw_os_error() == Some(libc::ELOOP) {
                    Error(format!(
                        "{} is a link: lt takes its locks on files of its own, never through a link (remove it, and lt makes the file)",
                        path.display()
                    ))
                } else {
                    io(path, &e)
                }
            })
    }
}
