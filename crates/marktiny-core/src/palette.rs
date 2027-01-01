//! KDE Plasma 6 Breeze palette loader reading `~/.config/kdeglobals` without `serde`.

use std::path::PathBuf;

use crate::parser::AlertKind;

/// 24-bit sRGB color value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
}

impl Rgb {
    /// Constructs an sRGB color triplet.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Returns `true` if the color's perceptual luminance is below mid-gray.
    #[must_use]
    pub fn is_dark(self) -> bool {
        let luma =
            0.299 * f32::from(self.r) + 0.587 * f32::from(self.g) + 0.114 * f32::from(self.b);
        luma < 128.0
    }
}

/// KDE Breeze color palette shared across `marktiny`, `marktiny-render`, and `marktiny-gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BreezePalette {
    /// `true` for dark themes, `false` for light themes.
    pub is_dark: bool,
    /// Main document canvas background (`[Colors:View] BackgroundNormal`).
    pub bg_canvas: Rgb,
    /// Window / sidebar / toolbar chrome background (`[Colors:Window] BackgroundNormal`).
    pub bg_chrome: Rgb,
    /// Alternate surface used for code blocks and table headers (`[Colors:View] BackgroundAlternate`).
    pub bg_code: Rgb,
    /// Primary body text foreground (`[Colors:View] ForegroundNormal`).
    pub fg_primary: Rgb,
    /// Secondary/muted metadata foreground (`[Colors:View] ForegroundInactive`).
    pub fg_muted: Rgb,
    /// Primary accent / selection highlight (`[Colors:Selection] BackgroundNormal`).
    pub accent: Rgb,
    /// Hyperlink color (`[Colors:View] ForegroundLink`).
    pub link: Rgb,
    /// Subtle divider and panel border color.
    pub border: Rgb,
    /// Alert badge accent for `[!NOTE]`.
    pub alert_note: Rgb,
    /// Alert badge accent for `[!TIP]`.
    pub alert_tip: Rgb,
    /// Alert badge accent for `[!IMPORTANT]`.
    pub alert_important: Rgb,
    /// Alert badge accent for `[!WARNING]`.
    pub alert_warning: Rgb,
    /// Alert badge accent for `[!CAUTION]`.
    pub alert_caution: Rgb,
}

impl BreezePalette {
    /// Compiled-in KDE Plasma 6 Breeze Dark palette.
    #[must_use]
    pub const fn breeze_dark() -> Self {
        Self {
            is_dark: true,
            bg_canvas: Rgb::new(27, 30, 32),         // #1b1e20
            bg_chrome: Rgb::new(35, 38, 41),         // #232629
            bg_code: Rgb::new(42, 46, 50),           // #2a2e32
            fg_primary: Rgb::new(239, 240, 241),     // #eff0f1
            fg_muted: Rgb::new(161, 169, 177),       // #a1a9b1
            accent: Rgb::new(61, 174, 233),          // #3daee9
            link: Rgb::new(61, 174, 233),            // #3daee9
            border: Rgb::new(66, 73, 80),            // #424950
            alert_note: Rgb::new(61, 174, 233),      // Breeze Blue
            alert_tip: Rgb::new(39, 174, 96),        // Breeze Green
            alert_important: Rgb::new(155, 89, 182), // Purple
            alert_warning: Rgb::new(246, 116, 0),    // Breeze Orange
            alert_caution: Rgb::new(218, 68, 83),    // Breeze Red
        }
    }

    /// Compiled-in KDE Plasma 6 Breeze Light palette.
    #[must_use]
    pub const fn breeze_light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: Rgb::new(255, 255, 255), // #ffffff
            bg_chrome: Rgb::new(239, 240, 241), // #eff0f1
            bg_code: Rgb::new(244, 245, 246),   // #f4f5f6
            fg_primary: Rgb::new(35, 38, 41),   // #232629
            fg_muted: Rgb::new(112, 125, 138),  // #707d8a
            accent: Rgb::new(61, 174, 233),     // #3daee9
            link: Rgb::new(41, 128, 185),       // #2980b9
            border: Rgb::new(189, 195, 199),    // #bdc3c7
            alert_note: Rgb::new(41, 128, 185),
            alert_tip: Rgb::new(39, 174, 96),
            alert_important: Rgb::new(142, 68, 173),
            alert_warning: Rgb::new(211, 84, 0),
            alert_caution: Rgb::new(192, 57, 43),
        }
    }

    /// Returns the themed accent color for a GitHub alert callout kind.
    #[must_use]
    pub const fn alert_color(&self, kind: AlertKind) -> Rgb {
        match kind {
            AlertKind::Note => self.alert_note,
            AlertKind::Tip => self.alert_tip,
            AlertKind::Important => self.alert_important,
            AlertKind::Warning => self.alert_warning,
            AlertKind::Caution => self.alert_caution,
        }
    }

    /// Loads colors from `~/.config/kdeglobals` (`[Colors:View]`, `[Colors:Window]`,
    /// `[Colors:Selection]`), falling back cleanly to compiled-in Breeze Dark or Breeze Light.
    #[must_use]
    pub fn from_kdeglobals_or_default(dark_override: Option<bool>) -> Self {
        if let Some(path) = kdeglobals_path()
            && let Ok(content) = std::fs::read_to_string(path)
        {
            return Self::parse_kdeglobals(&content, dark_override);
        }

        match dark_override {
            Some(false) => Self::breeze_light(),
            Some(true) | None => Self::breeze_dark(),
        }
    }

    /// Parses KDE `kdeglobals` INI content into a [`BreezePalette`].
    #[must_use]
    pub fn parse_kdeglobals(content: &str, dark_override: Option<bool>) -> Self {
        let mut view_bg = None;
        let mut view_bg_alt = None;
        let mut view_fg = None;
        let mut view_fg_muted = None;
        let mut view_link = None;
        let mut window_bg = None;
        let mut selection_bg = None;

        let mut section = "";
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = inner;
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let Some(rgb) = parse_rgb_triplet(val.trim()) else {
                continue;
            };

            match (section, key) {
                ("Colors:View", "BackgroundNormal") => view_bg = Some(rgb),
                ("Colors:View", "BackgroundAlternate") => view_bg_alt = Some(rgb),
                ("Colors:View", "ForegroundNormal") => view_fg = Some(rgb),
                ("Colors:View", "ForegroundInactive") => view_fg_muted = Some(rgb),
                ("Colors:View", "ForegroundLink") => view_link = Some(rgb),
                ("Colors:Window", "BackgroundNormal") => window_bg = Some(rgb),
                ("Colors:Selection", "BackgroundNormal") => selection_bg = Some(rgb),
                _ => {}
            }
        }

        let detected_dark = view_bg.or(window_bg).is_none_or(Rgb::is_dark);

        if let Some(want_dark) = dark_override
            && want_dark != detected_dark
        {
            let mut base = if want_dark {
                Self::breeze_dark()
            } else {
                Self::breeze_light()
            };
            if let Some(accent) = selection_bg {
                base.accent = accent;
            }
            return base;
        }

        let mut palette = if detected_dark {
            Self::breeze_dark()
        } else {
            Self::breeze_light()
        };
        if let Some(c) = view_bg {
            palette.bg_canvas = c;
        }
        if let Some(c) = window_bg {
            palette.bg_chrome = c;
        }
        if let Some(c) = view_bg_alt {
            palette.bg_code = c;
        }
        if let Some(c) = view_fg {
            palette.fg_primary = c;
        }
        if let Some(c) = view_fg_muted {
            palette.fg_muted = c;
        }
        if let Some(c) = selection_bg {
            palette.accent = c;
        }
        if let Some(c) = view_link {
            palette.link = c;
        }
        palette
    }
}

fn kdeglobals_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("kdeglobals"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config").join("kdeglobals"))
}

fn parse_rgb_triplet(value: &str) -> Option<Rgb> {
    let mut parts = value.split(',');
    let r = parts.next()?.trim().parse::<u8>().ok()?;
    let g = parts.next()?.trim().parse::<u8>().ok()?;
    let b = parts.next()?.trim().parse::<u8>().ok()?;
    Some(Rgb::new(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kdeglobals_colors_and_respects_override() {
        let sample = "\
[Colors:View]
BackgroundNormal=20,22,24
BackgroundAlternate=30,34,38
ForegroundNormal=240,241,242
ForegroundInactive=150,155,160
ForegroundLink=70,180,240

[Colors:Window]
BackgroundNormal=32,36,40

[Colors:Selection]
BackgroundNormal=61,174,233
";
        let auto = BreezePalette::parse_kdeglobals(sample, None);
        assert!(auto.is_dark);
        assert_eq!(auto.bg_canvas, Rgb::new(20, 22, 24));
        assert_eq!(auto.accent, Rgb::new(61, 174, 233));

        let forced_light = BreezePalette::parse_kdeglobals(sample, Some(false));
        assert!(!forced_light.is_dark);
        assert_eq!(
            forced_light.bg_canvas,
            BreezePalette::breeze_light().bg_canvas
        );
        assert_eq!(forced_light.accent, Rgb::new(61, 174, 233));
    }
}
