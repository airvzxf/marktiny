//! Command-line arguments of `marktiny-gui`.

use std::path::PathBuf;

use anyhow::{Result, bail};

/// Parsed launch arguments of `marktiny-gui`.
#[derive(Debug, Clone)]
pub struct GuiArgs {
    /// Optional Markdown file path to open.
    pub path: Option<PathBuf>,
    /// Launch as a centered KDE KWin floating QuickLook overlay (`zwlr_layer_shell_v1`).
    pub quicklook: bool,
    /// Explicit dark/light override (`None` = auto-detect from `~/.config/kdeglobals`).
    pub dark_override: Option<bool>,
    /// Present frame #1 on KDE Wayland, print startup ms, and exit `0`.
    pub bench_first_frame: bool,
    /// Render frame #1 headlessly to PNG and exit `0` without opening a window.
    pub render_png: Option<PathBuf>,
    /// Requested window/overlay/PNG width in logical pixels.
    pub width: u32,
    /// Requested window/overlay/PNG height in logical pixels.
    pub height: u32,
    /// Optional initial block index to jump to on launch.
    pub jump_block: Option<usize>,
    /// Start with the Table of Contents sidebar hidden.
    pub no_toc: bool,
    /// Show usage help.
    pub show_help: bool,
}

/// Parses command-line arguments from `std::env::args_os()`.
pub fn parse_args() -> Result<GuiArgs> {
    use lexopt::prelude::*;

    let mut path: Option<PathBuf> = None;
    let mut quicklook = false;
    let mut dark_override = None;
    let mut bench_first_frame = false;
    let mut render_png = None;
    let mut width_opt: Option<u32> = None;
    let mut height_opt: Option<u32> = None;
    let mut jump_block: Option<usize> = None;
    let mut no_toc = false;
    let mut show_help = false;

    let mut parser = lexopt::Parser::from_env();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => show_help = true,
            Long("quicklook") | Short('Q') => quicklook = true,
            Long("light") => dark_override = Some(false),
            Long("dark") => dark_override = Some(true),
            Long("bench-first-frame") => bench_first_frame = true,
            Long("render-png") => render_png = Some(PathBuf::from(parser.value()?)),
            Long("width") => {
                let raw: u32 = parser.value()?.parse()?;
                width_opt = Some(raw.clamp(360, 4096));
            }
            Long("height") => {
                let raw: u32 = parser.value()?.parse()?;
                height_opt = Some(raw.clamp(280, 4096));
            }
            Long("jump-block") => {
                let raw: usize = parser.value()?.parse()?;
                jump_block = Some(raw);
            }
            Long("no-toc") => no_toc = true,
            Value(val) => {
                let p = PathBuf::from(val);
                if path.is_none() {
                    path = Some(p);
                } else {
                    bail!("unexpected extra positional argument: {}", p.display());
                }
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let (default_w, default_h) = if quicklook { (1040, 760) } else { (1280, 800) };

    Ok(GuiArgs {
        path,
        quicklook,
        dark_override,
        bench_first_frame,
        render_png,
        width: width_opt.unwrap_or(default_w),
        height: height_opt.unwrap_or(default_h),
        jump_block,
        no_toc,
        show_help,
    })
}

/// Returns the English GUI usage message.
#[must_use]
pub const fn help_text() -> &'static str {
    "\
marktiny-gui — Markdown viewer for Wayland desktops

USAGE:
    marktiny-gui [OPTIONS] [FILE]

OPTIONS:
    --quicklook, -Q            Open as a floating KDE KWin Wayland overlay (zwlr_layer_shell_v1)
    --dark / --light           Force KDE Breeze Dark or Light palette
    --width <PX>               Initial width (default: 1280 window / 1040 quicklook)
    --height <PX>              Initial height (default: 800 window / 760 quicklook)
    --jump-block <INDEX>       Jump directly to a 0-based block index on open
    --no-toc                   Hide the Table of Contents sidebar on open
    --bench-first-frame        Present frame #1 on Wayland, print startup ms, and exit
    --render-png <OUT.PNG>     Render frame #1 headlessly to PNG and exit
    -h, --help                 Print this help message

KEYBINDINGS:
    Wheel / j / k / Up / Down  Smooth 120Hz VSync scroll (native wl_pointer value120)
    Space (QuickLook: close)   Page down in normal window / instant dismiss in QuickLook
    PgDn / PgUp / g / G        Page / jump top / jump bottom
    /                          Search bar (Enter/n: next, Shift+Enter/N: prev, Esc: close)
    t                          Toggle Table of Contents sidebar
    d                          Toggle Breeze Dark / Breeze Light
    + / - / 0                  Zoom in / out / reset (preserves reading position)
    y / Ctrl+C                 Copy focused or top block to Wayland clipboard
    r                          Reload from disk
    q / Esc (QuickLook)        Quit
"
}
