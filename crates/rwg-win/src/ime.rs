//! Text input for the main window: `WM_CHAR` and IMM32 IME composition
//! (ADR-0083; the design
//! sketch is `docs/ime.md`).
//!
//! The keyboard has two channels. `WM_KEYDOWN` is commands (shortcuts,
//! navigation), sent to `Document::key_down`. Text - `WM_CHAR`, an IME's
//! result, the emoji panel - goes to `Document::text_input`. The document is
//! told the host delivers text (`set_host_text_input`), so a key isn't typed
//! twice.
//!
//! IME:
//! - `WM_IME_STARTCOMPOSITION` / `WM_IME_COMPOSITION` are handled here and
//!   not passed on, so IMM sends no `WM_IME_CHAR` (and no `WM_CHAR` after
//!   it). The result string (`GCS_RESULTSTR`) is the one commit. A message
//!   may carry a result *and* the next composition (Japanese IMEs do).
//! - The in-progress string is drawn inline by the text control:
//!   `WM_IME_SETCONTEXT` hides the IME's own composition window. Its
//!   candidate window stays and is placed at the caret.
//! - The IME is on only while an editable, non-password text control has
//!   focus. A composition still open when focus moves elsewhere is
//!   completed, so the user's text isn't lost.

use std::ffi::c_void;

use rwg_dom::NodeId;
use rwg_engine::{Composition, CompositionData, Document};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::UI::Input::Ime::{
    ATTR_TARGET_CONVERTED, ATTR_TARGET_NOTCONVERTED, CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_EXCLUDE,
    CFS_POINT, COMPOSITIONFORM, CPS_COMPLETE, GCS_COMPATTR, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR, HIMC, IACE_DEFAULT, IME_COMPOSITION_STRING, ImmAssociateContextEx,
    ImmGetCompositionStringW, ImmGetContext, ImmNotifyIME, ImmReleaseContext,
    ImmSetCandidateWindow, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};

/// The window's text-input state.
#[derive(Default)]
pub(crate) struct Ime {
    /// a composition is open (between start and end)
    composing: bool,
    /// the IME is associated with the window (`None`: not decided yet)
    enabled: Option<bool>,
    /// the text control that had focus at the last sync
    focus: Option<NodeId>,
    /// caret last handed to the IME, physical client px
    caret: Option<(i32, i32, i32, i32)>,
    /// the first half of a surrogate pair from `WM_CHAR`
    high_surrogate: Option<u16>,
    /// the last `WM_KEYDOWN` was cancelled by a listener: its `WM_CHAR`s
    /// don't type
    suppress_chars: bool,
    /// the window the IME was last set up for (ADR-0188)
    window: Option<HWND>,
}

/// A `HIMC` for the length of a call.
struct Context {
    hwnd: HWND,
    himc: HIMC,
}

impl Context {
    fn get(hwnd: HWND) -> Option<Self> {
        // SAFETY: plain IMM query for our own window.
        let himc = unsafe { ImmGetContext(hwnd) };
        (!himc.is_invalid()).then_some(Context { hwnd, himc })
    }

    /// `GCS_*` string data (`None` when absent).
    fn string(&self, kind: IME_COMPOSITION_STRING) -> Option<String> {
        let units = self.bytes(kind)?;
        let wide: Vec<u16> = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        Some(String::from_utf16_lossy(&wide))
    }

    /// Raw `GCS_*` data.
    fn bytes(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u8>> {
        // SAFETY: a size query (null buffer) on a live context.
        let n = unsafe { ImmGetCompositionStringW(self.himc, kind, None, 0) };
        if n <= 0 {
            return None;
        }
        let mut buf = vec![0u8; n as usize];
        // SAFETY: `buf` is exactly the `n` bytes the query asked for.
        let got = unsafe {
            ImmGetCompositionStringW(
                self.himc,
                kind,
                Some(buf.as_mut_ptr() as *mut c_void),
                n as u32,
            )
        };
        (got > 0).then(|| {
            buf.truncate(got as usize);
            buf
        })
    }

    /// `GCS_CURSORPOS`: the caret in the composition, UTF-16 units.
    fn cursor(&self) -> Option<usize> {
        // SAFETY: GCS_CURSORPOS answers in the return value, no buffer.
        let n = unsafe { ImmGetCompositionStringW(self.himc, GCS_CURSORPOS, None, 0) };
        usize::try_from(n).ok()
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: released exactly once, for the window it came from.
        let _ = unsafe { ImmReleaseContext(self.hwnd, self.himc) };
    }
}

/// A UTF-16 offset into `s` as a byte offset (clamped to `s`).
fn utf16_to_byte(s: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in s.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    s.len()
}

impl Ime {
    /// `WM_KEYDOWN` was handled: remember whether its character is wanted.
    pub(crate) fn key_down_done(&mut self, doc: &Document) {
        self.suppress_chars = doc.last_key_default_prevented();
    }

    /// `WM_CHAR` (one UTF-16 unit). Returns whether the document needs a
    /// pump.
    pub(crate) fn on_char(&mut self, doc: &mut Document, unit: u16) -> bool {
        if self.suppress_chars {
            return false;
        }
        let text = match unit {
            0xD800..=0xDBFF => {
                self.high_surrogate = Some(unit);
                return false;
            }
            0xDC00..=0xDFFF => match self.high_surrogate.take() {
                Some(hi) => String::from_utf16_lossy(&[hi, unit]),
                None => return false,
            },
            _ => {
                self.high_surrogate = None;
                match char::from_u32(unit as u32) {
                    // Backspace, Tab, Enter, Ctrl+letter... are commands,
                    // already handled as keys
                    Some(c) if !c.is_control() => c.to_string(),
                    _ => return false,
                }
            }
        };
        doc.text_input(&text)
    }

    /// `WM_IME_STARTCOMPOSITION`.
    pub(crate) fn start(&mut self, doc: &mut Document) -> bool {
        self.composing = true;
        doc.composition(Composition::Start)
    }

    /// `WM_IME_COMPOSITION`: the result (if any) commits, then the current
    /// composition (if any) updates the inline text.
    pub(crate) fn composition(&mut self, hwnd: HWND, doc: &mut Document, lparam: LPARAM) -> bool {
        let Some(ctx) = Context::get(hwnd) else {
            return false;
        };
        let flags = lparam.0 as u32;
        let mut pump = false;
        if flags & GCS_RESULTSTR.0 != 0
            && let Some(result) = ctx.string(GCS_RESULTSTR)
        {
            pump |= doc.text_input(&result);
        }
        if flags & GCS_COMPSTR.0 != 0 {
            let text = ctx.string(GCS_COMPSTR).unwrap_or_default();
            let caret = ctx.cursor().map_or(text.len(), |u| utf16_to_byte(&text, u));
            // the clause being converted: the run of "target" attributes,
            // one attribute byte per UTF-16 unit
            let target = (flags & GCS_COMPATTR.0 != 0)
                .then(|| ctx.bytes(GCS_COMPATTR))
                .flatten()
                .and_then(|attrs| {
                    let is_target = |a: &u8| {
                        *a as u32 == ATTR_TARGET_CONVERTED || *a as u32 == ATTR_TARGET_NOTCONVERTED
                    };
                    let start = attrs.iter().position(is_target)?;
                    let len = attrs[start..].iter().take_while(|a| is_target(a)).count();
                    Some((
                        utf16_to_byte(&text, start),
                        utf16_to_byte(&text, start + len),
                    ))
                });
            pump |= doc.composition(Composition::Update(CompositionData {
                text,
                caret,
                target,
            }));
        }
        pump
    }

    /// `WM_IME_ENDCOMPOSITION`: committed (the result came just before) or
    /// cancelled - the inline text goes either way.
    pub(crate) fn end(&mut self, doc: &mut Document) -> bool {
        if !std::mem::take(&mut self.composing) {
            return false;
        }
        doc.composition(Composition::End)
    }

    /// After a pump: what the IME needs for what has focus now - complete a
    /// composition focus moved away from, switch the IME on / off, keep the
    /// candidate window at the caret. `None` when nothing changed. The calls
    /// themselves ([`apply`]) send messages back to the window, so the caller
    /// queues them to run outside its borrow of the window state (ADR-0067).
    /// `hwnd` is the window the focus shows in (the page's, or a view's,
    /// ADR-0188): another one than last time starts over there.
    pub(crate) fn plan(&mut self, doc: &Document, dpi_scale: f32, hwnd: HWND) -> Option<ImeOps> {
        if self.window != Some(hwnd) {
            self.window = Some(hwnd);
            self.enabled = None;
            self.caret = None;
        }
        let state = doc.text_input_state();
        let focus = state.map(|s| s.node);
        let mut ops = ImeOps::default();
        if self.composing && focus != self.focus {
            ops.complete = true;
        }
        self.focus = focus;

        let want = state.is_some_and(|s| !s.password);
        if self.enabled != Some(want) {
            self.enabled = Some(want);
            self.caret = None;
            ops.associate = Some(want);
        }
        if want && let Some(c) = state.and_then(|s| s.caret) {
            let px = |v: f32| (v * dpi_scale).round() as i32;
            let caret = (px(c.x), px(c.y), px(c.w.max(1.0)), px(c.h));
            if self.caret != Some(caret) {
                self.caret = Some(caret);
                ops.place = Some(caret);
            }
        }
        (ops.complete || ops.associate.is_some() || ops.place.is_some()).then_some(ops)
    }
}

/// IMM calls [`Ime::plan`] decided on.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ImeOps {
    /// finish the open composition (focus moved away)
    complete: bool,
    /// associate the default input context (`true`) or none
    associate: Option<bool>,
    /// the caret, physical client px `(x, y, w, h)`
    place: Option<(i32, i32, i32, i32)>,
}

/// Run `ops` against `hwnd`. Re-enters the window procedure (IMM sends
/// `WM_IME_*`): call it with no borrow of the window's state live.
pub(crate) fn apply(hwnd: HWND, ops: ImeOps) {
    if ops.complete
        && let Some(ctx) = Context::get(hwnd)
    {
        // SAFETY: a notification on a live context of our window.
        let _ = unsafe { ImmNotifyIME(ctx.himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0) };
    }
    if let Some(on) = ops.associate {
        // SAFETY: (re)associate the default context, or none, with our own
        // window.
        let _ = unsafe {
            if on {
                ImmAssociateContextEx(hwnd, HIMC::default(), IACE_DEFAULT)
            } else {
                ImmAssociateContextEx(hwnd, HIMC::default(), 0)
            }
        };
    }
    let Some((x, y, w, h)) = ops.place else {
        return;
    };
    let Some(ctx) = Context::get(hwnd) else {
        return;
    };
    let at = POINT { x, y };
    let around = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    // Different IMEs read different hints: the composition window's point,
    // the candidate position, or the rectangle to keep clear - give all
    // three.
    let comp = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: at,
        rcArea: around,
    };
    let cand = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_CANDIDATEPOS,
        ptCurrentPos: POINT { x, y: y + h },
        rcArea: RECT::default(),
    };
    let keep_clear = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_EXCLUDE,
        ptCurrentPos: at,
        rcArea: around,
    };
    // SAFETY: plain IMM placement calls with local structs on a live context
    // of our window.
    unsafe {
        let _ = ImmSetCompositionWindow(ctx.himc, &comp);
        let _ = ImmSetCandidateWindow(ctx.himc, &cand);
        let _ = ImmSetCandidateWindow(ctx.himc, &keep_clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::{Code, EventKind, Modifiers};

    /// A document with a text field, a password field and a button, the
    /// host delivering text (as the window does).
    fn doc() -> Document {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(300.0, 200.0));
        d.set_host_text_input(true);
        d.load_html(
            "<style>input, button { display: block }</style>\
             <input id=t><input id=p type=password><button id=b>b</button>",
        );
        d.pump(&mut rwg_layout::CrudeText);
        d
    }

    fn value(d: &Document, id: &str) -> String {
        d.dom()
            .get_attribute(d.query(id).unwrap(), "value")
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn wm_char_pairs_surrogates_and_drops_control_characters() {
        let mut d = doc();
        let t = d.query("#t").unwrap();
        d.set_focus(Some(t), true);
        let mut ime = Ime::default();
        for unit in "a\u{8}\t\r".encode_utf16() {
            ime.on_char(&mut d, unit);
        }
        assert_eq!(
            value(&d, "#t"),
            "a",
            "Backspace / Tab / Enter are keys, not text"
        );
        let emoji: Vec<u16> = "😀".encode_utf16().collect();
        assert_eq!(emoji.len(), 2);
        ime.on_char(&mut d, emoji[0]);
        assert_eq!(value(&d, "#t"), "a", "half a pair waits");
        ime.on_char(&mut d, emoji[1]);
        assert_eq!(value(&d, "#t"), "a😀");
        // a lone low surrogate is dropped
        ime.on_char(&mut d, 0xDC00);
        assert_eq!(value(&d, "#t"), "a😀");

        // a keydown a listener cancelled: its character doesn't type
        d.on(t, EventKind::KeyDown, |_, e| e.prevent_default());
        d.key_down('x', Code::KeyX, Modifiers::default(), false);
        ime.key_down_done(&d);
        ime.on_char(&mut d, 'x' as u16);
        assert_eq!(value(&d, "#t"), "a😀");
    }

    #[test]
    fn plan_switches_the_ime_with_focus_and_places_it_once() {
        let mut d = doc();
        let mut ime = Ime::default();
        // nothing focused: the IME goes off (first decision)
        let ops = ime
            .plan(&d, 1.0, HWND::default())
            .expect("a first decision");
        assert_eq!(ops.associate, Some(false));
        assert!(
            ime.plan(&d, 1.0, HWND::default()).is_none(),
            "nothing changed"
        );

        // a text field: on, and placed at its caret (scaled to device px)
        let t = d.query("#t").unwrap();
        d.set_focus(Some(t), true);
        d.pump(&mut rwg_layout::CrudeText);
        let ops = ime.plan(&d, 2.0, HWND::default()).expect("focus changed");
        assert_eq!(ops.associate, Some(true));
        let caret = d.text_input_state().unwrap().caret.unwrap();
        assert_eq!(
            ops.place,
            Some((
                (caret.x * 2.0).round() as i32,
                (caret.y * 2.0).round() as i32,
                (caret.w.max(1.0) * 2.0).round() as i32,
                (caret.h * 2.0).round() as i32,
            ))
        );
        assert!(
            ime.plan(&d, 2.0, HWND::default()).is_none(),
            "same caret: no calls"
        );

        // typing moves the caret: placed again, not re-associated
        d.text_input("abc");
        d.pump(&mut rwg_layout::CrudeText);
        let ops = ime.plan(&d, 2.0, HWND::default()).expect("caret moved");
        assert_eq!(ops.associate, None);
        assert!(ops.place.is_some());

        // composing, then focus moves to the password field: complete the
        // composition and switch the IME off
        ime.start(&mut d);
        let p = d.query("#p").unwrap();
        d.set_focus(Some(p), true);
        let ops = ime.plan(&d, 2.0, HWND::default()).expect("focus moved");
        assert!(ops.complete);
        assert_eq!(ops.associate, Some(false));
        assert!(ops.place.is_none(), "no IME in a password field");

        // a button: still off, nothing to do
        let b = d.query("#b").unwrap();
        d.set_focus(Some(b), true);
        ime.end(&mut d);
        let ops = ime.plan(&d, 2.0, HWND::default());
        assert!(ops.is_none_or(|o| !o.complete && o.associate.is_none()));
    }

    /// Mid-composition, a resize or a scroll moves the field: the IME is
    /// placed again at the new caret, and the composition stays open. (The
    /// window plans after every pump, `render_now`'s on a resize included.)
    #[test]
    fn a_resize_or_scroll_mid_composition_places_the_ime_again() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(400.0, 200.0));
        d.set_host_text_input(true);
        d.load_html(
            "<style>body { margin: 0 } #t { display: block; width: 100px; margin: 50px auto }\
             </style><input id=t><div style='height: 2000px'></div>",
        );
        let t = d.query("#t").unwrap();
        d.set_focus(Some(t), true);
        d.pump(&mut rwg_layout::CrudeText);
        let mut ime = Ime::default();
        let first = ime
            .plan(&d, 1.0, HWND::default())
            .and_then(|o| o.place)
            .expect("placed");
        ime.start(&mut d);

        // narrower window: the centred field moves left
        d.set_viewport(rwg_geom::Size::new(300.0, 200.0));
        d.pump(&mut rwg_layout::CrudeText);
        let ops = ime.plan(&d, 1.0, HWND::default()).expect("the caret moved");
        let resized = ops.place.expect("placed again");
        assert!(resized.0 < first.0, "{resized:?} left of {first:?}");
        assert!(!ops.complete, "the composition goes on");

        // scrolled: it moves up
        d.scroll_by(d.document(), 0.0, 30.0);
        d.pump(&mut rwg_layout::CrudeText);
        let ops = ime.plan(&d, 1.0, HWND::default()).expect("the caret moved");
        let scrolled = ops.place.expect("placed again");
        assert_eq!(scrolled.1, resized.1 - 30);
        assert!(!ops.complete);
    }

    /// The focus moves to a field in another window (a dialog in a window
    /// of its own, ADR-0188): the IME is set up there again - associated
    /// and placed - even with the same caret.
    #[test]
    fn another_window_sets_the_ime_up_again() {
        let mut d = Document::new();
        d.set_host_text_input(true);
        d.load_html("<input id=t>");
        let t = d.query("#t").unwrap();
        d.set_focus(Some(t), true);
        d.pump(&mut rwg_layout::CrudeText);
        let mut ime = Ime::default();
        let page = HWND(std::ptr::without_provenance_mut(1));
        let dialog = HWND(std::ptr::without_provenance_mut(2));
        assert!(ime.plan(&d, 1.0, page).is_some());
        assert!(ime.plan(&d, 1.0, page).is_none());
        let ops = ime.plan(&d, 1.0, dialog).expect("another window");
        assert_eq!(ops.associate, Some(true));
        assert!(ops.place.is_some());
    }

    #[test]
    fn utf16_offsets_become_byte_offsets() {
        let s = "aЖ😀b";
        assert_eq!(utf16_to_byte(s, 0), 0);
        assert_eq!(utf16_to_byte(s, 1), 1);
        assert_eq!(utf16_to_byte(s, 2), 3);
        assert_eq!(utf16_to_byte(s, 4), 7, "past the surrogate pair");
        assert_eq!(utf16_to_byte(s, 99), s.len());
    }
}
