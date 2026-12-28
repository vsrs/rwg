//! Both XKB frontends share logical keys and evdev positions.
use rwg_engine::{Code, Key, NamedKey};
use xkeysym::key as k;

pub(crate) fn key(sym: u32) -> Key {
    use NamedKey::*;
    let n = match sym {
        k::Left | k::KP_Left => ArrowLeft,
        k::Right | k::KP_Right => ArrowRight,
        k::Up | k::KP_Up => ArrowUp,
        k::Down | k::KP_Down => ArrowDown,
        k::Escape => Escape,
        k::Tab | k::KP_Tab | k::ISO_Left_Tab => Tab,
        k::Return | k::KP_Enter => Enter,
        k::BackSpace => Backspace,
        k::Delete | k::KP_Delete => Delete,
        k::Insert | k::KP_Insert => Insert,
        k::Home | k::KP_Home => Home,
        k::End | k::KP_End => End,
        k::Page_Up | k::KP_Page_Up => PageUp,
        k::Page_Down | k::KP_Page_Down => PageDown,
        k::Control_L | k::Control_R => Control,
        k::Shift_L | k::Shift_R => Shift,
        k::Alt_L | k::Alt_R => Alt,
        k::Super_L | k::Super_R | k::Meta_L | k::Meta_R => Meta,
        k::ISO_Level3_Shift | k::Mode_switch => AltGraph,
        k::Caps_Lock => CapsLock,
        k::Num_Lock => NumLock,
        k::Scroll_Lock => ScrollLock,
        k::KP_Begin | k::Clear => Clear,
        k::Print => PrintScreen,
        k::Menu => ContextMenu,
        k::Multi_key => Compose,
        k::XF86_AudioLowerVolume => AudioVolumeDown,
        k::XF86_AudioRaiseVolume => AudioVolumeUp,
        k::XF86_AudioMute => AudioVolumeMute,
        k::XF86_AudioPlay => MediaPlayPause,
        k::XF86_AudioStop => MediaStop,
        k::XF86_AudioPrev => MediaTrackPrevious,
        k::XF86_AudioNext => MediaTrackNext,
        k::XF86_Back => BrowserBack,
        k::XF86_Forward => BrowserForward,
        k::XF86_HomePage => BrowserHome,
        k::XF86_Refresh => BrowserRefresh,
        k::XF86_Search => BrowserSearch,
        k::XF86_Mail => LaunchMail,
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

// Layout and Num Lock must never change a known physical evdev code.
pub(crate) fn code(n: u32, key: &Key) -> Code {
    match crate::keyboard_gen::evdev_to_code(n) {
        Code::Unidentified => Code::parse(key.as_str()).unwrap_or(Code::Unidentified),
        code => code,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keypad_and_layout_independent_positions() {
        for (n, sym, expected) in [
            (47, k::colon, Code::Semicolon),
            (47, 0x06d6, Code::Semicolon),
            (79, k::KP_Home, Code::Numpad7),
            (79, k::KP_7, Code::Numpad7),
            (91, k::KP_Delete, Code::NumpadDecimal),
            (108, k::ISO_Level3_Shift, Code::AltRight),
            (133, k::Super_L, Code::MetaLeft),
            (121, k::XF86_AudioMute, Code::AudioVolumeMute),
        ] {
            assert_eq!(code(n - 8, &key(sym)), expected);
        }
        assert!(key(k::KP_Home).is(NamedKey::Home));
        assert_eq!(key(k::KP_7).ch(), Some('7'));
        assert!(key(k::ISO_Level3_Shift).is(NamedKey::AltGraph));
        assert!(key(k::dead_grave).is(NamedKey::Dead));
        assert!(key(k::Multi_key).is(NamedKey::Compose));
    }
    #[test]
    fn layout_and_position() {
        assert_eq!(key(0x06c1).ch(), Some('\u{430}'));
        assert_eq!(code(33, &key(0x06c1)), Code::KeyF);
        assert!(key(k::Up).is(NamedKey::ArrowUp));
    }
}
