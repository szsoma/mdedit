use std::{ffi::OsString, path::PathBuf};

pub(crate) const USAGE: &str = "\
Usage:
  mdedit             Open a blank draft (first save goes to the current folder)
  mdedit PATH        Edit PATH, creating it on first save if it does not exist
  mdedit --view PATH Open PATH read-only with live reload
  mdedit --view -    Read Markdown from stdin as it arrives (cmd | mdedit --view -)
  mdedit -h, --help  Print this help
  mdedit -V, --version

Keys: Ctrl+S save, F2/Ctrl+O save as, F3/Ctrl+P layout, F6/Ctrl+T focus,
      Ctrl+F find, Ctrl+L reload, Ctrl+Q quit, Ctrl+G help.

Note: saves replace the file atomically, which breaks hard links to it
and drops extended attributes.";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    Help,
    Version,
    Edit(Option<PathBuf>),
    View(PathBuf),
    ViewStdin,
}

pub(crate) fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Launch, String> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Launch::Edit(None));
    };
    let launch = if first == "--help" || first == "-h" {
        Launch::Help
    } else if first == "--version" || first == "-V" {
        Launch::Version
    } else if first == "--view" || first == "--" {
        let path = args
            .next()
            .ok_or_else(|| format!("{} requires a path", first.display()))?;
        if first == "--view" && path == "-" {
            Launch::ViewStdin
        } else if first == "--view" {
            Launch::View(path.into())
        } else {
            Launch::Edit(Some(path.into()))
        }
    } else if first.as_encoded_bytes().starts_with(b"-") {
        return Err(format!("unknown option {}", first.display()));
    } else {
        Launch::Edit(Some(first.into()))
    };
    if args.next().is_some() {
        return Err("expected one document path".into());
    }
    Ok(launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_launch_modes() {
        assert_eq!(parse_args([]), Ok(Launch::Edit(None)));
        assert_eq!(
            parse_args(["notes.md".into()]),
            Ok(Launch::Edit(Some("notes.md".into())))
        );
        assert_eq!(
            parse_args(["--view".into(), "README.md".into()]),
            Ok(Launch::View("README.md".into()))
        );
        assert_eq!(
            parse_args(["--view".into(), "-".into()]),
            Ok(Launch::ViewStdin)
        );
        assert_eq!(parse_args(["--help".into()]), Ok(Launch::Help));
        assert_eq!(parse_args(["--version".into()]), Ok(Launch::Version));
        assert_eq!(parse_args(["-V".into()]), Ok(Launch::Version));
        assert_eq!(
            parse_args(["--".into(), "-notes.md".into()]),
            Ok(Launch::Edit(Some("-notes.md".into())))
        );
    }

    #[test]
    fn rejects_invalid_arguments() {
        assert!(parse_args(["--view".into()]).is_err());
        assert!(parse_args(["--unknown".into()]).is_err());
        assert!(parse_args(["one.md".into(), "two.md".into()]).is_err());
    }
}
