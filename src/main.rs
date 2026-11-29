mod app;
mod cli;
mod clipboard;
mod config;
mod diff;
mod document;
mod navigator;
mod outline;
mod picker;
mod stdin;
mod ui;
mod workspace;

use std::{
    env,
    io::{self, IsTerminal},
    process::ExitCode,
};

use document::Document;

fn main() -> ExitCode {
    let launch = match cli::parse_args(env::args_os().skip(1)) {
        Ok(cli::Launch::Help) => {
            println!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(cli::Launch::Version) => {
            println!("mdedit {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("mdedit: {error}\n\n{}", cli::USAGE);
            return ExitCode::FAILURE;
        }
    };
    let home = document::home_dir();
    let launch_dir = match env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("mdedit: cannot read the current folder: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (paths, read_only, from_stdin) = match launch {
        cli::Launch::Edit(paths) => (paths, false, false),
        cli::Launch::View(paths) => (paths, true, false),
        cli::Launch::ViewStdin => (Vec::new(), true, true),
        cli::Launch::Help | cli::Launch::Version => unreachable!(),
    };
    // A single directory argument becomes the workspace root (V2-06).
    let dir_root = match paths.as_slice() {
        [only] => {
            let full = launch_dir.join(only);
            full.is_dir().then(|| full.canonicalize().unwrap_or(full))
        }
        _ => None,
    };
    let base = dir_root.clone().unwrap_or_else(|| launch_dir.clone());
    // Open every document first so file errors win over the terminal check.
    let targets: Vec<Option<std::path::PathBuf>> = if dir_root.is_some() || paths.is_empty() {
        vec![None]
    } else {
        paths.into_iter().map(Some).collect()
    };
    let mut documents = Vec::new();
    for target in targets {
        match Document::open(base.clone(), target, !read_only) {
            Ok(doc) => documents.push(doc),
            Err(error) => {
                eprintln!("mdedit: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    // With stdin piped, crossterm reads keys from /dev/tty instead.
    let input_ok = if from_stdin {
        std::fs::File::open("/dev/tty").is_ok()
    } else {
        io::stdin().is_terminal()
    };
    if !input_ok || !io::stdout().is_terminal() {
        eprintln!("mdedit: an interactive terminal is required for input and output");
        return ExitCode::FAILURE;
    }
    let mut documents = documents.into_iter();
    let Some(first) = documents.next() else {
        unreachable!("at least one target is opened");
    };
    let mut app = app::App::new(first, read_only, Box::new(clipboard::Pbcopy));
    let xdg = env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from);
    let (config, warning) =
        config::load(config::config_path(xdg.as_deref(), home.as_deref()).as_deref());
    app.apply_config(config, warning);
    for doc in documents {
        app.add_buffer(doc);
    }
    app.set_root(
        dir_root
            .clone()
            .unwrap_or_else(|| launch_dir.canonicalize().unwrap_or(launch_dir)),
    );
    if dir_root.is_some() {
        app.open_files();
    }
    if from_stdin {
        app.attach_stdin(stdin::StdinStream::spawn());
    }
    match ui::run(app, home) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mdedit: {error}");
            ExitCode::FAILURE
        }
    }
}
