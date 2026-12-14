//! Custom title bar plumbing (ADR-0058): `DwmExtendFrameIntoClientArea`, the
//! `WM_NCCALCSIZE`/`WM_NCHITTEST` geometry, and the `ChromeHit` -> Win32
//! hit-test-code mapping. Kept separate from `window.rs` so the pure parts
//! (rect arithmetic, the hit-test-code table) are unit-testable without a
//! real `HWND`.

use rwg_value::names::ident;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW,
    DWMSBT_TRANSIENTWINDOW, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Controls::{
    CS_ACTIVE, CloseThemeData, GetThemePartSize, MARGINS, OpenThemeData, TS_TRUE, WP_CAPTION,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, HTCAPTION, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, IsZoomed, SM_CXPADDEDBORDER, SM_CYFRAME,
};
use windows::core::{Result, w};

use rwg_engine::{ChromeHit, ThemePreference, TitleChromeMode};

/// Extend the DWM frame into the client area (ADR-0058, point 4): `top` px
/// into the top (see [`system_caption_height`] for why `type=system` needs a
/// *real* value there, not `0`) and 1 px into the bottom - enough on its own
/// to keep Windows 11's rounded corners / drop shadow on a window whose
/// `WM_NCCALCSIZE` reports the whole rect (including the old caption strip)
/// as client area. `left`/`right` stay at `0`: nothing here needs the DWM to
/// draw over those edges.
pub fn extend_frame(hwnd: HWND, top: i32) -> Result<()> {
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: top,
        cyBottomHeight: 1,
    };
    // SAFETY: `margins` lives across the call; DWM copies it
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) }
}

/// The frame over the whole client area (`MARGINS` -1), or none at all
/// (`whole: false`, a window with no chrome): with the whole, DWM shows the
/// window's backdrop wherever the page's pixels are transparent - where a
/// box with a CSS `material` cleared them (ADR-0271).
pub fn extend_frame_whole(hwnd: HWND, whole: bool) -> Result<()> {
    let m = if whole { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: m,
        cxRightWidth: m,
        cyTopHeight: m,
        cyBottomHeight: m,
    };
    // SAFETY: `margins` lives across the call; DWM copies it
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) }
}

/// The real native caption height (physical px, current DPI), via the same
/// `"WINDOW"`/`WP_CAPTION` UxTheme part every standard title bar draws
/// itself with - **required** for `type=system`: extending the DWM frame's
/// `top` margin by this (not `0`, what `type=custom` uses) is what actually
/// makes DWM keep painting/hit-testing the real minimize/maximize/close
/// buttons over a client area `WM_NCCALCSIZE` reports as reaching the
/// window's real top edge. `WM_NCCALCSIZE`'s own top inset staying `0`
/// either way is what makes the *author's* drag/tab content share that same
/// strip - the margin is a compositing hint to DWM, not an input-routing
/// decision (that's `WM_NCCALCSIZE`'s job alone). The `+2` matches the
/// small fudge every real caption reserves beyond the theme part's own
/// reported size.
pub fn system_caption_height(hwnd: HWND) -> Result<i32> {
    // SAFETY: theme handle opened and closed within this block; `GetThemePartSize` only writes its
    // return value
    unsafe {
        let theme = OpenThemeData(Some(hwnd), w!("WINDOW"));
        let size = GetThemePartSize(theme, None, WP_CAPTION.0, CS_ACTIVE.0, None, TS_TRUE)?;
        let _ = CloseThemeData(theme);
        Ok(2 + size.cy)
    }
}

/// The real native button cluster's own rect (window-relative, per MSDN -
/// see `examples/dwm-buttons` for how that was worked out live). Read-only:
/// there's no `DwmSetWindowAttribute` counterpart, so this is the only way
/// to find out how tall the cluster actually is.
pub fn caption_buttons_rect(hwnd: HWND) -> Result<RECT> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live, writable RECT and the size passed matches it
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            &mut rect as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )?;
    }
    Ok(rect)
}

/// `max(system_caption_height's UxTheme estimate, the real button
/// cluster's own bottom edge)` - the UxTheme estimate alone can under-report
/// the real cluster height (found live in `examples/dwm-buttons`: 31px
/// estimated vs. 37px real, at 125% DPI on the same machine this was
/// diagnosed on). `extend_frame`'s margin has to be *at least* as tall as
/// the real cluster or DWM has no room to fit it - reserving too little
/// margin is a second, independent way to end up with no visible native
/// buttons at all, distinct from the `WM_CREATE`-vs-`WM_ACTIVATE` extend-
/// frame-timing bug this module's tests already guard against.
#[cfg(test)]
pub fn effective_caption_height(hwnd: HWND, fallback: i32) -> i32 {
    caption_buttons_rect(hwnd)
        .map(|r| r.bottom.max(fallback))
        .unwrap_or(fallback)
}

/// Native caption geometry in client physical pixels (ADR-0295).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionMetrics {
    pub height: i32,
    pub right: i32,
    pub top_inset: i32,
}

/// Convert DWM's window-relative rectangle using the actual client origin.
/// The hidden resize frame above a maximized window is not visible content.
fn client_caption_metrics(
    bounds: Option<RECT>,
    origin: POINT,
    width: i32,
    fallback: i32,
) -> CaptionMetrics {
    match bounds.filter(|r| r.right > r.left && r.bottom > r.top) {
        Some(r) => CaptionMetrics {
            top_inset: 0,
            height: (r.bottom.max(fallback) - origin.y).max(0),
            right: (width - (r.left - origin.x)).clamp(0, width.max(0)),
        },
        None => CaptionMetrics {
            height: fallback.max(0),
            right: 0,
            top_inset: 0,
        },
    }
}

/// Query once for both height and reserved width; never mix client width
/// with a window-relative left edge. Fallbacks also cover creation-time bounds.
pub fn caption_metrics(hwnd: HWND, fallback: i32) -> CaptionMetrics {
    let mut window = RECT::default();
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: all output buffers are live; the caller owns the HWND.
    let valid = unsafe {
        GetWindowRect(hwnd, &mut window).is_ok()
            && GetClientRect(hwnd, &mut client).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool()
    };
    if !valid {
        return CaptionMetrics {
            height: fallback.max(0),
            right: 0,
            top_inset: 0,
        };
    }
    origin.x -= window.left;
    origin.y -= window.top;
    let mut metrics = client_caption_metrics(
        caption_buttons_rect(hwnd).ok(),
        origin,
        client.right - client.left,
        fallback,
    );
    // SAFETY: querying window state and DPI-specific system dimensions only.
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            let dpi = GetDpiForWindow(hwnd).max(96);
            metrics.top_inset = (GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi))
            .clamp(0, metrics.height);
        }
    }
    metrics
}

/// `WM_NCCALCSIZE`'s proposed client rect, trimmed by the native resize-border
/// width on `left`/`right`/`bottom` and left untouched on `top` - the client
/// area reaches the window's real top edge (where the caption used to be),
/// while the other three sides keep their ordinary non-client resize strip
/// (and with it, `DefWindowProc`'s own resize-cursor handling, for free).
pub fn trim_for_custom_chrome(rect: RECT, frame_x: i32, frame_y: i32) -> RECT {
    RECT {
        left: rect.left + frame_x,
        top: rect.top,
        right: rect.right - frame_x,
        bottom: rect.bottom - frame_y,
    }
}

/// `WM_NCHITTEST`'s hand-rolled top-edge resize/corner detection - `None`
/// outside the band entirely (the caller falls through to
/// `hit_test_chrome`/`DefWindowProc` from there); only `top` needs this -
/// `left`/`right`/`bottom` are still real non-client border, handled by
/// `DefWindowProc` without any help, corners included.
///
/// A flat `HTTOP` for the *entire* width of the band (checking `y` only, an
/// earlier version of this function) quietly drops diagonal resize exactly
/// at the top two corners - `DefWindowProc` handles the other two corners
/// fine on its own, since this code never touches `y` outside the band at
/// all, which is what made the asymmetry ("sides resize, corners don't")
/// easy to spot live.
///
/// The corner's own hit region is a `corner_px` x `corner_px` **square**,
/// not `corner_px` wide by the plain edge's `band_px` tall - using `band_px`
/// for the corner's height too (an earlier version of this function) left a
/// corner grab area only as tall as the thin top-edge band (a typical
/// `band_px` is single-digit physical pixels), so an ordinary,
/// not-pixel-perfect diagonal drag at the top-right corner routinely missed
/// it and landed on whatever author content sits there instead - a native
/// window's own corner grab area is comfortably larger than its edge bands
/// for exactly this reason. Found live: dragging from the top-right corner
/// of `examples/titlebar` (`type=custom`, a close button flush with that
/// corner) intermittently hit the close button mid-resize-attempt instead
/// of resizing, closing the window; short of that, hit-testing flapping
/// between the resize cursor and the button's own `:hover` during the same
/// drag read as a visible flicker right at the corner.
pub fn top_resize_hit_test(
    x: i32,
    y: i32,
    band_px: i32,
    corner_px: i32,
    client_width: i32,
) -> Option<u32> {
    let band = band_px.max(1);
    let corner = corner_px.max(1);
    let in_corner_x = x < corner || x >= client_width - corner;
    let limit = if in_corner_x { band.max(corner) } else { band };
    if y < 0 || y >= limit {
        return None;
    }
    if x < corner {
        Some(HTTOPLEFT)
    } else if x >= client_width - corner {
        Some(HTTOPRIGHT)
    } else {
        Some(HTTOP)
    }
}

/// Whether Windows' own apps currently use a dark theme -
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\
/// AppsUseLightTheme == 0`, via `rwg-immersive` (ported from a separate
/// prior project of the user's own). That fuller Windows-11-theming surface
/// (accent colors, high contrast) isn't ported - this is only the one bit
/// `type=system`'s `Auto` preference needs today.
pub fn system_prefers_dark() -> bool {
    // as the host last read it (ADR-0221)
    crate::system::current().dark
}

/// `type=system`'s effective dark/light choice: `Light`/`Dark` are a fixed
/// answer regardless of the OS setting (`type=system-light`/`-dark`);
/// `Auto` (bare `type=system`) asks Windows.
pub fn resolve_dark(pref: ThemePreference) -> bool {
    match pref {
        ThemePreference::Light => false,
        ThemePreference::Dark => true,
        ThemePreference::Auto => system_prefers_dark(),
    }
}

/// The dark/light choice every window's `prefers-color-scheme` should see
/// (`Document::set_dark_mode`), regardless of chrome mode: a plain-text or
/// `type=custom` title tracks the live OS setting exactly like `type=
/// system`'s own `Auto` preference does - `prefers-color-scheme` is a
/// general CSS feature, not something only custom-chrome windows should get
/// right. Only an explicit `type=system-light`/`system-dark` fixes the
/// answer regardless of the OS setting, since that's the whole point of
/// spelling it out.
pub fn effective_dark_mode(mode: Option<TitleChromeMode>) -> bool {
    match mode {
        Some(TitleChromeMode::System(pref)) => resolve_dark(pref),
        _ => system_prefers_dark(),
    }
}

/// `DWMWA_USE_IMMERSIVE_DARK_MODE` - tints the native caption buttons (and,
/// pre-Win11, the whole non-extended caption) for a dark background. Needed
/// for `type=system`: our own titlebar content can be dark even though DWM
/// has no way to infer that on its own from an extended, fully-custom
/// client area - without this the glyphs render dark-on-dark.
pub fn set_dark_mode(hwnd: HWND, dark: bool) -> Result<()> {
    let value = windows::core::BOOL::from(dark);
    // SAFETY: `value` is a live BOOL and the size passed matches it; DWM copies it
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const _ as *const c_void,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        )
    }
}

/// Windows' own `<title material="...">` names (ADR-0270): the
/// `DWMWA_SYSTEMBACKDROP_TYPE` each asks for. A Mac material's name isn't
/// one - [`rwg_engine::choose_material`] skips it.
pub fn backdrop_of(name: &str) -> Option<DWM_SYSTEMBACKDROP_TYPE> {
    Some(match name {
        "auto" => DWMSBT_AUTO,
        "mica" => DWMSBT_MAINWINDOW,
        "mica-alt" => DWMSBT_TABBEDWINDOW,
        "acrylic" => DWMSBT_TRANSIENTWINDOW,
        ident::NONE => DWMSBT_NONE,
        _ => return None,
    })
}

/// `DWMWA_SYSTEMBACKDROP_TYPE` (`<title material="...">`) - independent of
/// chrome mode; applying it is a fire-and-forget call on whatever `HWND`
/// already exists, no frame-margin or paint-pipeline interaction at all.
pub fn set_backdrop_material(hwnd: HWND, value: DWM_SYSTEMBACKDROP_TYPE) -> Result<()> {
    // SAFETY: `value` is a live DWM_SYSTEMBACKDROP_TYPE and the size passed matches it; DWM copies
    // it
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &value as *const _ as *const c_void,
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        )
    }
}

/// The non-client hit-test code for a resolved [`ChromeHit`] - `None` for
/// [`ChromeHit::Client`], meaning "not chrome, let the caller fall through to
/// `DefWindowProc`" (point 3 of ADR-0058: all four *other* values get a real
/// code so Snap Layouts / Aero Snap keep working regardless of who paints the
/// pixel).
pub fn hit_test_code(hit: ChromeHit) -> Option<u32> {
    match hit {
        ChromeHit::Client => None,
        ChromeHit::Drag => Some(HTCAPTION),
        ChromeHit::Minimize => Some(HTMINBUTTON),
        ChromeHit::Maximize => Some(HTMAXBUTTON),
        ChromeHit::Close => Some(HTCLOSE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW,
        WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::PCWSTR;

    #[test]
    fn caption_bounds_follow_client_origin_and_maximized_frame() {
        assert_eq!(
            caption_metrics(HWND::default(), 31),
            CaptionMetrics {
                height: 31,
                right: 0,
                top_inset: 0
            }
        );
        let normal = RECT {
            left: 907,
            top: 0,
            right: 1092,
            bottom: 37,
        };
        assert_eq!(
            client_caption_metrics(Some(normal), POINT { x: 9, y: 0 }, 1082, 31),
            CaptionMetrics {
                height: 37,
                right: 184,
                top_inset: 0
            }
        );
        let maximized = RECT {
            left: 2383,
            top: 0,
            right: 2568,
            bottom: 37,
        };
        assert_eq!(
            client_caption_metrics(Some(maximized), POINT { x: 9, y: 9 }, 2560, 31),
            CaptionMetrics {
                height: 28,
                right: 186,
                top_inset: 0
            }
        );
        assert_eq!(
            client_caption_metrics(Some(RECT::default()), POINT::default(), 500, 31),
            CaptionMetrics {
                height: 31,
                right: 0,
                top_inset: 0
            }
        );
    }

    unsafe extern "system" fn dummy_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: test window procedure: forwards to the default with the arguments it was given
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn windows_takes_its_own_backdrop_names_only() {
        // ADR-0270: a Mac material is not a backdrop here
        assert_eq!(backdrop_of("mica-alt"), Some(DWMSBT_TABBEDWINDOW));
        assert_eq!(backdrop_of("none"), Some(DWMSBT_NONE));
        assert_eq!(backdrop_of("auto"), Some(DWMSBT_AUTO));
        assert_eq!(backdrop_of("mica"), Some(DWMSBT_MAINWINDOW));
        assert_eq!(backdrop_of("acrylic"), Some(DWMSBT_TRANSIENTWINDOW));
        assert_eq!(backdrop_of("sidebar"), None);
        assert_eq!(backdrop_of("titlebar"), None);
    }

    /// Every chrome hit but the client area is a non-client code, so Snap
    /// and the system menu keep working whoever paints the pixel.
    #[test]
    fn chrome_hits_are_their_non_client_codes() {
        assert_eq!(hit_test_code(ChromeHit::Client), None);
        assert_eq!(hit_test_code(ChromeHit::Drag), Some(HTCAPTION));
        assert_eq!(hit_test_code(ChromeHit::Minimize), Some(HTMINBUTTON));
        assert_eq!(hit_test_code(ChromeHit::Maximize), Some(HTMAXBUTTON));
        assert_eq!(hit_test_code(ChromeHit::Close), Some(HTCLOSE));
    }

    /// On a real (hidden) window DWM takes every frame this module sets:
    /// the strip's margin, the whole window's (ADR-0271) and none, and each
    /// backdrop; a window with no caption buttons on screen yet falls back
    /// to the theme's caption height.
    #[test]
    fn dwm_takes_the_frames_and_backdrops_on_a_real_window() {
        // SAFETY: test-only window: registered and created with live strings and destroyed before
        // the block ends
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap();
            let class_name: Vec<u16> = "rwg_chrome_test_class\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(dummy_wndproc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc); // ignore "already registered" on repeat runs
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                400,
                300,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW");

            let frames = [
                extend_frame(hwnd, 32),
                extend_frame_whole(hwnd, true),
                extend_frame_whole(hwnd, false),
            ];
            let backdrops: Vec<_> = ["auto", "mica", "mica-alt", "acrylic", "none"]
                .iter()
                .map(|n| set_backdrop_material(hwnd, backdrop_of(n).unwrap()))
                .collect();
            let height = effective_caption_height(hwnd, 31);
            let _ = DestroyWindow(hwnd);

            for f in frames {
                f.expect("DwmExtendFrameIntoClientArea");
            }
            for b in backdrops {
                b.expect("DWMWA_SYSTEMBACKDROP_TYPE");
            }
            assert!(height >= 31, "at least the fallback: {height}");
        }
    }

    /// No D2D/renderer involved at all - just enough of a real top-level
    /// window for `GetThemePartSize` to answer against, so this stays fast
    /// and doesn't touch whatever state a GPU-heavy test might strain.
    #[test]
    fn system_caption_height_is_a_plausible_real_value() {
        // SAFETY: test-only window: registered and created with live strings and destroyed before
        // the block ends
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap();
            let class_name: Vec<u16> = "rwg_chrome_test_class\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(dummy_wndproc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc); // ignore "already registered" on repeat runs
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                400,
                300,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW");

            let result = system_caption_height(hwnd);
            let _ = DestroyWindow(hwnd);

            let h = result.expect("GetThemePartSize/OpenThemeData should succeed on a real window");
            eprintln!("[dbg] system_caption_height = {h}");
            assert!(
                (10..200).contains(&h),
                "caption height {h}px is not a plausible real value \
                 (OpenThemeData likely returned a null/classic-mode theme \
                 handle instead of a real themed one)"
            );
        }
    }

    #[test]
    fn nccalcsize_trims_three_sides_and_leaves_top() {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        let trimmed = trim_for_custom_chrome(rect, 8, 8);
        assert_eq!(trimmed.top, 0, "top stays at the window's real edge");
        assert_eq!(trimmed.left, 8);
        assert_eq!(trimmed.right, 792);
        assert_eq!(trimmed.bottom, 592);
    }

    #[test]
    fn top_resize_band_is_a_half_open_range_from_zero() {
        assert!(top_resize_hit_test(500, 0, 8, 16, 1000).is_some());
        assert!(top_resize_hit_test(500, 7, 8, 16, 1000).is_some());
        assert!(top_resize_hit_test(500, 8, 8, 16, 1000).is_none());
        assert!(top_resize_hit_test(500, -1, 8, 16, 1000).is_none());
    }

    #[test]
    fn top_resize_band_never_empty_even_at_zero_metrics() {
        // a broken/zero DPI-metrics read shouldn't make the whole strip
        // unreachable for resize.
        assert!(top_resize_hit_test(500, 0, 0, 16, 1000).is_some());
    }

    #[test]
    fn top_corners_get_their_own_diagonal_resize_code() {
        // a flat HTTOP across the whole band (checking y only) quietly
        // drops diagonal resize exactly at the top two corners.
        assert_eq!(top_resize_hit_test(0, 4, 8, 16, 1000), Some(HTTOPLEFT));
        assert_eq!(top_resize_hit_test(15, 4, 8, 16, 1000), Some(HTTOPLEFT));
        assert_eq!(top_resize_hit_test(16, 4, 8, 16, 1000), Some(HTTOP));
        assert_eq!(top_resize_hit_test(500, 4, 8, 16, 1000), Some(HTTOP));
        assert_eq!(top_resize_hit_test(983, 4, 8, 16, 1000), Some(HTTOP));
        assert_eq!(top_resize_hit_test(984, 4, 8, 16, 1000), Some(HTTOPRIGHT));
        assert_eq!(top_resize_hit_test(999, 4, 8, 16, 1000), Some(HTTOPRIGHT));
    }

    #[test]
    fn top_corners_are_a_square_not_just_the_plain_edge_band_tall() {
        // Live bug: using `band_px` (the plain top-edge band's height,
        // typically single-digit physical px) for the *corner*'s height too
        // left the diagonal grab area only as tall as that thin edge band,
        // not `corner_px` on a side -- an ordinary, not pixel-perfect
        // diagonal drag at the top-right corner routinely missed it and hit
        // whatever author content (a close button, flush with that corner
        // in `examples/titlebar`) sits there instead, closing the window
        // mid-resize-attempt instead of resizing it.
        let (band, corner, w) = (8, 16, 1000);
        // still inside the corner's height (< corner_px) despite being past
        // the plain edge band's own height (>= band_px) -- must still
        // resolve to a diagonal resize code, not fall through to `None`.
        assert_eq!(top_resize_hit_test(0, 12, band, corner, w), Some(HTTOPLEFT));
        assert_eq!(
            top_resize_hit_test(999, 12, band, corner, w),
            Some(HTTOPRIGHT)
        );
        // the corner's height still ends somewhere -- past `corner_px` down
        // it's client territory again, not resize forever.
        assert_eq!(top_resize_hit_test(0, 16, band, corner, w), None);
        assert_eq!(top_resize_hit_test(999, 16, band, corner, w), None);
        // the *plain* top edge (outside either corner's width) keeps its own
        // thin `band_px` height -- widening the corners must not also widen
        // the ordinary top-edge strip in between them.
        assert_eq!(top_resize_hit_test(500, 12, band, corner, w), None);
        assert_eq!(top_resize_hit_test(500, 7, band, corner, w), Some(HTTOP));
    }

    #[test]
    fn resolve_dark_ignores_the_system_setting_for_explicit_preferences() {
        // Light/Dark are a fixed answer regardless of whatever
        // `system_prefers_dark()` (a real registry read) returns on this
        // machine -- only `Auto` should ever consult it.
        assert!(!resolve_dark(ThemePreference::Light));
        assert!(resolve_dark(ThemePreference::Dark));
    }

    #[test]
    fn effective_dark_mode_only_overrides_for_explicit_system_light_or_dark() {
        // A plain title, `type=custom`, and bare `type=system` should all
        // resolve identically -- all three track the live OS setting via
        // `system_prefers_dark()` -- while only an explicit
        // `system-light`/`system-dark` fixes a different answer regardless
        // of it. `prefers-color-scheme` is a general CSS feature; a window
        // without custom chrome shouldn't get a worse answer than one with.
        let os = system_prefers_dark();
        assert_eq!(effective_dark_mode(None), os);
        assert_eq!(effective_dark_mode(Some(TitleChromeMode::Custom)), os);
        assert_eq!(
            effective_dark_mode(Some(TitleChromeMode::System(ThemePreference::Auto))),
            os
        );
        assert!(!effective_dark_mode(Some(TitleChromeMode::System(
            ThemePreference::Light
        ))));
        assert!(effective_dark_mode(Some(TitleChromeMode::System(
            ThemePreference::Dark
        ))));
    }

    #[test]
    fn every_non_client_chrome_hit_gets_a_real_code() {
        assert_eq!(hit_test_code(ChromeHit::Client), None);
        assert_eq!(hit_test_code(ChromeHit::Drag), Some(HTCAPTION));
        assert_eq!(hit_test_code(ChromeHit::Minimize), Some(HTMINBUTTON));
        assert_eq!(hit_test_code(ChromeHit::Maximize), Some(HTMAXBUTTON));
        assert_eq!(hit_test_code(ChromeHit::Close), Some(HTCLOSE));
    }
}
