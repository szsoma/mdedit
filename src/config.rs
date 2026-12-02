//! User settings from `config.toml`. A missing file means defaults; a bad one means defaults plus a warning.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StartLayout {
    #[default]
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct FilesConfig {
    pub(crate) ignore: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ScratchConfig {
    /// Notes folder for `--scratch`; `~/` expands, a relative value is under home.
    pub(crate) notes_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) layout: StartLayout,
    pub(crate) wrap: bool,
    pub(crate) follow: bool,
    pub(crate) recovery: bool,
    pub(crate) files: FilesConfig,
    pub(crate) scratch: ScratchConfig,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            layout: StartLayout::Edit,
            wrap: true,
            follow: false,
            recovery: true,
            files: FilesConfig::default(),
            scratch: ScratchConfig::default(),
        }
    }
}

/// `$XDG_CONFIG_HOME/mdedit/config.toml` when that is absolute, else `~/.config/mdedit/config.toml`.
pub(crate) fn config_path(xdg: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".config")))
        .map(|base| base.join("mdedit").join("config.toml"))
}

pub(crate) fn load(path: Option<&Path>) -> (Config, Option<String>) {
    let Some(path) = path else {
        return (Config::default(), None);
    };
    let ignored = |reason: &dyn std::fmt::Display| {
        Some(format!("Config ignored: {}: {reason}", path.display()))
    };
    match fs::read_to_string(path) {
        Ok(text) => match toml::from_str(&text) {
            Ok(config) => (config, None),
            Err(e) => (Config::default(), ignored(&e.message())),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (Config::default(), ignored(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::fixture;

    type R = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parses_scratch_notes_dir() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("s.toml"), "[scratch]\nnotes_dir = \"~/notes\"\n")?;
        let (c, w) = load(Some(&root.join("s.toml")));
        assert_eq!(w, None);
        assert_eq!(c.scratch.notes_dir.as_deref(), Some("~/notes"));
        assert_eq!(Config::default().scratch.notes_dir, None);
        Ok(())
    }

    #[test]
    fn resolves_config_path() {
        let h = Some(Path::new("/h"));
        assert_eq!(
            config_path(Some(Path::new("/x")), h),
            Some("/x/mdedit/config.toml".into())
        );
        // A relative XDG value is ignored, as the XDG spec requires.
        assert_eq!(
            config_path(Some(Path::new("rel")), h),
            Some("/h/.config/mdedit/config.toml".into())
        );
        assert_eq!(config_path(None, None), None);
    }

    #[test]
    fn parses_and_falls_back() -> R {
        let (_g, root) = fixture()?;
        assert_eq!(
            load(Some(&root.join("none.toml"))),
            (Config::default(), None)
        );
        assert_eq!(load(None), (Config::default(), None));

        fs::write(
            root.join("c.toml"),
            "layout = \"split\"\nwrap = false\n[files]\nignore = [\"old\"]\n",
        )?;
        let (c, w) = load(Some(&root.join("c.toml")));
        assert_eq!(w, None);
        assert_eq!(c.layout, StartLayout::Split);
        assert!(!c.wrap && c.recovery && !c.follow);
        assert_eq!(c.files.ignore, ["old"]);

        fs::write(root.join("bad.toml"), "colour = 1\n")?;
        let (c, w) = load(Some(&root.join("bad.toml")));
        assert_eq!(c, Config::default());
        let w = w.expect("warning");
        assert!(
            w.starts_with("Config ignored:") && w.contains("bad.toml"),
            "{w}"
        );
        Ok(())
    }
}
