//! Element states as types (ADR-0191): what a `:name` pseudo-class tests.
//! The engine's own states are an enum, [`StateKind`]; a state a page
//! or a host makes up (`:state(name)`, a behavior's `key-pressed`) is
//! [`State::Custom`]. A selector holds the parsed state and an element
//! stores the known ones as bits, so a typo doesn't compile instead of
//! never matching.

use byteyarn::Yarn;
use rwg_value::names::ident;

/// The engine's states, each once: the variant and its pseudo-class name.
macro_rules! state_kinds {
    ($($(#[doc = $doc:literal])* $(#[cfg($condition:meta)])? $v:ident = $s:path,)*) => {
        /// A state the engine sets (or a host may), by its pseudo-class name.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum StateKind {
            $($(#[doc = $doc])* $(#[cfg($condition)])? $v,)*
        }

        impl StateKind {
            /// Every kind.
            pub const ALL: &'static [StateKind] = &[$($(#[cfg($condition)])? StateKind::$v,)*];

            /// The pseudo-class name.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $($(#[cfg($condition)])? StateKind::$v => $s,)*
                }
            }

            /// The kind named `s`, if the engine knows it.
            pub fn parse(s: &str) -> Option<StateKind> {
                Some(match s {
                    $($(#[cfg($condition)])? $s => StateKind::$v,)*
                    _ => return None,
                })
            }
        }
    };
}

state_kinds! {
    Hover = ident::HOVER,
    Active = ident::ACTIVE,
    Focus = ident::FOCUS,
    FocusWithin = ident::FOCUS_WITHIN,
    FocusVisible = ident::FOCUS_VISIBLE,
    Checked = ident::CHECKED,
    /// put on by a host or a behavior; `:disabled` also matches a disabled
    /// form control by its attribute
    Disabled = ident::DISABLED,
    /// put on by a host or a behavior; `:read-only` is computed
    ReadOnly = ident::READONLY,
    Expanded = ident::EXPANDED,
    Collapsed = ident::COLLAPSED,
    Current = ident::CURRENT,
    Visited = ident::VISITED,
    Link = ident::LINK,
    Target = ident::TARGET,
    Default = ident::DEFAULT,
    /// a checkbox neither checked nor not
    Indeterminate = ident::INDETERMINATE,
    /// on the root while the window isn't the active one (ADR-0058)
    WindowInactive = ident::WINDOW_INACTIVE,
    /// on the body while plain Alt is held (ADR-0133)
    AccessKeys = ident::ACCESSKEYS,
    /// on a text field while typing replaces the next character (ADR-0143)
    Overwrite = ident::OVERWRITE,
    /// the top modal dialog (ADR-0185)
    Modal = ident::MODAL,
    /// on `<html>` while a modal dialog is open (ADR-0185)
    RwgModal = ident::RWG_MODAL,
    /// a dialog in a window of its own (ADR-0188)
    Window = ident::WINDOW,
    /// on `<html>` while the page takes a dark scheme and the system is
    /// dark: the UA sheet's dark controls apply (ADR-0200)
    Dark = ident::DARK,
    /// A SplitButton currently owns an interactive popup (ADR-0288).
    OwnsPopup = ident::OWNS_POPUP,
    /// The root of a displayed SplitButton popup (ADR-0288).
    Popup = ident::POPUP,
    KeyboardHover = ident::KBD_HOVER,
    PrimaryHover = ident::PRIMARY_HOVER,
    PrimaryActive = ident::PRIMARY_ACTIVE,
    #[cfg(feature = "table")]
    Selected = ident::SELECTED,
    #[cfg(feature = "table")]
    Odd = ident::ODD,
    #[cfg(feature = "table")]
    Even = ident::EVEN,
    #[cfg(feature = "table")]
    TableFiltered = ident::TABLE_FILTERED,
    #[cfg(feature = "table")]
    TableEditing = ident::TABLE_EDITING,
    #[cfg(feature = "tree")]
    TreeRowHover = ident::TREE_ROW_HOVER,
    #[cfg(feature = "tree")]
    TreeContentHover = ident::TREE_CONTENT_HOVER,
    #[cfg(feature = "tree")]
    TreeExpanderHover = ident::TREE_EXPANDER_HOVER,
    #[cfg(feature = "tree")]
    TreeExpanderActive = ident::TREE_EXPANDER_ACTIVE,
    #[cfg(feature = "tree")]
    TreeLoading = ident::TREE_LOADING,
    #[cfg(feature = "tree")]
    TreeError = ident::TREE_ERROR,
    #[cfg(feature = "tree")]
    TreeEditing = ident::TREE_EDITING,
}

/// An element state: one the engine knows, or a name a page made up.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum State {
    Known(StateKind),
    Custom(Yarn),
}

impl State {
    /// The state named `s`: a known kind, else a custom name.
    pub fn parse(s: &str) -> State {
        StateKind::parse(s).map_or_else(|| State::Custom(Yarn::copy(s)), State::Known)
    }

    /// A custom state named `s` (a known name is still the known state).
    pub fn custom(s: &str) -> State {
        State::parse(s)
    }

    /// The pseudo-class name.
    pub fn as_str(&self) -> &str {
        match self {
            State::Known(k) => k.as_str(),
            State::Custom(s) => s.as_str(),
        }
    }

    /// The kind, if the engine knows the state.
    pub fn kind(&self) -> Option<StateKind> {
        match self {
            State::Known(k) => Some(*k),
            State::Custom(_) => None,
        }
    }
}

impl From<StateKind> for State {
    fn from(k: StateKind) -> State {
        State::Known(k)
    }
}

impl From<&State> for State {
    fn from(s: &State) -> State {
        s.clone()
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_ones_are_custom() {
        for &k in StateKind::ALL {
            assert_eq!(StateKind::parse(k.as_str()), Some(k));
            assert_eq!(State::parse(k.as_str()), State::Known(k));
        }
        let custom = State::parse("key-pressed");
        assert_eq!(custom.as_str(), "key-pressed");
        assert_eq!(custom.kind(), None);
        assert_eq!(State::custom("hover"), State::Known(StateKind::Hover));
    }

    #[test]
    fn disabled_collection_states_remain_available_as_custom_names() {
        #[cfg(not(feature = "tree"))]
        for name in [
            ident::TREE_ROW_HOVER,
            ident::TREE_LOADING,
            ident::TREE_EDITING,
        ] {
            assert!(matches!(State::parse(name), State::Custom(_)));
        }
        #[cfg(not(feature = "table"))]
        for name in [ident::SELECTED, ident::ODD, ident::TABLE_FILTERED] {
            assert!(matches!(State::parse(name), State::Custom(_)));
        }
    }
}
