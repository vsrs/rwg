use crate::surface::Connection;
use rwg_engine::{Code, Document, Key, Modifiers, MouseButton, NamedKey};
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
        k::XK_Left => ArrowLeft,
        k::XK_Right => ArrowRight,
        k::XK_Up => ArrowUp,
        k::XK_Down => ArrowDown,
        k::XK_Escape => Escape,
        k::XK_Tab | 0xfe20 => Tab,
        k::XK_Return | k::XK_KP_Enter => Enter,
        k::XK_BackSpace => Backspace,
        k::XK_Delete => Delete,
        k::XK_Insert => Insert,
        k::XK_Home => Home,
        k::XK_End => End,
        k::XK_Page_Up => PageUp,
        k::XK_Page_Down => PageDown,
        k::XK_Control_L | k::XK_Control_R => Control,
        k::XK_Shift_L | k::XK_Shift_R => Shift,
        k::XK_Alt_L | k::XK_Alt_R => Alt,
        k::XK_Super_L | k::XK_Super_R => Meta,
        _ => {
            let ks = xkeysym::Keysym::new(sym);
            if let Some(ch) = ks.key_char().filter(|c| !c.is_control()) {
                return Key::char(ch);
            }
            ks.name()
                .and_then(|n| NamedKey::parse(n.trim_start_matches("XK_")))
                .unwrap_or(Unidentified)
        }
    };
    Key::Named(n)
}
// Physical key positions in the XKB evdev keymap, independent of layout.
pub(crate) fn code(n: u32, key: &Key) -> Code {
    match n {
        10..=19 => [
            Code::Digit1,
            Code::Digit2,
            Code::Digit3,
            Code::Digit4,
            Code::Digit5,
            Code::Digit6,
            Code::Digit7,
            Code::Digit8,
            Code::Digit9,
            Code::Digit0,
        ][n as usize - 10],
        24..=33 => [
            Code::KeyQ,
            Code::KeyW,
            Code::KeyE,
            Code::KeyR,
            Code::KeyT,
            Code::KeyY,
            Code::KeyU,
            Code::KeyI,
            Code::KeyO,
            Code::KeyP,
        ][n as usize - 24],
        38..=46 => [
            Code::KeyA,
            Code::KeyS,
            Code::KeyD,
            Code::KeyF,
            Code::KeyG,
            Code::KeyH,
            Code::KeyJ,
            Code::KeyK,
            Code::KeyL,
        ][n as usize - 38],
        52..=58 => [
            Code::KeyZ,
            Code::KeyX,
            Code::KeyC,
            Code::KeyV,
            Code::KeyB,
            Code::KeyN,
            Code::KeyM,
        ][n as usize - 52],
        37 => Code::ControlLeft,
        105 => Code::ControlRight,
        50 => Code::ShiftLeft,
        62 => Code::ShiftRight,
        64 => Code::AltLeft,
        108 => Code::AltRight,
        65 => Code::Space,
        104 => Code::NumpadEnter,
        _ => Code::parse(key.as_str()).unwrap_or(Code::Unidentified),
    }
}
pub fn keyboard(
    conn: &Connection,
    doc: &mut Document,
    mut e: x::XKeyEvent,
    pressed: &mut [bool; 256],
    ime: &mut crate::ime::Input,
) {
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
        if e.keycode == 0 {
            ime.flush(doc, commit);
            return;
        }
        doc.key_down(key.clone(), code, mods, repeat);
        if (!mods.ctrl && !mods.alt && !mods.meta || mods.alt_graph)
            && !doc.last_key_default_prevented()
        {
            if commit.is_some() {
                ime.flush(doc, commit);
            } else if key.ch().is_some() {
                doc.text_input(key.as_str());
            }
        }
    } else {
        doc.key_up(key, code, mods);
    }
}
pub fn motion(doc: &mut Document, e: x::XMotionEvent, scale: f32) {
    let held = u8::from(e.state & x::Button1Mask != 0)
        | (u8::from(e.state & x::Button3Mask != 0) * 2)
        | (u8::from(e.state & x::Button2Mask != 0) * 4);
    doc.pointer_moved(
        Point::new(e.x as f32 / scale, e.y as f32 / scale),
        modifiers(e.state),
        held,
    );
}
pub fn button(
    doc: &mut Document,
    e: x::XButtonEvent,
    scale: f32,
    selection: &crate::clipboard::Selection,
) {
    let p = Point::new(e.x as f32 / scale, e.y as f32 / scale);
    let mods = modifiers(e.state);
    let down = e.type_ == x::ButtonPress;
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
            }
            return;
        }
        8 => MouseButton::Back,
        9 => MouseButton::Forward,
        _ => return,
    };
    if down {
        doc.pointer_down(p, b, mods);
    } else if b == MouseButton::Middle {
        doc.middle_paste(p, mods, || selection.read_primary());
    } else {
        doc.pointer_up(p, b, mods);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_and_position() {
        assert_eq!(key(0x06c1).ch(), Some('а'));
        assert_eq!(code(41, &key(0x06c1)), Code::KeyF);
        assert!(key(k::XK_Up).is(NamedKey::ArrowUp));
    }
}
