use super::*;
use std::ffi::CStr;
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};

fn set_attribute(file: &std::fs::File, name: &CStr, value: &[u8]) {
    assert_eq!(
        unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        },
        0,
        "{}",
        std::io::Error::last_os_error()
    );
}

fn attribute(file: &std::fs::File, name: &CStr) -> Option<Vec<u8>> {
    let mut value = vec![0; 1024];
    let read = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    if read < 0 {
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ENODATA)
        );
        return None;
    }
    value.truncate(read as usize);
    Some(value)
}

#[test]
fn config_reset_preserves_symlinks_and_never_overwrites_a_backup_or_new_edit() {
    let dir = std::env::temp_dir().join(format!("ht-reset-config-{}", std::process::id()));
    create_remote_private_dir(&dir).unwrap();
    let target = dir.join("dotfile");
    let path = dir.join("config.toml");
    let backup = dir.join("backup");
    fs::write(&target, "original").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(replace_config_with_backup(&path, &backup, "outdated", "new").is_err());
    assert!(!backup.exists());
    let previous = fs::File::open(&target).unwrap();
    replace_config_with_backup(&path, &backup, "original", "new").unwrap();
    assert!(path.is_symlink());
    assert_ne!(
        fs::metadata(&target).unwrap().ino(),
        previous.metadata().unwrap().ino()
    );
    assert!(replace_config_with_backup(&path, &backup, "new", "other").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&backup).unwrap(), b"original");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn config_metadata_preserves_ownership_and_acl_without_inheriting_extra_access() {
    let dir = std::env::temp_dir().join(format!("herdr-config-acl-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    // Linux UAPI posix_acl_xattr_header/entry, version 2, little-endian fields.
    // Owner rw, named user 65534 read, group none, mask read, other none.
    let mut acl = 2_u32.to_le_bytes().to_vec();
    for (tag, permissions, id) in [
        (1_u16, 6_u16, u32::MAX),
        (2, 4, 65534),
        (4, 0, u32::MAX),
        (16, 4, u32::MAX),
        (32, 0, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(permissions.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    for has_acl in [false, true] {
        let source = dir.join(format!("source-{has_acl}"));
        let target = dir.join(format!("target-{has_acl}"));
        std::fs::write(&source, b"old").unwrap();
        let input = std::fs::File::open(&source).unwrap();
        if unsafe { libc::geteuid() } == 0 {
            assert_eq!(unsafe { libc::fchown(input.as_raw_fd(), 1001, 1002) }, 0);
        }
        if has_acl {
            set_attribute(&input, c"system.posix_acl_access", &acl);
        }
        set_attribute(&input, c"user.herdr-test", b"preserve this attribute");
        let original = input.metadata().unwrap();
        let mut output = create_config_temporary(&target).unwrap();
        // Model a default ACL inherited from the destination's parent directory.
        set_attribute(&output, c"system.posix_acl_access", &acl);
        write_config_temporary(&input, &mut output, b"new").unwrap();
        let actual = output.metadata().unwrap();
        assert_eq!(
            (actual.uid(), actual.gid(), actual.mode()),
            (original.uid(), original.gid(), original.mode())
        );
        assert_eq!(
            attribute(&output, c"system.posix_acl_access"),
            attribute(&input, c"system.posix_acl_access")
        );
        assert_eq!(
            attribute(&output, c"user.herdr-test"),
            Some(b"preserve this attribute".to_vec())
        );
        assert_eq!(std::fs::read(source).unwrap(), b"old");
        assert_eq!(std::fs::read(target).unwrap(), b"new");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
