mod app;
mod cli;
mod clipboard;
mod document;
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
    let (path, read_only) = match launch {
        cli::Launch::Edit(path) => (path, false),
        cli::Launch::View(path) => (Some(path), true),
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
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!("mdedit: an interactive terminal is required for input and output");
        return ExitCode::FAILURE;
    }
    let app = app::App::new(document, read_only, Box::new(clipboard::Pbcopy));
    match ui::run(app, document::home_dir()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mdedit: {error}");
            ExitCode::FAILURE
        }
    }
}
