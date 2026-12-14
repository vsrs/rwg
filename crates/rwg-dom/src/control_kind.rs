//! What kind of control an `<input>` or a `<button>` is, from its `type`
//! attribute (ADR-0191): parsed once into an enum, not compared as text
//! wherever it matters.

use crate::{Dom, NodeId};
use rwg_value::names::ident;

/// An `<input>`'s `type`. A missing or unknown one is `Text`, as in HTML.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InputKind {
    Text,
    Search,
    Tel,
    Url,
    Email,
    Password,
    Number,
    Range,
    Color,
    Date,
    Month,
    Week,
    Time,
    DateTimeLocal,
    Checkbox,
    Radio,
    File,
    Submit,
    Image,
    Reset,
    Button,
    Hidden,
}

impl InputKind {
    /// Every kind with its `type` value.
    const NAMES: [(InputKind, &'static str); 22] = [
        (InputKind::Text, ident::TEXT),
        (InputKind::Search, ident::SEARCH),
        (InputKind::Tel, ident::TEL),
        (InputKind::Url, ident::URL),
        (InputKind::Email, ident::EMAIL),
        (InputKind::Password, ident::PASSWORD),
        (InputKind::Number, ident::NUMBER),
        (InputKind::Range, ident::RANGE),
        (InputKind::Color, ident::COLOR),
        (InputKind::Date, ident::DATE),
        (InputKind::Month, ident::MONTH),
        (InputKind::Week, ident::WEEK),
        (InputKind::Time, ident::TIME),
        (InputKind::DateTimeLocal, ident::DATETIME_LOCAL),
        (InputKind::Checkbox, ident::CHECKBOX),
        (InputKind::Radio, ident::RADIO),
        (InputKind::File, ident::FILE),
        (InputKind::Submit, ident::SUBMIT),
        (InputKind::Image, ident::IMAGE),
        (InputKind::Reset, ident::RESET),
        (InputKind::Button, ident::BUTTON),
        (InputKind::Hidden, ident::HIDDEN),
    ];

    /// The kind a `type` attribute value names, without case; `Text` for
    /// none or an unknown one.
    pub fn parse(type_attr: Option<&str>) -> InputKind {
        type_attr
            .and_then(|t| {
                Self::NAMES
                    .iter()
                    .find(|(_, n)| n.eq_ignore_ascii_case(t.trim()))
            })
            .map_or(InputKind::Text, |&(k, _)| k)
    }

    /// The `type` value.
    pub fn as_str(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(k, _)| *k == self)
            .map_or(ident::TEXT, |(_, n)| n)
    }

    /// A one-line text field: `text`, `search`, `password`, `email`,
    /// `url`, `tel` - what the `edit` behavior takes.
    pub const fn is_text(self) -> bool {
        matches!(
            self,
            InputKind::Text
                | InputKind::Search
                | InputKind::Password
                | InputKind::Email
                | InputKind::Url
                | InputKind::Tel
        )
    }

    /// A button labelled by its `value`: `submit`, `button`, `reset`.
    pub const fn is_button(self) -> bool {
        matches!(
            self,
            InputKind::Submit | InputKind::Button | InputKind::Reset
        )
    }

    /// `checkbox` or `radio`.
    pub const fn is_checkable(self) -> bool {
        matches!(self, InputKind::Checkbox | InputKind::Radio)
    }

    /// A one-line text field: the kinds the UA sheet gives `behavior: edit`.
    pub const fn is_text_field(self) -> bool {
        matches!(
            self,
            InputKind::Text
                | InputKind::Search
                | InputKind::Password
                | InputKind::Email
                | InputKind::Url
                | InputKind::Tel
        )
    }
}

/// A `<button>`'s `type`. A missing or unknown one is `Submit`, as in HTML;
/// `checkbox` / `radio` are rwg's checkable content buttons.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ButtonKind {
    Submit,
    Button,
    Reset,
    Checkbox,
    Radio,
    /// An action button with an independent popup region (ADR-0288).
    Split,
}

impl ButtonKind {
    /// The kind a `type` attribute value names, without case.
    pub fn parse(type_attr: Option<&str>) -> ButtonKind {
        match type_attr.map(|t| t.trim().to_ascii_lowercase()).as_deref() {
            Some(ident::BUTTON) => ButtonKind::Button,
            Some(ident::RESET) => ButtonKind::Reset,
            Some(ident::CHECKBOX) => ButtonKind::Checkbox,
            Some(ident::RADIO) => ButtonKind::Radio,
            Some("split") => ButtonKind::Split,
            _ => ButtonKind::Submit,
        }
    }
}

impl Dom {
    /// `id`'s kind if it's an `<input>`.
    pub fn input_kind(&self, id: NodeId) -> Option<InputKind> {
        let el = self.get(id)?.as_element()?;
        el.name
            .eq_ignore_ascii_case(ident::INPUT)
            .then(|| InputKind::parse(el.attr(ident::TYPE)))
    }

    /// `id`'s kind if it's a `<button>`.
    pub fn button_kind(&self, id: NodeId) -> Option<ButtonKind> {
        let el = self.get(id)?.as_element()?;
        el.name
            .eq_ignore_ascii_case(ident::BUTTON)
            .then(|| ButtonKind::parse(el.attr(ident::TYPE)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_parse_as_html_says() {
        assert_eq!(InputKind::parse(None), InputKind::Text);
        assert_eq!(InputKind::parse(Some("CheckBox")), InputKind::Checkbox);
        assert_eq!(
            InputKind::parse(Some("datetime-local")),
            InputKind::DateTimeLocal
        );
        assert_eq!(InputKind::parse(Some("bogus")), InputKind::Text);
        for (k, n) in InputKind::NAMES {
            assert_eq!(InputKind::parse(Some(n)), k);
            assert_eq!(k.as_str(), n);
        }
        assert!(InputKind::Password.is_text() && !InputKind::Number.is_text());
        assert!(InputKind::Reset.is_button() && !InputKind::Image.is_button());
        assert_eq!(ButtonKind::parse(None), ButtonKind::Submit);
        assert_eq!(ButtonKind::parse(Some("BUTTON")), ButtonKind::Button);
        assert_eq!(ButtonKind::parse(Some("x")), ButtonKind::Submit);
    }

    #[test]
    fn only_inputs_and_buttons_have_a_kind() {
        let mut d = Dom::new();
        let root = d.document();
        let i = d.create_element("input");
        d.set_attribute(i, "type", "radio");
        let b = d.create_element("button");
        let p = d.create_element("p");
        for n in [i, b, p] {
            d.append_child(root, n);
        }
        assert_eq!(d.input_kind(i), Some(InputKind::Radio));
        assert_eq!(d.button_kind(b), Some(ButtonKind::Submit));
        assert_eq!(d.input_kind(p), None);
        assert_eq!(d.button_kind(i), None);
    }
}
