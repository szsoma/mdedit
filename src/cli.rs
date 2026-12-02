use std::{ffi::OsString, path::PathBuf};

pub(crate) const USAGE: &str = "\
Usage:
  mdedit [PATH...]   Edit each PATH, creating it on first save if it does not exist;
                     with no PATH, a blank draft whose first save goes to this folder
  mdedit DIR         Open the file picker on DIR (first save of the draft goes there)
  mdedit --view PATH...
                     Open each PATH read-only with live reload
  mdedit --view DIR  Browse DIR read-only, starting in the file picker
  mdedit --view -    Read Markdown from stdin as it arrives (cmd | mdedit --view -)
  mdedit -s, --scratch
                     Open the scratch notes folder with autosave
  mdedit --recover   List unsaved work from crashed sessions
  mdedit --recover N Reopen entry N from that list
  mdedit -h, --help  Print this help
  mdedit -V, --version

Keys: Ctrl+S save, F2/Ctrl+O save as, F3/Ctrl+P layout, F6/Ctrl+T focus,
      Ctrl+N navigate, Ctrl+B files, Ctrl+F find/replace, Ctrl+D format,
      Ctrl+W/U/K edit text, Ctrl+↑/↓ move lines, Tab indent, Ctrl+L reload,
      Ctrl+Q quit, Ctrl+G help.

Config: ~/.config/mdedit/config.toml (or $XDG_CONFIG_HOME/mdedit/config.toml).

Note: saves replace the file atomically, which breaks hard links to it
and drops extended attributes.";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    Help,
    Version,
    Scratch,
    Edit(Vec<PathBuf>),
    View(Vec<PathBuf>),
    ViewStdin,
    Recover(Option<usize>),
}

pub(crate) fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Launch, String> {
    let mut args = args.into_iter().peekable();
    let Some(first) = args.peek().cloned() else {
        return Ok(Launch::Edit(Vec::new()));
    };
    for (flags, launch) in [
        (["--help", "-h"], Launch::Help),
        (["--version", "-V"], Launch::Version),
        (["--scratch", "-s"], Launch::Scratch),
    ] {
        if flags.iter().any(|f| first == *f) {
            args.next();
            if args.next().is_some() {
                return Err(format!("{} takes no other arguments", first.display()));
            }
            return Ok(launch);
        }
    }
    if first == "--recover" {
        args.next();
        let choice = match args.next() {
            None => None,
            Some(arg) => Some(
                arg.to_str()
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| {
                        format!("--recover expects an entry number, got {}", arg.display())
                    })?,
            ),
        };
        if args.next().is_some() {
            return Err("--recover takes at most one number".into());
        }
        return Ok(Launch::Recover(choice));
    }
    let view = first == "--view";
    if view {
        args.next();
    }
    let mut paths = Vec::new();
    let mut options_done = false;
    for arg in args {
        if !options_done && arg == "--" {
            options_done = true;
            continue;
        }
        if !options_done && arg != "-" && arg.as_encoded_bytes().starts_with(b"-") {
            return Err(format!("unknown option {}", arg.display()));
        }
        paths.push(PathBuf::from(arg));
    }
    if view && paths.is_empty() {
        return Err("--view requires a path".into());
    }
    if paths.iter().any(|p| p.as_os_str() == "-") {
        return if view && paths.len() == 1 {
            Ok(Launch::ViewStdin)
        } else {
            Err("- (stdin) works only as `mdedit --view -`".into())
        };
    }
    Ok(if view {
        Launch::View(paths)
    } else {
        Launch::Edit(paths)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scratch() {
        assert_eq!(parse_args(["--scratch".into()]), Ok(Launch::Scratch));
        assert_eq!(parse_args(["-s".into()]), Ok(Launch::Scratch));
        assert!(parse_args(["-s".into(), "x.md".into()]).is_err());
    }

    #[test]
    fn parses_launch_modes() {
        let p = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(parse_args([]), Ok(Launch::Edit(vec![])));
        assert_eq!(
            parse_args(["notes.md".into()]),
            Ok(Launch::Edit(p(&["notes.md"])))
        );
        assert_eq!(
            parse_args(["a.md".into(), "b.md".into()]),
            Ok(Launch::Edit(p(&["a.md", "b.md"])))
        );
        assert_eq!(
            parse_args(["--view".into(), "README.md".into()]),
            Ok(Launch::View(p(&["README.md"])))
        );
        assert_eq!(
            parse_args(["--view".into(), "-".into()]),
            Ok(Launch::ViewStdin)
        );
        assert_eq!(parse_args(["--recover".into()]), Ok(Launch::Recover(None)));
        assert_eq!(
            parse_args(["--recover".into(), "2".into()]),
            Ok(Launch::Recover(Some(2)))
        );
        assert_eq!(parse_args(["--help".into()]), Ok(Launch::Help));
        assert_eq!(parse_args(["--version".into()]), Ok(Launch::Version));
        assert_eq!(parse_args(["-V".into()]), Ok(Launch::Version));
        assert_eq!(
            parse_args(["--".into(), "-notes.md".into()]),
            Ok(Launch::Edit(p(&["-notes.md"])))
        );
    }

    #[test]
    fn rejects_invalid_arguments() {
        assert!(parse_args(["--view".into()]).is_err());
        assert!(parse_args(["--unknown".into()]).is_err());
        assert!(parse_args(["--recover".into(), "x".into()]).is_err());
        assert!(
            parse_args(["a.md".into(), "-".into()]).is_err(),
            "stdin only with --view"
        );
        assert!(parse_args(["--view".into(), "-".into(), "a.md".into()]).is_err());
        assert!(parse_args(["--help".into(), "x".into()]).is_err());
    }
}
