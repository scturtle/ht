use std::{
    collections::hash_map::RandomState,
    fs,
    hash::{BuildHasher, Hasher},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

// The shell owns cleanup once Core has spawned it. Keep the pathname and
// editor command separate from the script; scrollback never becomes shell code.
const EDITOR_SCRIPT: &str = r#"
trap 'rm -f -- "$1"; rmdir -- "$2"' EXIT
trap 'exit 129' HUP
trap 'exit 143' TERM
test -f "$1" || { echo 'Scrollback file is not accessible to Core' >&2; exit 1; }
# EDITOR/VISUAL may be a command with flags, but the filename is one quoted arg.
(eval "$3 \"\$1\"")
"#;

pub(crate) struct ScrollbackFile {
    directory: Option<PathBuf>,
}

impl ScrollbackFile {
    pub(crate) fn new(text: &str) -> io::Result<Self> {
        Self::create(&std::env::temp_dir(), text)
    }

    fn create(parent: &Path, text: &str) -> io::Result<Self> {
        let random = RandomState::new().build_hasher().finish();
        let directory = parent
            .canonicalize()?
            .join(format!("ht-scrollback-{random:016x}"));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let guard = Self {
            directory: Some(directory),
        };
        let (file, _) = guard.paths()?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)?
            .write_all(text.as_bytes())?;
        Ok(guard)
    }

    fn paths(&self) -> io::Result<(PathBuf, &Path)> {
        let dir = self
            .directory
            .as_deref()
            .ok_or_else(|| io::Error::other("scrollback file already handed off"))?;
        Ok((dir.join("scrollback.txt"), dir))
    }

    pub(crate) fn argv(&self) -> io::Result<Vec<String>> {
        let editor = ["VISUAL", "EDITOR"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "vi".into());
        self.argv_for_editor(editor)
    }

    fn argv_for_editor(&self, editor: String) -> io::Result<Vec<String>> {
        let (file, dir) = self.paths()?;
        let utf8 = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("scrollback path is not valid UTF-8"))
        };
        Ok(vec![
            "/bin/sh".into(),
            "-c".into(),
            EDITOR_SCRIPT.into(),
            "ht-scrollback".into(),
            utf8(&file)?,
            utf8(dir)?,
            editor,
        ])
    }

    pub(crate) fn handoff(mut self) {
        self.directory.take();
    }
}

impl Drop for ScrollbackFile {
    fn drop(&mut self) {
        if let Ok((file, directory)) = self.paths() {
            let _ = fs::remove_file(file);
            let _ = fs::remove_dir(directory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn snapshot_is_private_and_removed_on_failed_launch() {
        let snapshot = ScrollbackFile::new("hello\n").unwrap();
        let (file, dir) = snapshot.paths().unwrap();
        let directory = dir.to_owned();
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");
        drop(snapshot);
        assert!(!directory.exists());
    }

    #[test]
    fn editor_gets_exact_snapshot_and_cleans_up_after_exit() {
        let text = "你好\n$(echo not-shell-code)\n";
        let snapshot = ScrollbackFile::new(text).unwrap();
        let directory = snapshot.paths().unwrap().1.to_owned();
        let argv = snapshot.argv_for_editor("exec cat --".into()).unwrap();
        snapshot.handoff();
        let result = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, text.as_bytes());
        assert!(!directory.exists());
    }
}
