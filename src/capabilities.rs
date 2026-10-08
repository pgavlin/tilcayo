use std::io;

use crossterm::terminal;

/// The terminal viewport dimensions in cells and, when available, pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    /// Number of character-cell columns.
    pub columns: u16,
    /// Number of character-cell rows.
    pub rows: u16,
    /// Viewport width in pixels, if reported by the terminal.
    pub width_px: Option<u16>,
    /// Viewport height in pixels, if reported by the terminal.
    pub height_px: Option<u16>,
}

impl TerminalSize {
    /// Queries the current terminal viewport size.
    pub fn current() -> io::Result<Self> {
        let (columns, rows) = terminal::size()?;
        let pixels = terminal::window_size()
            .ok()
            .filter(|size| size.width > 0 && size.height > 0);
        Ok(Self {
            columns,
            rows,
            width_px: pixels.as_ref().map(|size| size.width),
            height_px: pixels.as_ref().map(|size| size.height),
        })
    }
}

/// Logical dots per inch reported by the terminal for its active window.
///
/// This reflects UI/font scaling, not necessarily the monitor's physical DPI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalDpi {
    x: f64,
    y: f64,
}

impl LogicalDpi {
    /// Creates a logical-DPI value when both axes are finite and in the
    /// supported range of 1 through 1000 DPI.
    pub fn new(x: f64, y: f64) -> Option<Self> {
        (valid_dpi(x) && valid_dpi(y)).then_some(Self { x, y })
    }

    /// Returns the horizontal logical DPI.
    pub fn x(self) -> f64 {
        self.x
    }

    /// Returns the vertical logical DPI.
    pub fn y(self) -> f64 {
        self.y
    }
}

// Construction rejects NaN, so LogicalDpi's equality is reflexive.
impl Eq for LogicalDpi {}

fn valid_dpi(value: f64) -> bool {
    value.is_finite() && (1.0..=1000.0).contains(&value)
}

/// Font faces and point size reported by Kitty for its active window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalFontInfo {
    family: Option<String>,
    bold: Option<String>,
    italic: Option<String>,
    bold_italic: Option<String>,
    size_points: Option<f64>,
}

impl TerminalFontInfo {
    pub(crate) fn new(
        family: Option<String>,
        bold: Option<String>,
        italic: Option<String>,
        bold_italic: Option<String>,
        size_points: Option<f64>,
    ) -> Self {
        Self {
            family,
            bold,
            italic,
            bold_italic,
            size_points: size_points.filter(|value| value.is_finite() && *value > 0.0),
        }
    }

    /// Returns the regular face's PostScript name.
    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// Returns the bold face's PostScript name.
    pub fn bold(&self) -> Option<&str> {
        self.bold.as_deref()
    }

    /// Returns the italic face's PostScript name.
    pub fn italic(&self) -> Option<&str> {
        self.italic.as_deref()
    }

    /// Returns the bold-italic face's PostScript name.
    pub fn bold_italic(&self) -> Option<&str> {
        self.bold_italic.as_deref()
    }

    /// Returns the configured font size in points.
    pub fn size_points(&self) -> Option<f64> {
        self.size_points
    }
}

// Construction rejects NaN, so TerminalFontInfo's equality is reflexive.
impl Eq for TerminalFontInfo {}

/// An RGB color reported by the terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalColor {
    red: u8,
    green: u8,
    blue: u8,
}

impl TerminalColor {
    /// Creates an RGB terminal color.
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// Returns the color as red, green, and blue components.
    pub const fn rgb(self) -> [u8; 3] {
        [self.red, self.green, self.blue]
    }
}

/// Default text and canvas colors reported by the terminal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TerminalColors {
    foreground: Option<TerminalColor>,
    background: Option<TerminalColor>,
}

impl TerminalColors {
    pub(crate) const fn new(
        foreground: Option<TerminalColor>,
        background: Option<TerminalColor>,
    ) -> Self {
        Self {
            foreground,
            background,
        }
    }

    /// Returns the terminal's default foreground color.
    pub const fn foreground(self) -> Option<TerminalColor> {
        self.foreground
    }

    /// Returns the terminal's default background color.
    pub const fn background(self) -> Option<TerminalColor> {
        self.background
    }
}

/// Terminal features and geometry known to Tilcayo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalCapabilities {
    /// Whether Kitty graphics support was detected.
    pub kitty_graphics: bool,
    /// Whether Kitty keyboard enhancements are supported.
    pub kitty_keyboard: bool,
    /// Whether Tilcayo requests pixel-coordinate mouse reporting.
    pub pixel_mouse_requested: bool,
    /// Logical DPI reported by Kitty, when actively probed.
    pub logical_dpi: Option<LogicalDpi>,
    /// Active Kitty font faces and point size, when actively probed.
    pub font: TerminalFontInfo,
    /// Default foreground and background colors, when actively probed.
    pub colors: TerminalColors,
    /// Current terminal viewport size.
    pub size: TerminalSize,
}

impl TerminalCapabilities {
    /// Conservative discovery without consuming terminal input. Graphics is
    /// inferred only from Kitty's environment marker; active queries belong to
    /// an isolated startup phase once their replies are exposed by our parser.
    pub fn detect() -> io::Result<Self> {
        Ok(Self {
            kitty_graphics: std::env::var_os("KITTY_WINDOW_ID").is_some(),
            kitty_keyboard: terminal::supports_keyboard_enhancement().unwrap_or(false),
            pixel_mouse_requested: true,
            logical_dpi: None,
            font: TerminalFontInfo::default(),
            colors: TerminalColors::default(),
            size: TerminalSize::current()?,
        })
    }
}
