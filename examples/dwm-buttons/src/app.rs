//! Fresh, from-scratch port of rw_shell/snaplv's actual window+D2D handling
//! -- unlike examples/dwm-button-repro (iteratively patched, accumulated
//! state that made the remaining bugs hard to isolate), this follows
//! rw_shell's own broker.rs/context.rs/factory.rs/builder.rs message-by-
//! message. This is what finally got native `type=system` buttons showing
//! up reliably.
//!
//! The actual fix, found live by simply deleting code and seeing it start
//! working: **paint nothing at all above `caption_height`.** DWM paints its
//! own caption background (Mica backdrop included) and the native
//! minimize/maximize/close buttons automatically over the extended frame's
//! top margin, as long as the app never paints opaque content there itself
//! -- every earlier attempt at drawing our own caption-strip color (with or
//! without excluding the button rect specifically) was fighting DWM's own
//! compositing, not cooperating with it. Forcing `DWMWA_USE_IMMERSIVE_DARK_
//! MODE` turned out to be unnecessary for the same reason: DWM's own
//! caption material already follows the system theme on its own once we
//! stop painting over it.
//!
//! Everything else, cross-checked against rw_shell and still needed:
//! - WS_VISIBLE is part of the *creation* style (not a later ShowWindow /
//!   SetWindowPos(SWP_SHOWWINDOW) call) -- builder.rs bakes it into
//!   CreateWindowExW's dwStyle directly.
//! - Mica (DWMWA_SYSTEMBACKDROP_TYPE) is set right after CreateWindowExW
//!   returns, from the *caller*, not from inside WM_CREATE.
//! - extend_frame is called *only* from WM_ACTIVATE (never WM_CREATE, never
//!   WM_SIZE) -- the margin is a persistent frame property, not something
//!   that needs re-asserting on every resize.
//! - The D2D render target is created lazily, the first time a real
//!   WM_PAINT arrives (never forced early).
//! - WM_NCHITTEST asks DefWindowProc for its own answer *first*; only
//!   promotes HTCLIENT to HTTOP/HTCAPTION, never overrides a real non-client
//!   code DefWindowProc/DWM already decided on its own.
//! - graphics.clear(None) (transparent), not an opaque color.
//! - The body fill starts at `max(calculate_caption_height, DWMWA_CAPTION_
//!   BUTTON_BOUNDS.bottom)`, not the UxTheme estimate alone -- the real
//!   button cluster can be taller than that estimate, and starting the body
//!   fill too early leaves a gap neither DWM's own caption paint nor our
//!   body fill covers, visible as a black stripe right under the caption.

use std::ffi::c_void;

use windows::Win32::Foundation::{
    D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES, D2D1CreateFactory,
    ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TABBEDWINDOW, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE, DwmDefWindowProc,
    DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::UI::Controls::{
    CS_ACTIVE, CloseThemeData, GetThemePartSize, MARGINS, OpenThemeData, TS_TRUE, WP_CAPTION,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DispatchMessageW, GWL_STYLE, GWLP_USERDATA, GetClientRect, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowLongW, HTCAPTION, HTCLIENT, HTTOP, MSG, NCCALCSIZE_PARAMS,
    PostQuitMessage, RegisterClassW, SM_CXFRAME, SM_CXPADDEDBORDER, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, TranslateMessage,
    WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_NCCALCSIZE,
    WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_SIZE, WNDCLASS_STYLES, WNDCLASSW, WS_CLIPCHILDREN,
    WS_EX_APPWINDOW, WS_EX_WINDOWEDGE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{Result, w};

struct State {
    caption_height: i32,
    renderer: Option<ID2D1HwndRenderTarget>,
}

fn calculate_caption_height(hwnd: HWND) -> i32 {
    unsafe {
        let theme = OpenThemeData(Some(hwnd), w!("WINDOW"));
        let size = GetThemePartSize(theme, None, WP_CAPTION.0, CS_ACTIVE.0, None, TS_TRUE)
            .map(|s| s.cy)
            .unwrap_or(31);
        let _ = CloseThemeData(theme);
        2 + size
    }
}

fn caption_buttons_rect(hwnd: HWND) -> Result<RECT> {
    let mut rect = RECT::default();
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

/// `max(calculate_caption_height's UxTheme estimate, the real button
/// cluster's own bottom edge)` -- DWM doesn't expose a way to *set* the
/// caption height (`DWMWA_CAPTION_BUTTON_BOUNDS` is read-only, queried via
/// `DwmGetWindowAttribute`, no `DwmSetWindowAttribute` counterpart); the
/// only lever we have is `extend_frame`'s own margin, which has to be *at
/// least* as tall as DWM's own button cluster or its own caption-area paint
/// (Mica included) gets clipped to our smaller margin, leaving a gap
/// between that and wherever our own body content starts -- visible as a
/// black stripe.
fn effective_caption_height(hwnd: HWND, fallback: i32) -> i32 {
    caption_buttons_rect(hwnd)
        .map(|r| r.bottom.max(fallback))
        .unwrap_or(fallback)
}

fn extend_frame(hwnd: HWND, top: i32) {
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: top,
        cyBottomHeight: 1,
    };
    let r = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
    eprintln!("[dwm-buttons] extend_frame(top={top}) -> {r:?}");
}

/// Mirrors rw_shell's `d2d::factory::Factory2D::create_window_render_target`
/// exactly: DXGI_FORMAT_UNKNOWN (not an explicit format), IMMEDIATELY (not
/// RETAIN_CONTENTS), created lazily on first real WM_PAINT.
fn ensure_renderer(hwnd: HWND, state: &mut State) -> Result<&ID2D1HwndRenderTarget> {
    if state.renderer.is_none() {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // 96.0, not 96*dpi_scale: every rect fed to FillRectangle in this
            // file (GetClientRect, DWMWA_CAPTION_BUTTON_BOUNDS, border_inset,
            // the fixed tab coords) is already in physical pixels, never
            // converted to logical/DIP units. Setting dpiX/dpiY to the
            // monitor's real DPI makes D2D treat those same numbers as DIPs
            // and rescale them by dpi/96 when rasterizing -- at 125% DPI
            // that pushed every coordinate 1.25x further from the origin.
            // Large fills (body, tab) just overflowed past the visible edge
            // and got clipped, so they still looked right; the button-edge
            // marker had no slack to hide the same error and rendered
            // visibly displaced instead. Pinning both to 96.0 makes 1 DIP =
            // 1 physical pixel here, matching the rest of the file.
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_UNKNOWN,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: (rc.right - rc.left).max(1) as u32,
                    height: (rc.bottom - rc.top).max(1) as u32,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            state.renderer = Some(rt);
        }
    }
    Ok(state.renderer.as_ref().unwrap())
}

pub fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap();
        let class_name = w!("rwg_dwm_buttons_class");
        let wc = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let state = Box::new(State {
            caption_height: 0,
            renderer: None,
        });

        // WS_VISIBLE baked into the *creation* style itself -- rw_shell's
        // WindowBuilder::build does exactly this (`style |= WS_VISIBLE`
        // before CreateWindowExW), never a separate ShowWindow/
        // SetWindowPos(SWP_SHOWWINDOW) call afterward. This changes the
        // relative timing of WM_NCCALCSIZE/WM_CREATE/WM_ACTIVATE/WM_PAINT
        // versus creating hidden and showing later.
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN;
        let style_ex = WS_EX_APPWINDOW | WS_EX_WINDOWEDGE;

        let hwnd = CreateWindowExW(
            style_ex,
            class_name,
            w!("dwm buttons"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            900,
            640,
            None,
            None,
            Some(hinstance.into()),
            Some(Box::into_raw(state) as *const c_void),
        )
        .unwrap();

        // Mica (Alt), applied by the *caller* right after creation -- not
        // from inside WM_CREATE. rw_shell's WindowBuilder::build does this
        // immediately after WindowBroker::create_hwnd returns.
        let r = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &DWMSBT_TABBEDWINDOW as *const _ as *const c_void,
            std::mem::size_of_val(&DWMSBT_TABBEDWINDOW) as u32,
        );
        eprintln!("[dwm-buttons] post-create Mica (Alt) -> {r:?}");

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let mut dwm_result = LRESULT(0);
        if DwmDefWindowProc(hwnd, msg, wparam, lparam, &mut dwm_result).as_bool() {
            return dwm_result;
        }

        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),

            // on_create: caption height + AdjustWindowRect/SetWindowPos(
            // FRAMECHANGED). No extend_frame call here at all -- matches
            // rw_shell exactly (it's WM_ACTIVATE-only). No dark-mode override
            // either, found live: since we no longer paint our own caption
            // background at all (see WM_PAINT), DWM's own light/dark caption
            // material should just follow the system theme on its own -- forcing
            // it here fought that rather than helping.
            WM_CREATE => {
                state.caption_height = calculate_caption_height(hwnd);
                eprintln!(
                    "[dwm-buttons] WM_CREATE caption_height={}",
                    state.caption_height
                );

                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 900,
                    bottom: 640,
                };
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                let _ = AdjustWindowRect(&mut rect, WINDOW_STYLE(style as u32), false);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );

                LRESULT(0)
            }

            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
                state.caption_height = effective_caption_height(hwnd, state.caption_height);
                eprintln!(
                    "[dwm-buttons] WM_ACTIVATE active={active} caption_height={}",
                    state.caption_height
                );
                extend_frame(hwnd, state.caption_height);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            // Faithfully reproduces rw_shell's own trim -- including reusing
            // SM_CXFRAME for the bottom trim too, not SM_CYFRAME (present in
            // their source as-is; harmless in practice since the two are equal
            // on essentially every real system, but kept for fidelity).
            WM_NCCALCSIZE if wparam.0 != 0 => {
                let cx = GetSystemMetrics(SM_CXFRAME);
                let cy = GetSystemMetrics(SM_CXFRAME);
                let padding = GetSystemMetrics(SM_CXPADDEDBORDER);
                let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                let r = &mut params.rgrc[0];
                r.right -= cx + padding;
                r.left += cx + padding;
                r.bottom -= cy + padding;
                LRESULT(0)
            }

            // Asks DefWindowProc for its own answer *first* -- only promotes a
            // genuine HTCLIENT verdict to HTTOP/HTCAPTION, never overrides
            // whatever DefWindowProc/DWM already decided (the native buttons,
            // resize border on the other three sides).
            WM_NCHITTEST => {
                let default = DefWindowProcW(hwnd, msg, wparam, lparam);
                if default.0 == HTCLIENT as isize {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let mut pt = POINT { x, y };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    if pt.y <= 2 {
                        return LRESULT(HTTOP as isize);
                    }
                    if pt.y <= state.caption_height as i32 {
                        return LRESULT(HTCAPTION as isize);
                    }
                }
                default
            }

            // No extend_frame call here -- the margin is a persistent frame
            // property that doesn't need re-asserting on every resize (matches
            // rw_shell exactly: its own WM_SIZE only resizes the render target
            // and forwards a resize/minimize/maximize event, nothing else).
            WM_SIZE => {
                if let Some(rt) = state.renderer.as_ref() {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: (rc.right - rc.left).max(1) as u32,
                        height: (rc.bottom - rc.top).max(1) as u32,
                    });
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }

            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _hdc = BeginPaint(hwnd, &mut ps);

                // The actual fix, found live: DWM paints its own caption
                // background (Mica included) *and* the native buttons
                // automatically, as long as we never paint opaque content over
                // that area ourselves -- every earlier attempt at drawing our
                // own caption-strip color there was fighting DWM's own
                // compositing, not cooperating with it. type=system now means
                // "we paint nothing above caption_height at all", full stop.
                //
                // Self-correcting: WM_ACTIVATE's own query can still run before
                // DWM has settled the button rect for the *current* state.
                // Fixing only where our own body fill starts (leaving
                // extend_frame's margin at the old, smaller value) wasn't
                // enough -- DWM's own caption-area paint is clipped to *that*
                // margin, so a stale, too-small margin leaves a real gap
                // between where DWM's own paint ends and where our body fill
                // starts, regardless of what our body fill thinks its own
                // boundary is. Re-extend the frame too whenever this disagrees
                // with what we're currently using.
                let effective = effective_caption_height(hwnd, state.caption_height);
                if effective != state.caption_height {
                    eprintln!(
                        "[dwm-buttons] WM_PAINT: caption_height {} -> {effective}, re-extending",
                        state.caption_height
                    );
                    extend_frame(hwnd, effective);
                }
                state.caption_height = effective;
                let caption_height = effective; // copy out before ensure_renderer's &mut state borrow

                if let Ok(rt) = ensure_renderer(hwnd, state) {
                    // is_occluded check -- skip drawing entirely while occluded,
                    // matching rw_shell's own on_paint.
                    let occluded = rt
                        .CheckWindowState()
                        .contains(windows::Win32::Graphics::Direct2D::D2D1_WINDOW_STATE_OCCLUDED);
                    if !occluded {
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);

                        rt.BeginDraw();
                        rt.Clear(None); // transparent -- DWM's own caption paint shows through
                        rt.SetTransform(&windows_numerics::Matrix3x2::identity());

                        // client area only -- starts exactly at caption_height.
                        // A border_inset() correction used to be subtracted here
                        // too, "confirmed" by a PowerToys measurement -- but that
                        // measurement was taken while ensure_renderer's DPI bug
                        // (see its own comment) was still live, silently
                        // rescaling every D2D coordinate by dpi/96. The
                        // subtraction only *looked* right because the bug then
                        // stretched it back out; with dpiX/dpiY pinned to 96.0,
                        // 1 unit here is really 1 physical pixel and needs no
                        // further correction, matching the verification marker
                        // (which never had this subtraction and lines up
                        // correctly).
                        let body_top = caption_height.max(0);
                        let body_brush = rt
                            .CreateSolidColorBrush(
                                &D2D1_COLOR_F {
                                    r: 245.0 / 255.0,
                                    g: 245.0 / 255.0,
                                    b: 245.0 / 255.0,
                                    a: 1.0,
                                },
                                None,
                            )
                            .unwrap();
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: 0.0,
                                top: body_top as f32,
                                right: (rc.right - rc.left) as f32,
                                bottom: (rc.bottom - rc.top) as f32,
                            },
                            &body_brush,
                        );

                        // Button cluster's own client-relative left edge --
                        // client_width - button_rect_width, doesn't need to know
                        // DWMWA_CAPTION_BUTTON_BOUNDS's coordinate space at all,
                        // only its *width*, which is unambiguous regardless of
                        // origin. Two earlier attempts at this failed for
                        // unrelated reasons: a real coordinate-space bug
                        // (ScreenToClient on a rect that wasn't screen-relative)
                        // and a separate D2D DPI bug (see ensure_renderer) that
                        // displaced every drawn coordinate by dpi_scale -- not a
                        // flaw in this formula itself. Shared by the tab (so it
                        // never paints over the real buttons) and the
                        // verification marker below.
                        let btn_left_x = caption_buttons_rect(hwnd)
                            .map(|r| (rc.right - rc.left) - (r.right - r.left))
                            .unwrap_or(rc.right - rc.left);

                        // A "tab" in the caption's left portion -- author
                        // content sharing the same strip as the native buttons,
                        // the whole point of type=system. Nominally x=[12,160]:
                        // a version that *only* stopped at the live button rect
                        // (matching snaplv's own caption_rect()) turned out to be
                        // fragile in practice -- DWM can briefly report the
                        // button rect at a stale position during an interactive
                        // resize or right after maximize/restore, and reacting
                        // to that live collapsed the tab to zero width or made
                        // it vanish entirely. So the tab keeps its fixed
                        // left/nominal-right edges, and is only ever clipped
                        // shorter -- never repositioned or hidden -- when the
                        // window gets too narrow for both the tab and the real
                        // buttons to fit; real rwg will need a proper policy
                        // here (min window size, title scrolling, overflow
                        // rules), this is just enough to stop painting over the
                        // native buttons while resizing.
                        let tab_right = 160.0_f32.min((btn_left_x - 6) as f32).max(12.0);
                        let tab_brush = rt
                            .CreateSolidColorBrush(
                                &D2D1_COLOR_F {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 0.55,
                                },
                                None,
                            )
                            .unwrap();
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: 12.0,
                                top: 8.0,
                                right: tab_right,
                                bottom: (caption_height - 8).max(8) as f32,
                            },
                            &tab_brush,
                        );

                        // Verification marker: a thin magenta strip drawn
                        // *live*, always flush against the real button
                        // cluster's own left edge.
                        let marker_brush = rt
                            .CreateSolidColorBrush(
                                &D2D1_COLOR_F {
                                    r: 1.0,
                                    g: 0.0,
                                    b: 1.0,
                                    a: 1.0,
                                },
                                None,
                            )
                            .unwrap();
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: (btn_left_x - 6) as f32,
                                top: 0.0,
                                right: btn_left_x as f32,
                                bottom: caption_height as f32,
                            },
                            &marker_brush,
                        );

                        if let Err(e) = rt.EndDraw(None, None) {
                            eprintln!("[dwm-buttons] EndDraw -> {e:?}");
                            if e.code() == D2DERR_RECREATE_TARGET {
                                state.renderer = None;
                            }
                        }
                    }
                }

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }

            WM_DESTROY => {
                drop(Box::from_raw(ptr));
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
