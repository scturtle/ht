// Platform support for the Core TUI: terminal I/O, input, files, and notifications.
use std::os::fd::{AsRawFd, RawFd};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};
use tokio::signal::unix::{signal, Signal, SignalKind};

pub(crate) use super::unix_common::create_remote_private_dir;

/// Replace client-local state atomically. The caller holds the exclusive writer
/// lock, so any pending file belongs to an interrupted or failed save.
pub(crate) fn write_private_state_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let pending = path.with_extension("pending");
    let create = || {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)
    };
    let mut file = match create() {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // Unlink rather than truncate: never follow a stale symlink.
            fs::remove_file(&pending)?;
            create()?
        }
        result => result?,
    };
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&pending, path));
    if result.is_err() {
        let _ = fs::remove_file(&pending);
    }
    result
}

mod scrollback_file;
pub(crate) use scrollback_file::ScrollbackFile;

#[cfg(test)]
mod config_file_tests;

pub(crate) struct TerminationSignals {
    interrupt: Signal,
    terminate: Signal,
    hangup: Signal,
}

impl TerminationSignals {
    /// Register on the client runtime so an idle UI can wake on any of these signals.
    pub(crate) fn new() -> std::io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: signal(SignalKind::hangup())?,
        })
    }

    pub(crate) async fn recv(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {},
            _ = self.terminate.recv() => {},
            _ = self.hangup.recv() => {},
        }
    }
}

pub fn open_url(url: &str) -> std::io::Result<Option<std::process::Child>> {
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Some)
}

/// Keep a dotfile symlink intact. Stage next to its target so replacement is
/// atomic, even if the configured path and target are on different filesystems.
pub(crate) fn replace_config_with_backup(
    path: &Path,
    backup: &Path,
    original: &str,
    updated: &str,
) -> io::Result<()> {
    let target = fs::canonicalize(path)?;
    let input = fs::File::options().read(true).write(true).open(&target)?;
    let pending = target.with_file_name(format!(".ht-reset-keys-{}.tmp", std::process::id()));
    let mut output = create_config_temporary(&pending)?;
    let result = (|| {
        write_config_temporary(&input, &mut output, updated.as_bytes())?;
        if fs::read(&target)? != original.as_bytes() {
            return Err(io::Error::other(
                "config changed during reset; retry the command",
            ));
        }
        let mut saved = create_config_temporary(backup)?;
        saved.write_all(original.as_bytes())?;
        saved.sync_all()?;
        fs::rename(&pending, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    result
}

fn create_config_temporary(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn write_config_temporary(
    input: &fs::File,
    output: &mut fs::File,
    contents: &[u8],
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = input.metadata()?;
    let current = output.metadata()?;
    if (metadata.uid(), metadata.gid()) != (current.uid(), current.gid()) {
        // Keep ownership before restoring mode/ACLs; chown can clear mode bits.
        if unsafe { libc::fchown(output.as_raw_fd(), metadata.uid(), metadata.gid()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // Replace inherited ACLs before enabling the original mode. Prepare all
    // access controls while the temporary is empty, before writing secrets.
    copy_config_xattrs(input.as_raw_fd(), output.as_raw_fd())?;
    output.set_permissions(metadata.permissions())?;
    output.write_all(contents)?;
    output.sync_all()
}

// Access ACLs and security labels live in xattrs on Linux. Mode bits alone can
// silently broaden access, especially with a default ACL on the parent directory.
fn copy_config_xattrs(source: RawFd, destination: RawFd) -> std::io::Result<()> {
    use std::ffi::CStr;
    fn names(fd: RawFd) -> std::io::Result<Vec<u8>> {
        let size = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
        if size < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENOTSUP) {
                return Ok(Vec::new());
            }
            return Err(error);
        }
        let mut buffer = vec![0; size as usize];
        let read = unsafe { libc::flistxattr(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        if read < 0 {
            return Err(std::io::Error::last_os_error());
        }
        buffer.truncate(read as usize);
        Ok(buffer)
    }
    fn value(fd: RawFd, name: &CStr) -> std::io::Result<Vec<u8>> {
        let size = unsafe { libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
        if size < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut buffer = vec![0; size as usize];
        let read =
            unsafe { libc::fgetxattr(fd, name.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len()) };
        if read < 0 {
            return Err(std::io::Error::last_os_error());
        }
        buffer.truncate(read as usize);
        Ok(buffer)
    }
    let source_names = names(source)?;
    for bytes in names(destination)?.split_inclusive(|byte| *byte == 0) {
        if !source_names
            .split_inclusive(|byte| *byte == 0)
            .any(|name| name == bytes)
        {
            let name = CStr::from_bytes_with_nul(bytes).map_err(std::io::Error::other)?;
            if unsafe { libc::fremovexattr(destination, name.as_ptr()) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    for bytes in source_names.split_inclusive(|byte| *byte == 0) {
        let name = CStr::from_bytes_with_nul(bytes).map_err(std::io::Error::other)?;
        let original = value(source, name)?;
        // Avoid requiring relabel privileges when the inherited label already matches.
        if value(destination, name).is_ok_and(|current| current == original) {
            continue;
        }
        if unsafe {
            libc::fsetxattr(
                destination,
                name.as_ptr(),
                original.as_ptr().cast(),
                original.len(),
                0,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_state_save_replaces_a_stale_symlink_without_following_it() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = std::env::temp_dir().join(format!("herdr-state-save-{}", std::process::id()));
        create_remote_private_dir(&dir).unwrap();
        let path = dir.join("prefs.json");
        let pending = path.with_extension("pending");
        let other = dir.join("other");
        fs::write(&other, b"untouched").unwrap();
        symlink(&other, &pending).unwrap();

        write_private_state_file(&path, b"committed").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"committed");
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
        assert!(!pending.exists());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
