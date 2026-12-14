use super::*;
use crate::{Code, CrudeText, EventKind, Modifiers, NamedKey};
use std::cell::RefCell;
use std::rc::Rc;

fn page() -> (Document, NodeId) {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option id=a value=A>A</option><option id=b value=B disabled>B</option><option id=c value=C>C</option></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    d.set_focus(Some(select), true);
    (d, select)
}

#[test]
fn select_popup_before_can_cancel_without_native_request() {
    let (mut d, select) = page();
    d.on(select, EventKind::BeforePopup, move |_, event| {
        assert_eq!(event.target, select);
        event.prevent_default();
    });
    d.request_select_popup(select);
    assert!(d.select_picker().is_none());
    assert!(d.take_view_requests().is_empty());
}

#[test]
fn select_popup_before_prepares_value_before_rows_are_copied() {
    let (mut d, select) = page();
    d.on(select, EventKind::BeforePopup, move |ctx, _| {
        ctx.set_attribute(select, "value", "C");
    });
    d.request_select_popup(select);
    assert_eq!(d.dom().get_attribute(select, "value"), Some("C"));
    let (_, root) = d.select_picker().unwrap();
    let chosen = d
        .dom()
        .children(root)
        .find(|&n| d.dom().has_state(n, StateKind::Checked))
        .unwrap();
    assert_eq!(d.dom().get_attribute(chosen, "value"), Some("C"));
}

#[test]
fn select_popup_states_and_generic_close() {
    let (mut d, select) = page();
    d.request_select_popup(select);
    let (_, root) = d.select_picker().unwrap();
    assert!(d.dom().has_state(select, StateKind::OwnsPopup));
    assert!(d.dom().has_state(root, StateKind::Popup));
    assert!(d.close_popup(root));
    assert!(!d.close_popup(root));
    assert!(!d.dom().has_state(select, StateKind::OwnsPopup));
    assert!(d.select_picker().is_none());
}

#[test]
fn select_popup_closed_arrows_skip_disabled_values() {
    let (mut d, select) = page();
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.dom().get_attribute(select, "value"), Some("C"));
    d.key_down(
        NamedKey::ArrowUp,
        Code::ArrowUp,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.dom().get_attribute(select, "value"), Some("A"));
}

#[test]
fn select_popup_closes_when_owner_or_original_options_change() {
    for (id, name, value) in [
        ("#s", "disabled", ""),
        ("#s", "style", "display:none"),
        ("#a", "value", "changed"),
    ] {
        let (mut d, select) = page();
        d.request_select_popup(select);
        let node = d.query(id).unwrap();
        d.set_attribute(node, name, value);
        d.pump(&mut CrudeText);
        assert!(
            d.select_picker().is_none(),
            "{id} {name} must invalidate the popup"
        );
    }
}

#[cfg(feature = "a11y")]
#[test]
fn select_popup_accessibility_reports_expanded_and_collapse() {
    use crate::accesskit::Action;
    let (mut d, select) = page();
    d.request_select_popup(select);
    let tree = d.accessibility_tree(1.0);
    let node = &tree
        .nodes
        .iter()
        .find(|(_, n)| n.html_id() == Some("s"))
        .unwrap()
        .1;
    assert_eq!(node.is_expanded(), Some(true));
    assert!(node.supports_action(Action::Collapse));
    let id = tree
        .nodes
        .iter()
        .find(|(_, n)| n.html_id() == Some("s"))
        .unwrap()
        .0;
    assert!(d.accessibility_action(&crate::accesskit::ActionRequest {
        action: Action::Collapse,
        target_tree: crate::accesskit::TreeId::ROOT,
        target_node: id,
        data: None,
    }));
    assert!(d.select_picker().is_none());
}

fn request(d: &mut Document, select: NodeId) -> (NodeId, u64) {
    d.request_select_popup(select);
    let (_, root) = d.select_picker().unwrap();
    let serial = d.inner.borrow().picker.as_ref().unwrap().instance.serial;
    d.set_view_size(root, Size::new(180.0, 120.0));
    d.pump(&mut CrudeText);
    (root, serial)
}

#[test]
fn select_popup_lifecycle_waits_for_host_and_targets_owner() {
    let (mut d, select) = page();
    let events = Rc::new(RefCell::new(Vec::new()));
    for kind in [
        EventKind::BeforePopup,
        EventKind::PopupOpened,
        EventKind::PopupClosed,
    ] {
        let events = events.clone();
        d.on(select, kind, move |ctx, event| {
            assert_eq!(event.target, select);
            events
                .borrow_mut()
                .push((kind, ctx.dom().has_state(select, StateKind::OwnsPopup)));
        });
    }
    let (root, serial) = request(&mut d, select);
    assert_eq!(
        events.borrow().as_slice(),
        &[(EventKind::BeforePopup, false)]
    );
    assert!(d.popup_opened(root, serial));
    assert!(!d.popup_opened(root, serial));
    assert_eq!(d.focused(), Some(select));
    assert!(d.close_popup(root));
    assert!(d.dom().get(root).is_none());
    assert_eq!(events.borrow().len(), 2);
    d.popup_closed(root, serial);
    d.popup_closed(root, serial);
    assert_eq!(
        events.borrow().as_slice(),
        &[
            (EventKind::BeforePopup, false),
            (EventKind::PopupOpened, true),
            (EventKind::PopupClosed, false)
        ]
    );
}

#[test]
fn select_popup_stale_ack_and_native_failure_do_not_affect_reopening() {
    let (mut d, select) = page();
    let closed = Rc::new(RefCell::new(0));
    let count = closed.clone();
    d.on(select, EventKind::PopupClosed, move |_, _| {
        *count.borrow_mut() += 1
    });
    let (old, old_serial) = request(&mut d, select);
    assert!(d.popup_opened(old, old_serial));
    d.close_select_picker();
    let (root, serial) = request(&mut d, select);
    assert_ne!(serial, old_serial);
    d.popup_closed(old, old_serial);
    d.popup_failed(old, old_serial);
    assert!(d.is_popup_instance(root, serial));
    assert_eq!(*closed.borrow(), 0);
    // Failure before readiness emits no opened/closed pair.
    d.popup_failed(root, serial);
    assert!(d.select_picker().is_none());
    assert_eq!(*closed.borrow(), 0);
    let (root, serial) = request(&mut d, select);
    assert!(d.popup_opened(root, serial));
    // Unexpected host destruction also clears the logical state.
    d.popup_closed(root, serial);
    assert!(d.select_picker().is_none());
    assert_eq!(*closed.borrow(), 1);
}

#[cfg(feature = "script")]
#[test]
fn select_popup_js_prepares_empty_options_and_closes_through_actual_root() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s></select>");
    d.pump(&mut CrudeText);
    d.eval_script("document.on('beforepopup', 'select', function() { this.innerHTML = '<option>Caption value</option><option value=x>X</option>'; });").unwrap();
    let select = d.query("#s").unwrap();
    let (root, serial) = request(&mut d, select);
    assert!(d.popup_opened(root, serial));
    assert_eq!(d.dom().children(root).count(), 2);
    assert_eq!(
        d.eval_script("$('#s').$('rwg-picker option').closest(':popup').closePopup()")
            .unwrap(),
        "true"
    );
    assert!(d.select_picker().is_none());
}

#[cfg(feature = "script")]
#[test]
fn select_popup_option_mutations_invalidate_snapshot_without_wrong_selection() {
    for edit in [
        "$('#a').textContent = 'Changed'",
        "$('#a').classList.add('changed')",
        "$('#a').remove()",
        "$('#s').innerHTML = '<option>Replacement</option>'",
        "$('#s').remove()",
    ] {
        let (mut d, select) = page();
        let (root, serial) = request(&mut d, select);
        d.popup_opened(root, serial);
        d.eval_script(edit).unwrap();
        d.pump(&mut CrudeText);
        assert!(d.select_picker().is_none(), "{edit}");
        assert!(!d.pick_from_picker(0));
        d.popup_closed(root, serial);
    }
}

#[test]
fn select_popup_noop_values_leave_snapshot_open_and_selection_is_unchanged() {
    let (mut d, select) = page();
    let (root, serial) = request(&mut d, select);
    d.popup_opened(root, serial);
    d.set_attribute(select, "value", "A");
    let original = d.query("#a").unwrap();
    d.set_attribute(original, "value", "A");
    d.remove_attribute(original, "disabled");
    assert!(d.is_popup_instance(root, serial));
    let changes = Rc::new(RefCell::new(0));
    let count = changes.clone();
    d.on(select, EventKind::Change, move |_, _| {
        *count.borrow_mut() += 1
    });
    assert!(!d.pick_from_picker(0));
    assert_eq!(*changes.borrow(), 0);
    assert!(d.select_picker().is_none());
}

#[test]
fn select_popup_document_replacement_clears_snapshot_and_closes_by_serial() {
    let (mut d, select) = page();
    let (old_root, old_serial) = request(&mut d, select);
    d.popup_opened(old_root, old_serial);
    d.take_view_requests();
    d.load_html("<select id=s><option value=A>A</option><option value=C>C</option></select>");
    assert!(
        d.select_picker().is_none(),
        "replacement must clear the old snapshot before scripts/pump"
    );
    d.pump(&mut CrudeText);
    assert!(d.select_picker().is_none());
    assert!(d.take_view_requests().iter().any(|r| matches!(r, ViewRequest::PopupClose { root, serial } if *root == old_root && *serial == old_serial)));
    let select = d.query("#s").unwrap();
    let (root, serial) = request(&mut d, select);
    assert!(!d.popup_opened(old_root, old_serial));
    d.popup_closed(old_root, old_serial);
    assert!(d.is_popup_instance(root, serial));
}

#[test]
fn select_popup_disabled_boundaries_do_not_change_value() {
    let (mut d, select) = page();
    d.set_attribute(d.query("#c").unwrap(), "disabled", "");
    for key in [NamedKey::ArrowUp, NamedKey::ArrowDown] {
        d.key_down(key, Code::Unidentified, Modifiers::default(), false);
        assert_eq!(d.dom().get_attribute(select, "value"), Some("A"));
    }
    d.set_attribute(d.query("#a").unwrap(), "disabled", "");
    let (_, root) = {
        d.request_select_popup_with_keyboard(select, true);
        d.select_picker().unwrap()
    };
    d.set_view_size(root, Size::new(180.0, 120.0));
    d.pump(&mut CrudeText);
    for key in [NamedKey::Home, NamedKey::End, NamedKey::ArrowDown] {
        d.key_down(key, Code::Unidentified, Modifiers::default(), false);
        assert!(d.inner.borrow().picker_current().is_none());
    }
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert!(d.select_picker().is_none());
    assert_eq!(d.dom().get_attribute(select, "value"), Some("A"));
}

#[test]
fn select_popup_text_value_emits_input_then_change() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option>First</option><option>  Caption value  </option></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    for kind in [EventKind::Input, EventKind::Change] {
        let seen = events.clone();
        d.on(select, kind, move |_, _| seen.borrow_mut().push(kind));
    }
    request(&mut d, select);
    assert!(d.pick_from_picker(1));
    assert_eq!(
        d.dom().get_attribute(select, "value"),
        Some("Caption value")
    );
    assert_eq!(*events.borrow(), [EventKind::Input, EventKind::Change]);
}

#[test]
fn select_popup_revalidates_disabled_owner_after_preparation() {
    let (mut d, select) = page();
    d.on(select, EventKind::BeforePopup, move |ctx, _| {
        ctx.set_attribute(select, "disabled", "");
    });
    d.request_select_popup(select);
    assert!(d.select_picker().is_none());
    assert!(d.take_view_requests().is_empty());
}

#[cfg(feature = "script")]
#[test]
fn select_popup_generated_row_edits_cannot_choose_an_obsolete_snapshot() {
    for edit in [
        "$('#s').$('rwg-picker option').remove()",
        "$('#s').$('rwg-picker option').setAttribute('value', 'changed')",
        "$('#s').$('rwg-picker option').textContent = 'Changed'",
        "$('#s').$('rwg-picker').innerHTML = '<option>Replacement</option>'",
    ] {
        let (mut d, select) = page();
        d.set_attribute(select, "value", "C");
        request(&mut d, select);
        d.eval_script(edit).unwrap();
        assert!(
            !d.pick_from_picker(0),
            "{edit}: reject the obsolete mapping"
        );
        d.key_down(
            NamedKey::ArrowDown,
            Code::ArrowDown,
            Modifiers::default(),
            false,
        );
        assert!(
            d.select_picker().is_none(),
            "{edit}: input closes the invalid list"
        );
        d.pump(&mut CrudeText);
        assert!(d.select_picker().is_none(), "{edit}: discard the snapshot");
        assert_eq!(d.dom().get_attribute(select, "value"), Some("C"));
    }
}

#[test]
fn select_popup_empty_preparation_and_disabled_choice_leave_value_unchanged() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    let calls = Rc::new(RefCell::new(0));
    let seen = calls.clone();
    d.on(select, EventKind::BeforePopup, move |_, _| {
        *seen.borrow_mut() += 1
    });
    d.request_select_popup(select);
    assert_eq!(*calls.borrow(), 1);
    assert!(d.select_picker().is_none());
    assert!(d.take_view_requests().is_empty());

    let (mut d, select) = page();
    request(&mut d, select);
    assert!(!d.pick_from_picker(1));
    assert_eq!(d.dom().get_attribute(select, "value"), Some("A"));
    assert!(d.select_picker().is_some());
}

#[test]
fn nested_select_option_label_changes_caption_without_changing_text_value() {
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option label='Shown caption'> raw value </option></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    let (options, selected) = crate::behavior::gather_options(&d.dom(), select);
    assert_eq!(options[0].label, "Shown caption");
    assert_eq!(options[0].value, "raw value");
    assert_eq!(selected, Some(0));
    assert_eq!(d.dom().get_attribute(select, "value"), Some("raw value"));
}

#[test]
fn nested_select_optgroup_participates_in_initial_value_and_flat_navigation() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option value=a>A</option><optgroup id=g label=Group><option value=b selected label=Beta>B</option><option value=c>C</option></optgroup></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    assert_eq!(d.dom().get_attribute(select, "value"), Some("b"));
    let (options, selected) = crate::behavior::gather_options(&d.dom(), select);
    assert_eq!(options.len(), 3);
    assert_eq!(options[1].label, "Beta");
    assert_eq!(selected, Some(1));
    d.set_focus(Some(select), true);
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.dom().get_attribute(select, "value"), Some("c"));
    let (root, _) = request(&mut d, select);
    assert!(d.query("rwg-picker optgroup").is_some());
    assert_eq!(d.inner.borrow().picker_rows().len(), 3);
    assert!(d.dom().text_content(root).contains("Group"));
}

#[test]
fn nested_select_disabled_optgroup_disables_options_and_is_skipped() {
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option value=a>A</option><optgroup disabled label=Unavailable><option id=b value=b>B</option></optgroup><option value=c>C</option></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    assert!(d.dom().is_disabled(d.query("#b").unwrap()));
    d.set_focus(Some(select), true);
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.dom().get_attribute(select, "value"), Some("c"));
}

#[test]
fn nested_select_legacy_data_resolution_rejects_disabled_group_and_stale_value() {
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><option value=a>A</option><optgroup disabled><option value=b>B</option></optgroup><optgroup><option id=c value=c>C</option></optgroup></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    d.request_select_popup(select);
    let req = d.take_pending_select_popup().unwrap();
    assert!(!d.resolve_select_popup(&req, Some(1)));
    assert!(d.resolve_select_popup(&req, Some(2)));
    d.set_attribute(d.query("#c").unwrap(), "value", "changed");
    assert!(!d.resolve_select_popup(&req, Some(2)));
}

#[test]
fn nested_group_heading_is_not_a_row_and_mutation_invalidates_the_snapshot() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html("<select id=s><optgroup id=g label=Formats><option id=a value=a label=Alpha>A</option><option value=b>B</option></optgroup></select>");
    d.pump(&mut CrudeText);
    let select = d.query("#s").unwrap();
    let (root, _) = request(&mut d, select);
    let heading = d.query("rwg-optgroup-label").unwrap();
    assert_eq!(d.inner.borrow().picker_row_at(heading), None);
    assert_eq!(d.inner.borrow().picker_rows().len(), 2);
    assert_eq!(d.dom().select_options(select).count(), 2);
    d.set_attribute(d.query("#g").unwrap(), "label", "Changed");
    assert!(!d.pick_from_picker(1));
    d.pump(&mut CrudeText);
    assert!(d.select_picker().is_none());
    assert!(d.dom().get(root).is_none());
}

#[test]
fn grouped_label_controls_intrinsic_width_and_preserves_authored_group_accessibility() {
    let mut d = Document::new();
    d.set_window_views(true);
    d.set_viewport(Size::new(600.0, 400.0));
    d.load_html("<select id=short><option>X</option></select><select id=long><optgroup id=g label=Formats role=group aria-label='Custom formats'><option label='A much longer display caption'>X</option></optgroup></select>");
    d.pump(&mut CrudeText);
    let short = d.query("#short").unwrap();
    let long = d.query("#long").unwrap();
    assert!(d.box_of(long).unwrap().w > d.box_of(short).unwrap().w + 100.0);
    request(&mut d, long);
    let group = d.query("rwg-picker optgroup").unwrap();
    assert_eq!(
        d.dom().get_attribute(group, "aria-label"),
        Some("Custom formats")
    );
    assert_eq!(d.dom().get_attribute(group, "id"), None);
    assert_eq!(d.dom().get_attribute(group, "role"), Some("group"));
}

#[test]
fn grouped_disabled_rows_use_the_same_theme_color_as_explicit_disabled_rows() {
    for theme in [rwg_css::ua::Theme::Windows, rwg_css::ua::Theme::Mac] {
        for dark in [false, true] {
            let mut d = Document::new();
            d.set_ua_theme(theme);
            d.set_dark_mode(dark);
            d.set_window_views(true);
            d.set_viewport(Size::new(400.0, 300.0));
            d.load_html("<select id=s><option value=a>A</option><option value=b disabled>B</option><optgroup disabled label=Unavailable><option value=c>C</option></optgroup></select>");
            d.pump(&mut CrudeText);
            let select = d.query("#s").unwrap();
            request(&mut d, select);
            let rows = d
                .inner
                .borrow()
                .picker_rows()
                .iter()
                .map(|r| r.row)
                .collect::<Vec<_>>();
            let color = |n| d.computed_style(n).unwrap().color;
            assert_eq!(
                color(rows[1]),
                color(rows[2]),
                "{theme:?}: inherited disabled must be visible"
            );
            assert_ne!(color(rows[0]), color(rows[2]));
        }
    }
}
