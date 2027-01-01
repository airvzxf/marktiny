//! Markdown viewer for the terminal.

mod args;
mod render;

use std::io::{self, BufWriter, ErrorKind, IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};
use marktiny_core::{BreezePalette, DocumentIndex};

use crate::args::{ColorMode, help_text, parse_args};
use crate::render::render_document;

fn main() -> Result<()> {
    let args = parse_args()?;
    if args.show_help {
        print!("{}", help_text());
        return Ok(());
    }

    let index = if let Some(ref path) = args.path {
        DocumentIndex::from_path(path)
            .with_context(|| format!("failed to load '{}'", path.display()))?
    } else if !io::stdin().is_terminal() {
        let mut bytes = Vec::new();
        io::stdin()
            .read_to_end(&mut bytes)
            .context("failed to read Markdown from stdin")?;
        DocumentIndex::from_bytes(bytes).context("invalid UTF-8 on stdin")?
    } else {
        bail!("no input file provided (pass a path or pipe Markdown via stdin; see --help)");
    };

    let use_ansi = match args.color {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => io::stdout().is_terminal(),
    };
    let palette = BreezePalette::from_kdeglobals_or_default(args.dark_override);

    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    if let Err(err) = render_document(&index, &mut writer, args.width, use_ansi, &palette) {
        if err.kind() == ErrorKind::BrokenPipe {
            return Ok(());
        }
        return Err(err.into());
    }
    if let Err(err) = writer.flush()
        && err.kind() != ErrorKind::BrokenPipe
    {
        return Err(err.into());
    }
    Ok(())
}
