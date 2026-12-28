use crate::surface::Connection;
use rwg_engine::{Code, Document, Key, Modifiers, MouseButton, NamedKey, SbAxis, ScrollbarPart};
use rwg_geom::Point;
use x11_dl::{keysym as k, xlib as x};

fn modifiers(bits: u32) -> Modifiers {
    Modifiers {
        ctrl: bits & x::ControlMask != 0,
        shift: bits & x::ShiftMask != 0,
        alt: bits & x::Mod1Mask != 0,
        meta: bits & x::Mod4Mask != 0,
        alt_graph: bits & x::Mod5Mask != 0,
    }
}
pub(crate) fn key(sym: u32) -> Key {
    use NamedKey::*;
    let n = match sym {
        k::XK_Left | k::XK_KP_Left => ArrowLeft,
        k::XK_Right | k::XK_KP_Right => ArrowRight,
        k::XK_Up | k::XK_KP_Up => ArrowUp,
        k::XK_Down | k::XK_KP_Down => ArrowDown,
        k::XK_Escape => Escape,
        k::XK_Tab | k::XK_KP_Tab | k::XK_ISO_Left_Tab => Tab,
        k::XK_Return | k::XK_KP_Enter => Enter,
        k::XK_BackSpace => Backspace,
        k::XK_Delete | k::XK_KP_Delete => Delete,
        k::XK_Insert | k::XK_KP_Insert => Insert,
        k::XK_Home | k::XK_KP_Home => Home,
        k::XK_End | k::XK_KP_End => End,
        k::XK_Page_Up | k::XK_KP_Page_Up => PageUp,
        k::XK_Page_Down | k::XK_KP_Page_Down => PageDown,
        k::XK_Control_L | k::XK_Control_R => Control,
        k::XK_Shift_L | k::XK_Shift_R => Shift,
        k::XK_Alt_L | k::XK_Alt_R => Alt,
        k::XK_Super_L | k::XK_Super_R | k::XK_Meta_L | k::XK_Meta_R => Meta,
        k::XK_ISO_Level3_Shift | k::XK_Mode_switch => AltGraph,
        k::XK_Caps_Lock => CapsLock,
        k::XK_Num_Lock => NumLock,
        k::XK_Scroll_Lock => ScrollLock,
        k::XK_KP_Begin | k::XK_Clear => Clear,
        k::XK_Print => PrintScreen,
        k::XK_Menu => ContextMenu,
        k::XK_Multi_key => Compose,
        k::XF86XK_AudioLowerVolume => AudioVolumeDown,
        k::XF86XK_AudioRaiseVolume => AudioVolumeUp,
        k::XF86XK_AudioMute => AudioVolumeMute,
        k::XF86XK_AudioPlay => MediaPlayPause,
        k::XF86XK_AudioStop => MediaStop,
        k::XF86XK_AudioPrev => MediaTrackPrevious,
        k::XF86XK_AudioNext => MediaTrackNext,
        k::XF86XK_Back => BrowserBack,
        k::XF86XK_Forward => BrowserForward,
        k::XF86XK_HomePage => BrowserHome,
        k::XF86XK_Refresh => BrowserRefresh,
        k::XF86XK_Search => BrowserSearch,
        k::XF86XK_Mail => LaunchMail,
        _ => {
            let ks = xkeysym::Keysym::new(sym);
            if let Some(ch) = ks.key_char().filter(|c| !c.is_control()) {
                return Key::char(ch);
            }
            if ks
                .name()
                .is_some_and(|s| s.trim_start_matches("XK_").starts_with("dead_"))
            {
                return Key::Named(Dead);
            }
            ks.name()
                .and_then(|n| NamedKey::parse(n.trim_start_matches("XK_")))
                .unwrap_or(Unidentified)
        }
    };
    Key::Named(n)
}
// The evdev XKB keymap reserves the first eight positions. A remapped
// symbol (including Num Lock) must never change a known physical code.
pub(crate) fn code(n: u32, key: &Key) -> Code {
    match crate::keyboard_gen::evdev_to_code(n.saturating_sub(8)) {
        Code::Unidentified => Code::parse(key.as_str()).unwrap_or(Code::Unidentified),
        code => code,
    }
}
pub fn keyboard(
    conn: &Connection,
    doc: &mut Document,
    mut e: x::XKeyEvent,
    pressed: &mut [bool; 256],
    ime: &mut crate::ime::Input,
) {
    // XIM can deliver a commit without any physical key. Do not mark
    // slot zero as pressed or discard composition callbacks on shortcuts.
    if e.keycode == 0 {
        if e.type_ == x::KeyPress {
            let commit = ime.lookup(&mut e);
            ime.flush(doc, commit);
        }
        return;
    }
    let index = e.keycode as u8;
    let (mut consumed, mut sym) = (0, 0);
    // SAFETY: XKB writes to stack-owned outputs on this display.
    unsafe {
        (conn.x.XkbLookupKeySym)(conn.d, index, e.state, &mut consumed, &mut sym);
    }
    let key = key(sym as u32);
    let code = code(e.keycode, &key);
    let mods = modifiers(e.state);
    let down = e.type_ == x::KeyPress;
    let repeat = std::mem::replace(&mut pressed[index as usize], down);
    if down {
        let commit = ime.lookup(&mut e);
        doc.key_down(key.clone(), code, mods, repeat);
        if (!mods.ctrl && !mods.alt && !mods.meta || mods.alt_graph)
            && !doc.last_key_default_prevented()
        {
            if commit.is_some() {
                ime.flush(doc, commit);
            } else if key.ch().is_some() {
                doc.text_input(key.as_str());
            }
        } else {
            ime.flush(doc, None);
        }
    } else {
        doc.key_up(key, code, mods);
    }
}

/// X11's implicit button grab keeps delivering motion and release to the
/// window that received the press, including outside its bounds. A menu
/// chain shares one grab, so remember which panel owns the scrollbar.
#[derive(Default)]
pub(crate) struct Pointer {
    #[cfg(feature = "system-drag-drop")]
    pub request: Option<rwg_engine::drag_drop::source::Request>,
    pub tips: crate::tooltip::Tips,
    pressed: Option<(ScrollbarPart, f32)>,
    pub scroll_view: Option<rwg_dom::NodeId>,
}

fn along(axis: SbAxis, p: Point) -> f32 {
    if axis == SbAxis::Y { p.y } else { p.x }
}

impl Pointer {
    pub fn scrolling(&self) -> bool {
        self.pressed.is_some()
    }

    pub fn end_scroll(&mut self, doc: &mut Document) -> bool {
        self.finish_scroll(doc, None)
    }

    fn finish_scroll(&mut self, doc: &mut Document, release: Option<Point>) -> bool {
        let Some((part, _)) = self.pressed.take() else {
            return false;
        };
        self.scroll_view = None;
        if part.on_thumb {
            if let Some(p) = release {
                doc.scrollbar_drag_end_at(p);
            } else {
                doc.scrollbar_drag_end();
            }
        }
        true
    }

    fn press(&mut self, doc: &mut Document, p: Point) -> bool {
        if doc.pointer_capture_element().is_some() {
            return false;
        }
        let Some(part) = doc.scrollbar_at(p) else {
            return false;
        };
        // Pointer coordinates are local to the window. Keeping the initial
        // difference preserves both the grab offset and any page scroll.
        let grab = along(part.axis, p) - part.thumb_start;
        self.scroll_view = doc.pointer_view();
        self.pressed = Some((part, grab));
        if part.on_thumb {
            doc.scrollbar_drag_start(part, p);
        } else if let Some(g) = doc.scrollbar_geom(part.node) {
            let vertical = part.axis == SbAxis::Y;
            let track = if vertical { g.v_track } else { g.h_track };
            let mut step = 0.9 * if vertical { track.h } else { track.w };
            let offset = if part.node == doc.document() {
                0.
            } else if let (Some(b), Some(v)) =
                (doc.box_of(part.node), doc.viewport_rect_of(part.node))
            {
                if vertical { b.y - v.y } else { b.x - v.x }
            } else {
                0.
            };
            if grab + offset < 0. {
                step = -step;
            }
            if vertical {
                doc.scroll_by(part.node, 0., step);
            } else {
                doc.scroll_by(part.node, step, 0.);
            }
        }
        true
    }

    fn drag(&self, doc: &mut Document, p: Point) {
        if let Some((part, grab)) = self.pressed
            && part.on_thumb
        {
            doc.scrollbar_drag_to(part, along(part.axis, p) - grab);
        }
    }

    pub fn motion(
        &mut self,
        doc: &mut Document,
        e: x::XMotionEvent,
        scale: f32,
        _win: Option<rwg_engine::Window>,
    ) {
        let held = u8::from(e.state & x::Button1Mask != 0)
            | (u8::from(e.state & x::Button3Mask != 0) * 2)
            | (u8::from(e.state & x::Button2Mask != 0) * 4);
        let p = Point::new(e.x as f32 / scale, e.y as f32 / scale);
        if held & 1 == 0 {
            self.finish_scroll(doc, Some(p));
        } else {
            self.drag(doc, p);
        }
        #[cfg(feature = "system-drag-drop")]
        if let Some(win) = _win
            && held & 1 != 0
            && !self.scrolling()
        {
            self.request = doc
                .drag_pointer_moved(win, p, modifiers(e.state), held, Point::new(4., 4.))
                .1;
            self.tips.dismiss(doc);
            return;
        }
        doc.pointer_moved(p, modifiers(e.state), held);
        if held == 0 && doc.pointer_capture_element().is_none() {
            self.tips.motion(
                doc,
                Point::new(e.x_root as _, e.y_root as _),
                std::time::Instant::now(),
            );
        } else {
            self.tips.dismiss(doc);
        }
    }
    pub fn button(
        &mut self,
        doc: &mut Document,
        e: x::XButtonEvent,
        scale: f32,
        selection: &crate::clipboard::Selection,
    ) {
        let p = Point::new(e.x as f32 / scale, e.y as f32 / scale);
        let mods = modifiers(e.state);
        let down = e.type_ == x::ButtonPress;
        if down {
            self.tips.dismiss(doc);
        }
        let b = match e.button {
            1 => MouseButton::Left,
            2 => MouseButton::Middle,
            3 => MouseButton::Right,
            4..=7 => {
                if down {
                    let delta = if e.button.is_multiple_of(2) {
                        -48.
                    } else {
                        48.
                    };
                    let (dx, dy) = if e.button >= 6 || mods.shift {
                        (delta, 0.)
                    } else {
                        (0., delta)
                    };
                    doc.wheel_notched(p, dx, dy, mods);
                    self.tips.wheel(
                        doc,
                        Point::new(e.x_root as _, e.y_root as _),
                        std::time::Instant::now(),
                    );
                }
                return;
            }
            8 => MouseButton::Back,
            9 => MouseButton::Forward,
            _ => return,
        };
        if b == MouseButton::Left
            && (down && self.press(doc, p) || !down && self.finish_scroll(doc, Some(p)))
        {
            return;
        }
        if down {
            doc.pointer_down(p, b, mods);
        } else if b == MouseButton::Middle {
            doc.middle_paste(p, mods, || selection.read_primary());
        } else {
            doc.pointer_up(p, b, mods);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_scrollbars_and_page_the_track_inside_a_scrolled_page() {
        let mut doc = Document::new();
        let mut text = rwg_engine::CrudeText;
        doc.set_viewport(rwg_geom::Size::new(280., 250.));
        doc.load_html("<style>body{margin:0;height:900px}#s{width:160px;height:120px;overflow:auto}</style>\
             <div style='height:300px'></div><div id=s><div style='width:620px;height:600px'></div></div>");
        doc.pump(&mut text);
        let page = doc.document();
        doc.scroll_by(page, 0., 280.);
        doc.pump(&mut text);
        let s = doc.query("#s").unwrap();
        let mut bars = Pointer::default();
        let g = doc.scrollbar_geom(s).unwrap();
        let local = |p: Point| Point::new(p.x, p.y - 280.);
        let p = local(g.v_thumb.center());
        assert!(bars.press(&mut doc, p));
        bars.drag(&mut doc, p);
        assert!(doc.scroll_offset(s).y < 0.01);
        bars.drag(&mut doc, Point::new(-20., 350.));
        assert!(bars.end_scroll(&mut doc));
        doc.pump(&mut text);
        assert!(doc.scroll_offset(s).y > 450.);
        let above = local(g.v_track.center());
        assert!(bars.press(&mut doc, above));
        assert!(bars.end_scroll(&mut doc));
        doc.pump(&mut text);
        let after = doc.scroll_offset(s).y;
        assert!((300.0..450.).contains(&after));
        assert!(bars.press(&mut doc, local(g.h_thumb.center())));
        bars.drag(&mut doc, Point::new(360., -10.));
        bars.end_scroll(&mut doc);
        doc.pump(&mut text);
        assert!(doc.scroll_offset(s).x > 430.);
        assert_eq!(doc.scroll_offset(s).y, after);
        assert_eq!(doc.scroll_offset(page).y, 280.);
        let track = doc.scrollbar_geom(s).unwrap().v_track;
        let below = local(Point::new(track.center().x, track.bottom() - 1.));
        assert!(bars.press(&mut doc, below));
        bars.end_scroll(&mut doc);
        doc.pump(&mut text);
        assert!(doc.scroll_offset(s).y > after);
    }
    #[test]
    fn keypad_and_layout_independent_positions() {
        for (n, sym, expected) in [
            (47, k::XK_colon, Code::Semicolon),
            (47, 0x06d6, Code::Semicolon),
            (79, k::XK_KP_Home, Code::Numpad7),
            (79, k::XK_KP_7, Code::Numpad7),
            (91, k::XK_KP_Delete, Code::NumpadDecimal),
            (108, k::XK_ISO_Level3_Shift, Code::AltRight),
            (133, k::XK_Super_L, Code::MetaLeft),
            (121, k::XF86XK_AudioMute, Code::AudioVolumeMute),
        ] {
            assert_eq!(code(n, &key(sym)), expected);
        }
        assert!(key(k::XK_KP_Home).is(NamedKey::Home));
        assert_eq!(key(k::XK_KP_7).ch(), Some('7'));
        assert!(key(k::XK_ISO_Level3_Shift).is(NamedKey::AltGraph));
        assert!(key(k::XK_dead_grave).is(NamedKey::Dead));
        assert!(key(k::XK_Multi_key).is(NamedKey::Compose));
    }
    #[test]
    fn layout_and_position() {
        assert_eq!(key(0x06c1).ch(), Some('а'));
        assert_eq!(code(41, &key(0x06c1)), Code::KeyF);
        assert!(key(k::XK_Up).is(NamedKey::ArrowUp));
    }
}
