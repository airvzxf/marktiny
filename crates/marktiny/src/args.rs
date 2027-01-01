//! Command-line arguments of `marktiny`.

use std::path::PathBuf;

use anyhow::{Result, bail};

/// Color output mode for terminal rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// Emit ANSI sequences only when `stdout` is an interactive TTY.
    Auto,
    /// Always emit ANSI TrueColor sequences and OSC-8 links.
    Always,
    /// Emit plain UTF-8 text with zero ANSI escape sequences.
    Never,
}

/// Parsed CLI configuration for `marktiny`.
#[derive(Debug, Clone)]
pub struct CliArgs {
    /// Optional input Markdown file path (`None` reads from `stdin`).
    pub path: Option<PathBuf>,
    /// Target column width.
    pub width: usize,
    /// Explicit dark/light override.
    pub dark_override: Option<bool>,
    /// ANSI color mode.
    pub color: ColorMode,
    /// Show usage help.
    pub show_help: bool,
}

/// Parses command-line arguments from `std::env::args_os()`.
pub fn parse_args() -> Result<CliArgs> {
    use lexopt::prelude::*;

    let tty_width = terminal_size::terminal_size().map(|(w, _)| usize::from(w.0));
    let env_width = std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let default_width = tty_width.or(env_width).map_or(100, |w| w.clamp(40, 320));

    let mut path: Option<PathBuf> = None;
    let mut width = default_width;
    let mut dark_override = None;
    let mut color = ColorMode::Auto;
    let mut show_help = false;

    let mut parser = lexopt::Parser::from_env();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => show_help = true,
            Long("width") => {
                let raw: usize = parser.value()?.parse()?;
                width = raw.clamp(40, 400);
            }
            Long("light") => dark_override = Some(false),
            Long("dark") => dark_override = Some(true),
            Long("plain") => color = ColorMode::Never,
            Long("color") => {
                let val = parser.value()?.string()?;
                color = match val.as_str() {
                    "auto" => ColorMode::Auto,
                    "always" => ColorMode::Always,
                    "never" => ColorMode::Never,
                    other => {
                        bail!("invalid --color value '{other}' (expected auto, always, never)")
                    }
                };
            }
            Value(val) => {
                let p = PathBuf::from(val);
                if p.as_os_str() == "-" {
                    path = None;
                } else if path.is_none() {
                    path = Some(p);
                } else {
                    bail!("unexpected extra positional argument: {}", p.display());
                }
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    Ok(CliArgs {
        path,
        width,
        dark_override,
        color,
        show_help,
    })
}

/// Returns the English CLI usage message.
#[must_use]
pub const fn help_text() -> &'static str {
    "\
marktiny — Markdown viewer for the terminal

USAGE:
    marktiny [OPTIONS] [FILE]
    cat README.md | marktiny [OPTIONS]

OPTIONS:
    --width <COLS>         Wrap width in columns (default: terminal width, $COLUMNS, or 100)
    --dark / --light       Force KDE Breeze Dark or Light palette
    --plain                Disable ANSI colors and OSC-8 links
    --color <MODE>         Color output: auto, always, never (default: auto)
    -h, --help             Print this help message
"
}
