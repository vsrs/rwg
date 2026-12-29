//! Event types as types (ADR-0191): the engine's own event names are an
//! enum, [`EventKind`]; an event's type is one of them or a name a script
//! made up ([`EventType::Custom`]: `dispatchEvent(new Event("my-thing"))`).
//! A listener or a behavior asks for a kind, not a string, so a typo
//! doesn't compile instead of never firing.

use byteyarn::Yarn;
use rwg_value::names::ident;

/// The engine's event names, each once: the variant and its DOM string.
macro_rules! event_kinds {
    ($($(#[$doc:meta])* $v:ident = $s:path $(| $alias:path)*,)*) => {
        /// An event the engine dispatches (or a script may), by its DOM name.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum EventKind {
            $($(#[$doc])* $v,)*
        }

        impl EventKind {
            /// Every kind.
            pub const ALL: &'static [EventKind] = &[$(EventKind::$v,)*];

            /// The DOM name (`Event.type`).
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(EventKind::$v => $s,)*
                }
            }

            /// The kind named `s`, if the engine knows it.
            pub fn parse(s: &str) -> Option<EventKind> {
                Some(match s {
                    $($s $(| $alias)* => EventKind::$v,)*
                    _ => return None,
                })
            }
        }
    };
}

event_kinds! {
    Click = ident::CLICK,
    AuxClick = ident::AUXCLICK,
    MouseDown = ident::MOUSEDOWN,
    MouseUp = ident::MOUSEUP,
    MouseMove = ident::MOUSEMOVE,
    MouseEnter = ident::MOUSEENTER,
    MouseLeave = ident::MOUSELEAVE,
    MouseOver = ident::MOUSEOVER,
    MouseOut = ident::MOUSEOUT,
    Wheel = ident::WHEEL,
    DragRequest = ident::DRAGREQUEST,
    DragEnter = ident::DRAGENTER,
    DragOver = ident::DRAGOVER,
    DragLeave = ident::DRAGLEAVE,
    Drop = ident::DROP,
    KeyDown = ident::KEYDOWN,
    KeyUp = ident::KEYUP,
    Focus = ident::FOCUS,
    Blur = ident::BLUR,
    FocusIn = ident::FOCUSIN,
    FocusOut = ident::FOCUSOUT,
    Input = ident::INPUT,
    Change = ident::CHANGE,
    /// The system clipboard changed. Native hosts send this with `clipboard-watch`.
    ClipboardChange = ident::CLIPBOARDCHANGE,
    Navigate = ident::NAVIGATE,
    GotPointerCapture = ident::GOTPOINTERCAPTURE,
    LostPointerCapture = ident::LOSTPOINTERCAPTURE,
    /// a `<dialog>` closed (ADR-0185)
    Close = ident::CLOSE,
    /// Esc, a cancel button or a close button asked a `<dialog>` to close
    Cancel = ident::CANCEL,
    /// a `<details>` opened or closed (ADR-0264); doesn't bubble
    Toggle = ident::TOGGLE,
    /// Prepare a select/SplitButton popup before measurement; cancelable (ADR-0291).
    BeforePopup = ident::BEFOREPOPUP,
    /// A select/SplitButton popup's native view is ready.
    PopupOpened = ident::POPUPOPENED,
    /// A select/SplitButton popup's native view closed.
    PopupClosed = ident::POPUPCLOSED,
    /// An uncanceled menu-item activation, targeted at its SplitButton.
    Command = ident::COMMAND,
    /// committed text (a typed character, an IME result, the emoji panel)
    TextInput = ident::TEXTINPUT,
    /// before an edit - entered text, a deletion, an undo: cancelable, a
    /// mask / filter cancels it (ADR-0085, ADR-0091)
    BeforeInput = ident::BEFOREINPUT,
    /// asks the element under the pointer for its tip, when it shows
    /// (ADR-0170)
    TooltipRequest = ident::TOOLTIPREQUEST,
    /// before a copy / cut / paste, cancelable, with the text as
    /// `clipboardData` (ADR-0091)
    Copy = ident::COPY,
    Cut = ident::CUT,
    Paste = ident::PASTE,
    CompositionStart = ident::COMPOSITIONSTART,
    CompositionUpdate = ident::COMPOSITIONUPDATE,
    CompositionEnd = ident::COMPOSITIONEND,
    /// CSS transitions (ADR-0094): created (still in its delay), started,
    /// finished, cancelled - they bubble and can't be cancelled
    TransitionRun = ident::TRANSITIONRUN,
    TransitionStart = ident::TRANSITIONSTART,
    TransitionEnd = ident::TRANSITIONEND,
    TransitionCancel = ident::TRANSITIONCANCEL,
    /// CSS animations (ADR-0097): the delay is over, a new iteration, the
    /// end, removed while running - they bubble and can't be cancelled
    AnimationStart = ident::ANIMATIONSTART,
    AnimationIteration = ident::ANIMATIONITERATION,
    AnimationEnd = ident::ANIMATIONEND,
    AnimationCancel = ident::ANIMATIONCANCEL,
    /// a scroll container's offset changed this frame - once per frame;
    /// the page's bubbles to the window, an element's doesn't (ADR-0110)
    Scroll = ident::SCROLL,
    /// a scroll came to rest (ADR-0110)
    ScrollEnd = ident::SCROLLEND,
    /// the window became the active one, or stopped being it (ADR-0058)
    Activate = ident::ACTIVATE,
    Deactivate = ident::DEACTIVATE,
    /// Initial document scripts and styles have settled (ADR-0283).
    DomContentLoaded = ident::DOMCONTENT_LOADED | ident::DOCUMENT_READY | ident::READY,
    /// DOM parsed; page scripts have not run yet.
    DocumentParsed = ident::PARSED | ident::DOCUMENT_PARSED,
    /// Initial resources settled, including failed requests.
    DocumentComplete = ident::COMPLETE | ident::DOCUMENT_COMPLETE,
    /// An image finished decoding. Does not bubble.
    Load = ident::LOAD,
    /// An image failed to load or decode. Does not bubble.
    Error = ident::ERROR,
    /// A normal unload request; preventDefault vetoes it.
    DocumentCloseRequest = ident::CLOSEREQUEST | ident::DOCUMENT_UNLOAD_REQUEST,
    DocumentUnload = ident::UNLOAD | ident::DOCUMENT_UNLOAD,
}

/// An event's type: a kind the engine knows, or a name a script made up.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum EventType {
    Known(EventKind),
    Custom(Yarn),
}

impl EventType {
    /// The type named `s`: a known kind, else a custom name.
    pub fn parse(s: &str) -> EventType {
        EventKind::parse(s).map_or_else(|| EventType::Custom(Yarn::copy(s)), EventType::Known)
    }

    /// The DOM name.
    pub fn as_str(&self) -> &str {
        match self {
            EventType::Known(k) => k.as_str(),
            EventType::Custom(s) => s.as_str(),
        }
    }

    /// The kind, if it's one the engine knows.
    pub fn kind(&self) -> Option<EventKind> {
        match self {
            EventType::Known(k) => Some(*k),
            EventType::Custom(_) => None,
        }
    }

    /// It's the kind `k`.
    pub fn is(&self, k: EventKind) -> bool {
        self.kind() == Some(k)
    }
}

impl From<EventKind> for EventType {
    fn from(k: EventKind) -> EventType {
        EventType::Known(k)
    }
}

impl PartialEq<EventKind> for EventType {
    fn eq(&self, k: &EventKind) -> bool {
        self.is(*k)
    }
}

impl std::fmt::Display for EventType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Display for EventKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_ones_are_custom() {
        for &k in EventKind::ALL {
            assert_eq!(EventKind::parse(k.as_str()), Some(k));
            assert_eq!(EventType::parse(k.as_str()), EventType::Known(k));
        }
        let custom = EventType::parse("my-thing");
        assert_eq!(custom.as_str(), "my-thing");
        assert_eq!(custom.kind(), None);
        assert!(EventType::Known(EventKind::Click) == EventKind::Click);
        assert_eq!(EventKind::KeyDown.to_string(), "keydown");
    }

    #[test]
    fn document_aliases_resolve_to_the_same_known_kinds() {
        for (canonical, alias) in [
            ("parsed", "document-parsed"),
            ("DOMContentLoaded", "document-ready"),
            ("DOMContentLoaded", "ready"),
            ("complete", "document-complete"),
            ("closerequest", "document-unload-request"),
            ("unload", "document-unload"),
        ] {
            assert_eq!(EventType::parse(canonical), EventType::parse(alias));
        }
    }
}
