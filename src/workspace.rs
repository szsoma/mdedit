//! Markdown files under the workspace root, for the file picker.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use walkdir::WalkDir;

pub(crate) const MAX_FILES: usize = 5000;
const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "vendor"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub(crate) path: PathBuf,
    pub(crate) rel: String,
    pub(crate) modified: Option<SystemTime>,
}

pub(crate) fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

/// Newest first, then by path. Hidden names, build folders and `ignore` entries are skipped.
pub(crate) fn scan(root: &Path, ignore: &[String]) -> Vec<FileEntry> {
    let rel_of = |p: &Path| {
        p.strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };
    let skip = |entry: &walkdir::DirEntry| {
        if entry.depth() == 0 {
            return false;
        }
        let name = entry.file_name().to_string_lossy();
        let rel = rel_of(entry.path());
        name.starts_with('.')
            || (entry.file_type().is_dir() && SKIP_DIRS.contains(&name.as_ref()))
            || ignore.iter().any(|i| *i == name || *i == rel)
    };
    let mut files: Vec<FileEntry> = WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| !skip(e))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && is_markdown(e.path()))
        .take(MAX_FILES)
        .map(|e| FileEntry {
            rel: rel_of(e.path()),
            modified: e.metadata().ok().and_then(|m| m.modified().ok()),
            path: e.into_path(),
        })
        .collect();
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.rel.cmp(&b.rel)));
    files
}

pub(crate) fn format_age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::fixture;
    use std::{fs, fs::File, io, time::Duration};

    #[test]
    fn scans_markdown_newest_first() -> Result<(), Box<dyn std::error::Error>> {
        let (_g, root) = fixture()?;
        for dir in ["docs", ".git", "node_modules", "old"] {
            fs::create_dir(root.join(dir))?;
        }
        for f in [
            "README.md",
            "docs/plan.md",
            "docs/notes.txt",
            ".git/x.md",
            "node_modules/y.md",
            "old/z.md",
            "docs/SPEC.Markdown",
        ] {
            fs::write(root.join(f), "x")?;
        }
        let set = |p: &str, secs: u64| -> io::Result<()> {
            File::options()
                .write(true)
                .open(root.join(p))?
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        };
        set("README.md", 100)?;
        set("docs/plan.md", 300)?;
        set("docs/SPEC.Markdown", 200)?;
        let rels: Vec<_> = scan(&root, &["old".into()])
            .into_iter()
            .map(|e| e.rel)
            .collect();
        assert_eq!(rels, ["docs/plan.md", "docs/SPEC.Markdown", "README.md"]);
        Ok(())
    }

    #[test]
    fn formats_ages() {
        assert_eq!(format_age(5), "5s");
        assert_eq!(format_age(185), "3m");
        assert_eq!(format_age(7300), "2h");
        assert_eq!(format_age(200_000), "2d");
    }
}
