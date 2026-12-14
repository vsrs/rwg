//! A window that opens where and as big as it was closed.
//!
//! The page sizes its window (ADR-0187) with a CSS function the
//! application registers (ADR-0075): `html { size: saved() }` (`size`,
//! ADR-0217). `saved()` answers the size read from a file - both axes at
//! once, an array of two - or `fit-content` when there's no file yet: the
//! first run fits the page. `saved(width)` / `saved(height)` answer one
//! axis. The position goes to the window's builder
//! (`WindowBuilder::position`). When the window closes, its hook writes
//! where it is and its page's size back (`Window::placement`). All of it is
//! one builder method, [`Remember::remembered`].
//!
//! The file is one line: `x y width height maximized` - the outer corner
//! in screen px, the page's size in DIP (where a maximized window restores
//! to), `1` when it was maximized.

use std::path::{Path, PathBuf};

use rwg::css::{CssEvalContext, CssEvaluator, CssExpectedType, CssExpr, CssFunction};
use rwg::css::{CssFunctionCall, CssFunctionError};
use rwg::{Size, Value, WindowBuilder, WindowPlacement};

pub const PAGE: &str = include_str!("page.html");

/// A window that remembers where it was: `Window::builder()
/// .html(PAGE).remembered(path).open()`.
pub trait Remember {
    /// Open as the window was last closed - `path`'s position, maximized
    /// state, and its page's size through the window's own `saved()` CSS
    /// function - and save it there again when it closes. With no file the
    /// window opens centred and `saved()` says `fit-content`.
    ///
    /// It sets the window's `on_close_requested`: a hook set after it
    /// replaces it (and one set before is replaced).
    fn remembered(self, path: impl Into<PathBuf>) -> Self;
}

impl Remember for WindowBuilder {
    fn remembered(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let saved = WindowConfig::load(&path);
        // this window's own: another remembered window has its own file
        let mut builder = self.css_function("saved", SavedSize(saved.map(|s| s.size)));
        if let Some(s) = saved {
            builder = builder
                .position(s.position.0, s.position.1)
                .maximized(s.maximized);
        }
        // still open here, so it can say where it is
        builder.on_close_requested(move |window, _| {
            if let Some(p) = window.placement()
                && let Err(e) = WindowConfig::from(p).save(&path)
            {
                eprintln!("saving the window: {e}");
            }
            true
        })
    }
}

/// What the file keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowConfig {
    /// the window's outer top-left corner, screen px
    pub position: (i32, i32),
    /// the page's size, DIP
    pub size: Size,
    /// it was maximized; `position` and `size` are where it restores to
    pub maximized: bool,
}

impl From<WindowPlacement> for WindowConfig {
    fn from(p: WindowPlacement) -> Self {
        WindowConfig {
            position: p.position,
            size: p.size,
            maximized: p.maximized,
        }
    }
}

impl WindowConfig {
    /// The saved placement in `path`; `None` when there's no file, or it isn't
    /// four or five numbers (a file without the fifth isn't maximized).
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let n: Vec<f32> = text
            .split_whitespace()
            .map(|w| w.parse().ok())
            .collect::<Option<_>>()?;
        let (x, y, w, h, max) = match n[..] {
            [x, y, w, h] => (x, y, w, h, 0.0),
            [x, y, w, h, max] => (x, y, w, h, max),
            _ => return None,
        };
        Some(WindowConfig {
            position: (x as i32, y as i32),
            size: Size::new(w, h),
            maximized: max != 0.0,
        })
    }

    /// Write `saved` to `path`, making its folder.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let WindowConfig {
            position: (x, y),
            size,
            maximized,
        } = *self;
        // a tenth of a DIP: a whole number of px at the usual scales, so the
        // window reopens to the pixel
        std::fs::write(
            path,
            format!(
                "{x} {y} {:.1} {:.1} {}\n",
                size.w,
                size.h,
                u8::from(maximized)
            ),
        )
    }
}

/// `saved()`: the saved width and height (an array of two, which `size`
/// takes as both axes); `saved(width)` / `saved(height)`: one of them;
/// `fit-content` when nothing is saved.
pub struct SavedSize(pub Option<Size>);

impl CssFunction for SavedSize {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        _: &mut CssEvaluator<'_>,
        _: CssExpectedType,
        _: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let axis = match call.positional.as_slice() {
            [] => None,
            [CssExpr::Ident(a)] => Some(a.to_ascii_lowercase()),
            _ => return Err(CssFunctionError::new("saved([width | height])")),
        };
        let Some(size) = self.0 else {
            // nothing saved yet: the page fits its content
            return Ok(Value::string("fit-content"));
        };
        let Some(axis) = axis else {
            return Ok(Value::Array(vec![Value::dip(size.w), Value::dip(size.h)]));
        };
        match axis.as_str() {
            "width" => Ok(Value::dip(size.w)),
            "height" => Ok(Value::dip(size.h)),
            other => Err(CssFunctionError::new(format!(
                "saved({other}): width or height"
            ))),
        }
    }
}
