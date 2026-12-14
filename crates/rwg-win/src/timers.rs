//! Every `SetTimer` id on the main window, in one place. Two features once
//! shared an id: the tooltip's `KillTimer` stopped the animation timer, and
//! animations advanced only while the pointer moved (ADR-0094's fix). A
//! test keeps them distinct.

/// The text-caret blink.
pub(crate) const CARET_BLINK: usize = 1;
/// The tooltip's initial show delay elapsed (`tooltip.rs`).
pub(crate) const TOOLTIP_SHOW: usize = 2;
/// The visible tooltip's auto-hide elapsed (`tooltip.rs`).
pub(crate) const TOOLTIP_HIDE: usize = 3;
/// Animation frames while the document animates, else a wake for the next
/// script timer (ADR-0094, ADR-0099).
pub(crate) const ANIMATION: usize = 4;
/// An accessibility update held back (ADR-0209, `a11y.rs`).
#[cfg(feature = "a11y")]
pub(crate) const A11Y: usize = 5;

#[cfg(test)]
mod tests {
    #[test]
    fn timer_ids_are_distinct() {
        let ids = [
            super::CARET_BLINK,
            super::TOOLTIP_SHOW,
            super::TOOLTIP_HIDE,
            super::ANIMATION,
            #[cfg(feature = "a11y")]
            super::A11Y,
        ];
        for (i, a) in ids.iter().enumerate() {
            assert!(!ids[i + 1..].contains(a), "timer id {a} used twice");
        }
    }
}
