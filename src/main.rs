mod app;
mod cli;
mod clipboard;
mod config;
mod document;
#[allow(dead_code)] // Wired into the Navigator in the next commit.
mod outline;
mod stdin;
mod ui;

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
    let launch_dir = match env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("mdedit: cannot read the current folder: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (path, read_only, from_stdin) = match launch {
        cli::Launch::Edit(path) => (path, false, false),
        cli::Launch::View(path) => (Some(path), true, false),
        cli::Launch::ViewStdin => (None, true, true),
        cli::Launch::Help | cli::Launch::Version => unreachable!(),
    };
    // Open the document first so file errors win over the terminal check.
    let document = match Document::open(launch_dir, path, !read_only) {
        Ok(doc) => doc,
        Err(error) => {
            eprintln!("mdedit: {error}");
            return ExitCode::FAILURE;
        }
    };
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
    let mut app = app::App::new(document, read_only, Box::new(clipboard::Pbcopy));
    let home = document::home_dir();
    let xdg = env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from);
    let (config, warning) =
        config::load(config::config_path(xdg.as_deref(), home.as_deref()).as_deref());
    app.apply_config(config, warning);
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
