//! Optional flat `config.ini` parser (`~/.config/marktiny/config.ini`) with zero `serde` overhead.

use std::path::PathBuf;

/// Pragmatic viewer typography configuration loaded from `~/.config/marktiny/config.ini`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewerConfig {
    /// Base body font size in logical pixels (`10.0..=32.0`, default `15.0`).
    pub font_size: f32,
    /// Maximum centered reading column width in logical pixels (`480.0..=1400.0`, default `820.0`).
    pub max_width: f32,
    /// Line-height multiplier relative to font size (`1.15..=2.2`, default `1.55`).
    pub line_height: f32,
}

impl Default for ViewerConfig {
    fn default() -> Self {
        Self {
            font_size: 15.0,
            max_width: 820.0,
            line_height: 1.55,
        }
    }
}

impl ViewerConfig {
    /// Loads `~/.config/marktiny/config.ini` if present, falling back to safe defaults.
    #[must_use]
    pub fn load_or_default() -> Self {
        if let Some(path) = config_ini_path()
            && let Ok(content) = std::fs::read_to_string(path)
        {
            return Self::parse_ini(&content);
        }
        Self::default()
    }

    /// Parses flat `key=value` lines into a clamped [`ViewerConfig`].
    #[must_use]
    pub fn parse_ini(content: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty()
                || line.starts_with('#')
                || line.starts_with(';')
                || line.starts_with('[')
            {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            match key {
                "font_size" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.font_size = v.clamp(10.0, 32.0);
                    }
                }
                "max_width" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.max_width = v.clamp(480.0, 1400.0);
                    }
                }
                "line_height" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        cfg.line_height = v.clamp(1.15, 2.2);
                    }
                }
                _ => {}
            }
        }
        cfg
    }
}

fn config_ini_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("marktiny").join("config.ini"));
    }
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("marktiny")
            .join("config.ini"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_clamps_flat_ini_values() {
        let raw = "\
# Comment line
font_size = 18
max_width = 900
line_height = 1.65
unknown = ignored
";
        let cfg = ViewerConfig::parse_ini(raw);
        assert!((cfg.font_size - 18.0).abs() < f32::EPSILON);
        assert!((cfg.max_width - 900.0).abs() < f32::EPSILON);
        assert!((cfg.line_height - 1.65).abs() < f32::EPSILON);

        let extreme = "font_size=999\nmax_width=10\nline_height=0.1\n";
        let clamped = ViewerConfig::parse_ini(extreme);
        assert!((clamped.font_size - 32.0).abs() < f32::EPSILON);
        assert!((clamped.max_width - 480.0).abs() < f32::EPSILON);
        assert!((clamped.line_height - 1.15).abs() < f32::EPSILON);
    }
}
