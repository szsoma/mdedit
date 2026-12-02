//! The scratch notes folder for `mdedit --scratch` (V4-03).

use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use crate::workspace;

/// `notes_dir` from the config (`~/` expands; relative values are under home), else
/// `$XDG_DATA_HOME/mdedit/notes` when that is absolute, else `~/.local/share/mdedit/notes`.
pub(crate) fn notes_dir(
    configured: Option<&str>,
    xdg_data: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = configured.map(str::trim).filter(|d| !d.is_empty()) {
        if dir == "~" {
            return home.map(Path::to_path_buf);
        }
        let dir = dir.strip_prefix("~/").unwrap_or(dir);
        return if Path::new(dir).is_absolute() {
            Some(PathBuf::from(dir))
        } else {
            home.map(|h| h.join(dir))
        };
    }
    xdg_data
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".local").join("share")))
        .map(|base| base.join("mdedit").join("notes"))
}

/// Create the folder, readable only by the user, if it is missing.
pub(crate) fn ensure_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// The most recently modified note, or `scratch.md` (created on first save) in an empty folder.
pub(crate) fn initial_note(dir: &Path, ignore: &[String]) -> PathBuf {
    workspace::scan(dir, ignore)
        .into_iter()
        .next()
        .map_or_else(|| dir.join("scratch.md"), |e| e.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::fixture;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        time::{Duration, SystemTime},
    };

    type R = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn resolves_the_notes_folder() {
        let home = Some(Path::new("/h"));
        let xdg = Some(Path::new("/x"));
        assert_eq!(notes_dir(Some("~/n"), xdg, home), Some("/h/n".into()));
        assert_eq!(notes_dir(Some("/abs/n"), xdg, home), Some("/abs/n".into()));
        assert_eq!(notes_dir(Some("rel"), xdg, home), Some("/h/rel".into()));
        assert_eq!(notes_dir(Some("~"), xdg, home), Some("/h".into()));
        assert_eq!(notes_dir(Some("  "), xdg, home), Some("/x/mdedit/notes".into()));
        assert_eq!(notes_dir(None, xdg, home), Some("/x/mdedit/notes".into()));
        assert_eq!(
            notes_dir(None, Some(Path::new("rel")), home),
            Some("/h/.local/share/mdedit/notes".into()),
            "a relative XDG value is ignored"
        );
        assert_eq!(notes_dir(None, None, None), None);
    }

    #[test]
    fn creates_a_private_folder() -> R {
        let (_g, root) = fixture()?;
        let dir = root.join("a/notes");
        ensure_dir(&dir)?;
        assert!(dir.is_dir());
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
        ensure_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn opens_the_newest_note_or_scratch() -> R {
        let (_g, root) = fixture()?;
        assert_eq!(initial_note(&root, &[]), root.join("scratch.md"));
        fs::write(root.join("old.md"), "")?;
        fs::write(root.join("new.md"), "")?;
        fs::File::options()
            .write(true)
            .open(root.join("old.md"))?
            .set_modified(SystemTime::now() - Duration::from_secs(60))?;
        assert_eq!(initial_note(&root, &[]), root.join("new.md"));
        Ok(())
    }
}
