//! # rwg
//!
//! rwg is an HTML/CSS UI engine in Rust with native hosts for Windows
//! (`win`), macOS (`mac`) and Linux (`x11`, `wayland`). These features are enabled by default.
//!
//! The `rwg` crate re-exports the engine API. See the [installation
//! guide](https://rwg.rs/getting-started/installation/) for dependencies
//! and optional features. To open a window:
//!
//! ```no_run
//! # #[cfg(all(windows, feature = "win"))]
//! rwg::run_window("hello", "<p>Hello, <b>world</b></p>").unwrap();
//! ```
//!
//! Several windows, and what every window's document shares:
//!
//! ```no_run
//! # #[cfg(all(windows, feature = "win"))] {
//! rwg::add_css("body { font-family: system-ui }");
//! let main = rwg::Window::builder().title("Main").html("<p>main</p>").open();
//! rwg::Window::builder().owner(main).html("<p>tools</p>").open();
//! rwg::run().unwrap();
//! # }
//! ```
//!
//! The engine is **single-threaded**: create a [`Document`], feed it
//! HTML/CSS, drive it with [`Document::pump`], and hand its
//! [`display_list`](Document::display_list) to a backend - which is what the
//! `win` module does for you. Headless:
//!
//! ```
//! use rwg::{Document, Size};
//! let mut doc = Document::new();
//! doc.set_viewport(Size::new(320.0, 240.0));
//! doc.load_html("<style>b{color:#c00}</style><p>hello <b>world</b></p>");
//! let mut measure = rwg::CrudeText;
//! doc.pump(&mut measure);
//! assert!(!doc.display_list().is_empty());
//! ```
//!
//! The `rwg-*` crates underneath stay usable on their own (a custom
//! backend, a tool that only needs the CSS parser); the facade decides
//! nothing they don't - it only gathers them.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

extern crate self as rwg;

/// Open a Linux desktop window or start the platform loop.
#[cfg(all(target_os = "linux", any(feature = "x11", feature = "wayland")))]
pub use rwg_linux::{run, run_window};

#[cfg(feature = "table")]
pub use rwg_engine::table;
#[cfg(feature = "tree")]
pub use rwg_engine::tree;

pub use rwg_diagnostics::{
    Diagnostic, DiagnosticLevel, DiagnosticSink, Diagnostics, SourceLocation,
};
/// Open one window and run the loop until it closes; run the loop for the
/// windows opened with [`Window::builder`] (ADR-0214). Feature `mac`; the
/// macOS host is under way (ADR-0238, ADR-0241).
#[cfg(all(target_os = "macos", feature = "mac"))]
pub use rwg_mac::{run, run_window};
/// Open one window and run the loop until it closes; run the loop for the
/// windows opened with [`Window::builder`] (ADR-0214). Feature `win`.
#[cfg(all(windows, feature = "win"))]
pub use rwg_win::{run, run_window};

/// The host's windows (ADR-0214): open one with [`Window::builder`].
#[cfg(feature = "vsync")]
pub use rwg_engine::FramePacing;
/// A resource's address: the `url` crate's (docs.rs), not a copy of it here.
#[doc(no_inline)]
pub use rwg_engine::Url;
pub use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};
#[cfg(feature = "system-drag-drop")]
pub use rwg_engine::drag_drop::{
    DataObject, DragData, DropError, DropHandler, DropOutcome, DroppedFile, DroppedFileKind,
    FileDropHandler,
};
#[cfg(all(
    any(windows, target_os = "macos", target_os = "linux"),
    feature = "system-drag-drop"
))]
pub use rwg_engine::drag_drop::{Drag, DragResult};
/// Optional native open/save file selection, available without scripting.
#[cfg(feature = "system-dialogs")]
pub use rwg_engine::system_dialogs as dialogs;
pub use rwg_engine::window::{main_window, on_close_requested, quit, set_quit_when, windows};
pub use rwg_engine::{
    Behavior, BehaviorCtx, CaretBlink, ContentSize, CrudeText, CursorIcon, Describe, Document,
    DocumentError, DocumentRemote, ErrorCode, FieldText, LoadError, PumpStats, ResourceResponse,
    ResourceState, SchemeHandler, ScriptProperty, SelectOption, TextRun, ThemePreference,
    TitleChromeMode, Tooltip, TooltipHit, TooltipKey, ViewRequest, crude_text_measure,
};
#[cfg(feature = "script")]
pub use rwg_engine::{ModuleLimits, ScriptError, ScriptResult};
/// Typed conversion traits used by Rust-backed ES modules.
#[cfg(feature = "native-modules")]
pub mod script {
    pub use rwg_engine::__native::{
        Ctx as JsContext, Error as JsError, FromJs, IntoJs, JsValue, Object as JsObject,
        Result as JsResult,
    };
}

#[doc(hidden)]
#[cfg(feature = "native-modules")]
pub mod __native {
    pub use rwg_engine::__native::*;
}

pub use rwg_engine::{
    QuitWhen, SelectPopupPlacement, Window, WindowBuilder, WindowError, WindowPlacement,
};
#[cfg(feature = "native-modules")]
pub use rwg_script_macros::{FromJs, IntoJs, es_module};

/// Rust functions for every document's script (ADR-0167, ADR-0213).
#[cfg(feature = "script")]
pub use rwg_engine::host::{Call, expose};

/// The host (ADR-0213): every document of the UI thread shares these -
/// scheme handlers, the resource cache, the diagnostics sink, CSS
/// functions, behaviors and the application's style sheets.
pub use rwg_engine::host::{
    add_css, attach_behavior, diagnostics, register_behavior, register_css_function,
    register_scheme, set_clipboard, set_diagnostics, set_resource_cache_limit,
};

/// The accessibility tree (ADR-0201, ADR-0209): [`Document::accessibility_tree`],
/// and the [`accesskit`] types it's made of.
#[cfg(feature = "a11y")]
pub use rwg_engine::{AccessibilitySent, accesskit};

/// View-Transitions-style effects (ADR-0098): [`Document::start_view_transition`].
pub use rwg_engine::view_transition;

/// `<textarea>` highlighting (ADR-0141 section 5): [`Document::set_highlighter`].
#[cfg(feature = "textarea")]
pub use rwg_engine::highlight;

/// Input event types - for listeners ([`Document::on`]) and for a host
/// feeding pointer / key input to a [`Document`].
pub mod events {
    pub use rwg_engine::events::{
        AnimationData, ClipboardData, Composition, CompositionData, EditAction, Event, EventCtx,
        EventData, InputData, InputType, KeyData, ListenerId, Modifiers, MouseButton, MouseData,
        Phase, TextInputState, TransitionData, WheelData,
    };
    /// Keyboard key values (ADR-0190): what a key event's `key`, `code`
    /// and `location` are.
    pub use rwg_engine::{Code, Key, Location, NamedKey};
    /// Event types (ADR-0191): the engine's kinds, or a script's own name.
    pub use rwg_engine::{EventKind, EventType, UnloadReason};
}

/// What a platform host (a window backend: `rwg-win`, `rwg-mac`) exchanges with the
/// [`Document`] beyond input events: requests the engine can't fulfil
/// itself (a `<select>` dropdown, a chrome button) and the geometry it
/// answers hit-tests with. An application using a ready host doesn't need
/// these.
pub mod host {
    pub use rwg_engine::host::{purge_unused_resources, set_waker};
    pub use rwg_engine::window::{
        Platform, PlatformGuard, WindowSpec, close_requested, platform_enter, quit_requested,
        run_pending, set_platform, start_loop, window_destroyed,
    };
    pub use rwg_engine::{
        ChromeHit, PendingChromeCommand, PendingSelectPopup, SbAxis, ScrollbarPart,
    };
}

/// Resource loading (ADR-0041): scheme handlers to register with
/// [`register_scheme`] - embedded app assets, `file://` (feature
/// `scheme-file`, default), `http(s)://` (`scheme-http`), or your own
/// [`SchemeHandler`].
pub mod resources {
    #[cfg(all(feature = "scheme-file", any(unix, windows, target_os = "wasi")))]
    pub use rwg_resources::FileSchemeHandler;
    #[cfg(feature = "rust-embed")]
    pub use rwg_resources::RustEmbedAssets;
    #[cfg(feature = "scheme-http")]
    pub use rwg_resources::UreqClient;
    pub use rwg_resources::{
        AppAssets, AppSchemeHandler, BodyReader, HttpClient, HttpSchemeHandler, JsAsset,
        MODULE_BYTECODE_MIME, Response, SCRIPT_BYTECODE_MIME,
    };
}

/// Package resources prepared by rwg-js-compiler, using rust-embed internally.
#[cfg(feature = "rust-embed")]
pub use rwg_embed_macros::Embed;

#[doc(hidden)]
#[cfg(feature = "rust-embed")]
pub mod __embed {
    pub use rwg_resources::__rust_embed as rust_embed;
}

#[doc(hidden)]
#[cfg(feature = "js-macros")]
pub use rwg_js_macros::{
    include_js_bytecode as __include_js_bytecode, include_js_source as __include_js_source,
};

/// Include JS source in Debug or precompiled bytecode in Release.
/// Paths are relative to Cargo.toml. Choose `script` or `module` explicitly.
/// `bytecode = false` forces source. `bytecode = true` or `bytecode = lines`
/// forces bytecode with file and line information, the Release default.
/// `bytecode = none` forces bytecode without debug information.
/// `bytecode = full` also embeds the original function bodies in bytecode.
/// String literals and imports remain visible in every mode.
#[cfg(feature = "js-macros")]
#[macro_export]
macro_rules! include_js {
    ($path:literal, $mode:ident $(,)?) => {{
        #[cfg(debug_assertions)]
        {
            $crate::include_js!($path, $mode, bytecode = false)
        }
        #[cfg(not(debug_assertions))]
        {
            $crate::include_js!($path, $mode, bytecode = true)
        }
    }};
    ($path:literal, $mode:ident, bytecode = true $(,)?) => {
        $crate::include_js!($path, $mode, bytecode = lines)
    };
    ($path:literal, $mode:ident, bytecode = false $(,)?) => {
        $crate::resources::JsAsset::source($crate::__include_js_source!($path, $mode))
    };
    ($path:literal, script, bytecode = $info:ident $(,)?) => {
        $crate::resources::JsAsset::script_bytecode($crate::__include_js_bytecode!(
            $path, script, $info
        ))
    };
    ($path:literal, module, bytecode = $info:ident $(,)?) => {
        $crate::resources::JsAsset::module_bytecode($crate::__include_js_bytecode!(
            $path, module, $info
        ))
    };
}

/// The clipboard copy / cut / paste go through - a `Document` starts with
/// a [`MemoryClipboard`](clipboard::MemoryClipboard); the Windows host
/// installs [`clipboard::system`]'s, and an app may install its own
/// ([`set_clipboard`], ADR-0081): one for every document of the UI thread.
pub mod clipboard {
    #[cfg(target_os = "linux")]
    pub use rwg_clipboard::ClipboardVersion;
    pub use rwg_clipboard::{Clipboard, ClipboardError, MemoryClipboard, system};
    #[cfg(any(windows, target_os = "macos"))]
    pub use rwg_clipboard::{ClipboardVersion, SystemClipboard};
    #[cfg(all(
        feature = "data-object",
        any(windows, target_os = "linux", target_os = "macos")
    ))]
    pub use rwg_clipboard::{DataFormat, DataObject};
}

/// The Windows host (Win32 window, Direct2D / DirectWrite rendering,
/// input, DWM title-bar integration). Feature `win`; Windows only.
#[cfg(all(windows, feature = "win"))]
pub mod win {
    pub use rwg_win::{Snapshot, WinResult, snapshot};
}

/// The macOS host (AppKit window, CoreGraphics / CoreText rendering,
/// input, title bars). Feature `mac`; macOS only (ADR-0238).
#[cfg(all(target_os = "macos", feature = "mac"))]
pub mod mac {
    pub use rwg_mac::{Error, Result, Snapshot, snapshot};
}

pub use rwg_geom::{Affine, Edges, Point, Rect, Size, pt, rect, size};
/// Canonical markup, native-control and bridge identifiers.
pub use rwg_value::names::ident;
pub use rwg_value::{
    Angle, AngleUnit, Bytes, Color, DateTime, Duration, DurationUnit, Length, LengthUnit,
    ParseColorError, ParseUnitError, Value, ValueType,
};

/// DOM types.
pub mod dom {
    pub use rwg_dom::{
        Dom, ElementCursor, ElementData, Node, NodeFlags, NodeId, NodeKind, Pseudo, SelectorError,
        State, StateFlags, StateKind, compile_selectors, html, try_compile_selectors,
    };
}

/// CSS / styling types.
pub mod css {
    pub use rwg_css::cascade::{MediaContext, Stylist};
    pub use rwg_css::functions::{
        CssColorSource, CssEvalContext, CssEvaluator, CssExpectedType, CssExpr, CssFunction,
        CssFunctionCall, CssFunctionError, CssFunctionRegistry,
    };
    pub use rwg_css::parser::Stylesheet;
    pub use rwg_css::{ComputedStyle, Origin};
}

/// Graphics backend seam. Implement [`Canvas`](rwg_gfx::Canvas) to add a
/// renderer; replay a [`DisplayList`](rwg_gfx::DisplayList) to draw.
pub mod gfx {
    pub use rwg_gfx::{
        BorderSpec, BorderStyle, Canvas, Corners, DecodedImage, DisplayList, DrawCmd, FillRule,
        ImageHandle, LineCap, LineJoin, Path, PathBuilder, PathEl, RecordingCanvas, Stroke,
        TextRun,
    };
    pub use rwg_paint::text_run;
}

/// Layout results.
pub mod layout {
    pub use rwg_layout::{
        BoxLayout, FontMetrics, FontMetricsProvider, LayoutTree, TextMeasure, crude_font_metrics,
    };
}

/// Common imports.
pub mod prelude {
    pub use crate::dom::{Dom, NodeId};
    pub use crate::gfx::{Canvas, DisplayList};
    pub use crate::{Color, Document, Point, Rect, Size, Value};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facade_smoke() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(200.0, 120.0));
        doc.load_html(
            "<style>#a{width:80px;height:30px;background-color:#0a0}</style><div id=a>x</div>",
        );
        let mut m = CrudeText;
        assert!(doc.pump(&mut m));
        let a = doc.query("#a").unwrap();
        assert_eq!(doc.box_of(a).unwrap().w, 80.0);
    }
}

/// Linux desktop services, text measurement and GLX snapshots.
#[cfg(all(target_os = "linux", any(feature = "x11", feature = "wayland")))]
pub mod linux {
    pub use rwg_linux::{BackendPreference, Text, notify, set_backend_preference};
    #[cfg(feature = "x11")]
    pub use rwg_linux::{Snapshot, set_icon, snapshot};
}
