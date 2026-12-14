use super::*;
use crate::{Code, CrudeText};
use std::cell::RefCell;
use std::rc::Rc;

fn page(content: &str) -> Document {
    let mut d = Document::new();
    d.set_viewport(Size::new(500.0, 350.0));
    d.set_window_views(true);
    d.load_html(content);
    d.pump(&mut CrudeText);
    d
}

fn sample() -> Document {
    page(
        "<section id=home><button id=b type=split menu=m>Save</button>\
          <menu id=m popup><li id=a value=open><span id=label>Open</span></li>\
          <li id=missing>No command</li><li id=explicit disabled>No permission</li>\
          <li id=z value=other>Other</li></menu><button id=next>Next</button></section>",
    )
}

#[test]
fn final_popup_surface_fits_its_border_and_preserves_editor_positions() {
    let mut d = page(
        "<button id=b type=split menu=m>Settings</button><menu id=m popup role=dialog style='width:221px;padding:16px;border:1px solid black'><input id=editor value=Draft></menu>",
    );
    let (_, root, _) = open(&mut d);
    let measured = d.view_content_size(&mut CrudeText, root, Size::new(500.0, 500.0));
    let surface = Size::new(
        (measured.w * 1.25).ceil() / 1.25,
        (measured.h * 1.25).ceil() / 1.25,
    );
    d.set_view_size(root, surface);
    d.pump(&mut CrudeText);
    let editor = d.query("#editor").unwrap();
    let before = d.box_of(editor);
    d.set_view_surface_size(root, surface);
    d.pump(&mut CrudeText);
    assert_eq!(
        d.box_of(root),
        Some(rwg_geom::Rect::new(0.0, 0.0, surface.w, surface.h))
    );
    assert_eq!(d.box_of(editor), before);
    assert_eq!(d.dom().get_attribute(editor, "value"), Some("Draft"));
    let frame = d.box_of(root);
    d.set_view_surface_size(root, surface);
    d.pump(&mut CrudeText);
    assert_eq!(d.box_of(root), frame, "same native size is stable");
}

fn open(d: &mut Document) -> (NodeId, NodeId, u64) {
    let owner = d.query("#b").unwrap();
    d.interaction.keyboard_last = true;
    assert!(d.open_popup(owner));
    acknowledge(d)
}

fn acknowledge(d: &mut Document) -> (NodeId, NodeId, u64) {
    let (owner, _, _) = d.popup().unwrap();
    let (_, root, serial) = d.popup().unwrap();
    d.set_view_size(root, Size::new(240.0, 200.0));
    d.pump(&mut CrudeText);
    assert!(d.popup_opened(root, serial));
    (owner, root, serial)
}

fn current(d: &Document, root: NodeId) -> Option<NodeId> {
    let dom = d.dom();
    let mut items = dom
        .descendants_iter(root)
        .filter(|&n| dom.has_state(n, rwg_dom::State::custom("kbd-hover")));
    let result = items.next();
    assert!(items.next().is_none(), "only one current menu item");
    result
}

fn point(d: &Document, node: NodeId) -> Point {
    let r = d.box_of(node).unwrap();
    Point::new(r.x + 8.0, r.y + r.h / 2.0)
}

#[test]
fn menu_current_split_mouse_open_preserves_focus_and_pointer_keyboard_share_one_item() {
    use crate::MouseButton;
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    let r = d.box_of(owner).unwrap();
    let arrow = Point::new(r.right() - 3.0, r.y + r.h / 2.0);
    d.pointer_down(arrow, MouseButton::Left, Modifiers::default());
    d.pointer_up(arrow, MouseButton::Left, Modifiers::default());
    let (_, root, _) = acknowledge(&mut d);
    let a = d.query("#a").unwrap();
    let z = d.query("#z").unwrap();
    assert_eq!(
        d.focused(),
        Some(owner),
        "mouse opening must not move focus"
    );
    assert_eq!(current(&d, root), None);
    d.set_pointer_view(Some(root));
    let p = point(&d, z);
    d.pointer_moved(p, Modifiers::default(), 0);
    assert_eq!(current(&d, root), Some(z));
    assert_eq!(d.focused(), Some(owner), "hover must not move DOM focus");
    d.key_down(
        NamedKey::ArrowUp,
        Code::ArrowUp,
        Modifiers::default(),
        false,
    );
    assert_eq!(
        current(&d, root),
        Some(a),
        "keys continue from the hovered item"
    );
    d.pointer_moved(p, Modifiers::default(), 0);
    assert_eq!(
        current(&d, root),
        Some(a),
        "stationary pointer preserves keyboard choice"
    );
    d.pointer_moved(Point::new(p.x + 1.0, p.y), Modifiers::default(), 0);
    assert_eq!(current(&d, root), Some(z));
    assert!(!d.dom().has_state(a, StateKind::FocusVisible));
    d.pump(&mut CrudeText);
    assert_ne!(
        d.computed_style(a).unwrap().background_color,
        d.computed_style(z).unwrap().background_color,
        "the theme must not highlight both focus and hover"
    );
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert!(d.popup().is_none());
    assert_eq!(
        current(&d, root),
        None,
        "closing clears the authored tree's current state"
    );
}

#[test]
fn menu_current_keyboard_open_marks_first_enabled_without_hover_duplicate() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    d.set_focus(Some(owner), true);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    let (_, root, _) = acknowledge(&mut d);
    let a = d.query("#a").unwrap();
    assert_eq!(d.focused(), Some(a));
    assert_eq!(current(&d, root), Some(a));
    assert!(d.dom().has_state(a, StateKind::FocusVisible));
}

#[test]
fn menu_current_mouse_open_does_not_autofocus_editors_and_hover_preserves_editing_focus() {
    let mut d = page(
        "<button id=b type=split menu=m>Settings</button><menu id=m popup role=dialog><input id=field autofocus><button id=apply role=menuitem value=apply>Apply</button></menu>",
    );
    let owner = d.query("#b").unwrap();
    d.set_focus(Some(owner), false);
    assert!(d.open_popup(owner));
    let (_, root, _) = acknowledge(&mut d);
    assert_eq!(d.focused(), Some(owner));
    let field = d.query("#field").unwrap();
    let apply = d.query("#apply").unwrap();
    d.set_focus(Some(field), false);
    d.set_pointer_view(Some(root));
    d.pointer_moved(point(&d, apply), Modifiers::default(), 0);
    assert_eq!(d.focused(), Some(field));
    assert_eq!(current(&d, root), Some(apply));
    d.key_down(
        NamedKey::ArrowLeft,
        Code::ArrowLeft,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.focused(), Some(field));
    d.set_attribute(apply, "disabled", "");
    d.pump(&mut CrudeText);
    assert_eq!(
        current(&d, root),
        None,
        "a disabled current item loses its highlight"
    );
}

#[test]
fn menu_current_first_arrow_after_mouse_open_enters_menu_and_skips_disabled() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    d.set_focus(Some(owner), false);
    assert!(d.open_popup(owner));
    let (_, root, _) = acknowledge(&mut d);
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(current(&d, root), d.query("#a"));
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(current(&d, root), d.query("#z"));
    d.key_down(NamedKey::Home, Code::Home, Modifiers::default(), false);
    assert_eq!(current(&d, root), d.query("#a"));
    d.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
    assert_eq!(current(&d, root), d.query("#z"));
}

#[test]
fn menu_current_select_mouse_open_keeps_value_checked_and_focus() {
    use crate::MouseButton;
    let mut d = page(
        "<select id=s><option>A</option><option selected>B</option><option disabled>C</option><option>D</option></select>",
    );
    let select = d.query("#s").unwrap();
    let p = point(&d, select);
    d.pointer_down(p, MouseButton::Left, Modifiers::default());
    d.pointer_up(p, MouseButton::Left, Modifiers::default());
    let (_, root) = d.select_picker().unwrap();
    d.set_view_size(root, Size::new(240.0, 200.0));
    d.pump(&mut CrudeText);
    let rows: Vec<_> = d.dom().children(root).collect();
    assert_eq!(
        current(&d, root),
        None,
        "mouse opening must not highlight the selected value"
    );
    assert!(d.dom().has_state(rows[1], StateKind::Checked));
    assert_eq!(d.focused(), Some(select));
    assert_eq!(d.dom().get_attribute(select, "value"), Some("B"));
    d.set_pointer_view(Some(root));
    let p = point(&d, rows[3]);
    d.pointer_moved(p, Modifiers::default(), 0);
    assert_eq!(current(&d, root), Some(rows[3]));
    d.key_down(
        NamedKey::ArrowUp,
        Code::ArrowUp,
        Modifiers::default(),
        false,
    );
    assert_eq!(current(&d, root), Some(rows[1]));
    d.pointer_moved(p, Modifiers::default(), 0);
    assert_eq!(current(&d, root), Some(rows[1]));
    d.pointer_moved(Point::new(p.x + 1.0, p.y), Modifiers::default(), 0);
    assert_eq!(current(&d, root), Some(rows[3]));
    d.pointer_moved(point(&d, rows[2]), Modifiers::default(), 0);
    assert_eq!(
        current(&d, root),
        None,
        "a disabled row is not a current item"
    );
    d.pointer_moved(p, Modifiers::default(), 0);
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert_eq!(d.dom().get_attribute(select, "value"), Some("D"));
    assert_eq!(d.focused(), Some(select));
}

#[test]
fn menu_current_select_first_arrow_starts_from_selected_value() {
    use crate::MouseButton;
    for (key, code, expected) in [
        (NamedKey::ArrowDown, Code::ArrowDown, 3),
        (NamedKey::ArrowUp, Code::ArrowUp, 0),
    ] {
        let mut d = page(
            "<select id=s><option>A</option><option selected>B</option><option disabled>C</option><option>D</option></select>",
        );
        let select = d.query("#s").unwrap();
        let p = point(&d, select);
        d.pointer_down(p, MouseButton::Left, Modifiers::default());
        d.pointer_up(p, MouseButton::Left, Modifiers::default());
        let (_, root) = d.select_picker().unwrap();
        d.pump(&mut CrudeText);
        let rows: Vec<_> = d.dom().children(root).collect();
        assert_eq!(current(&d, root), None);
        d.key_down(key, code, Modifiers::default(), false);
        assert_eq!(current(&d, root), Some(rows[expected]));
        assert_eq!(d.dom().get_attribute(select, "value"), Some("B"));
    }
}

#[test]
fn popup_preserves_authored_tree_and_reports_lifecycle_once() {
    let mut d = sample();
    let root = d.query("#m").unwrap();
    let parent = d.dom().parent(root);
    let log = Rc::new(RefCell::new(Vec::new()));
    for kind in [
        EventKind::BeforePopup,
        EventKind::PopupOpened,
        EventKind::PopupClosed,
    ] {
        let log = log.clone();
        d.on(root, kind, move |_, e| {
            log.borrow_mut().push(e.kind().unwrap())
        });
    }
    let (owner, root, serial) = open(&mut d);
    assert_eq!(d.dom().parent(root), parent);
    assert!(d.dom().has_state(root, StateKind::Popup));
    assert!(d.dom().has_state(owner, StateKind::OwnsPopup));
    assert!(!d.popup_opened(root, serial));
    assert!(d.close_popup(root));
    assert!(!d.close_popup(root));
    assert!(d.dom().get(root).is_some());
    assert!(!d.dom().has_state(root, StateKind::Popup));
    assert!(!d.dom().has_state(owner, StateKind::OwnsPopup));
    assert_eq!(d.focused(), Some(owner));
    d.popup_closed(root, serial);
    d.popup_closed(root, serial);
    assert_eq!(
        *log.borrow(),
        [
            EventKind::BeforePopup,
            EventKind::PopupOpened,
            EventKind::PopupClosed
        ]
    );
}

#[test]
fn beforepopup_can_cancel_without_states_or_native_request() {
    let mut d = sample();
    let root = d.query("#m").unwrap();
    d.on(root, EventKind::BeforePopup, |_, event| {
        event.prevent_default()
    });
    assert!(!d.open_popup(d.query("#b").unwrap()));
    assert!(d.popup().is_none());
    assert!(d.views().is_empty());
    assert!(d.take_view_requests().is_empty());
}

#[test]
fn automatic_disabled_restores_only_its_own_attribute() {
    let mut d = sample();
    let auto = d.query("#missing").unwrap();
    let explicit = d.query("#explicit").unwrap();
    assert!(d.dom().is_disabled(auto));
    d.set_attribute(auto, "value", "auto");
    d.set_attribute(explicit, "value", "explicit");
    d.pump(&mut CrudeText);
    assert!(!d.dom().is_disabled(auto));
    assert!(d.dom().is_disabled(explicit));
    d.remove_attribute(auto, "value");
    d.pump(&mut CrudeText);
    assert!(d.dom().is_disabled(auto));
    // A redundant author write adopts the attribute from the engine.
    d.set_attribute(auto, "disabled", "");
    d.set_attribute(auto, "value", "authored");
    d.pump(&mut CrudeText);
    assert!(d.dom().is_disabled(auto));
}

#[test]
fn item_click_falls_back_to_command_even_if_propagation_was_stopped() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    let label = d.query("#label").unwrap();
    let commands = Rc::new(RefCell::new(Vec::new()));
    let observed = commands.clone();
    d.on(owner, EventKind::Command, move |_, event| {
        if let EventData::Command(data) = &event.data {
            observed.borrow_mut().push(data.value.clone());
        }
    });
    d.on(label, EventKind::Click, |_, event| event.stop_propagation());
    open(&mut d);
    d.dispatch_event(Event::new(EventKind::Click, label));
    assert!(d.popup().is_none());
    assert_eq!(*commands.borrow(), ["open"]);
    open(&mut d);
    d.dispatch_event(Event::new(EventKind::Click, label));
    assert_eq!(*commands.borrow(), ["open", "open"]);
}

#[test]
fn beforepopup_content_is_measured_and_editors_keep_their_keys() {
    let mut d = page(
        "<button id=b type=split menu=m>Tools</button><div id=m popup><input id=field autofocus><textarea id=text></textarea><button id=local type=button>Local</button></div><button id=next>Next</button>",
    );
    let (owner, root, _) = open(&mut d);
    let field = d.query("#field").unwrap();
    let text = d.query("#text").unwrap();
    assert_eq!(d.focused(), Some(field));
    d.text_input("hello");
    assert_eq!(d.dom().get_attribute(field, "value"), Some("hello"));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(text));
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert!(d.popup().is_some());
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert!(d.popup().is_none());
    assert_eq!(d.focused(), Some(owner));
    assert!(d.dom().get(root).is_some());
}

#[test]
fn stale_close_does_not_change_a_reopened_popup() {
    let mut d = sample();
    let (owner, root, first) = open(&mut d);
    d.close_popup(root);
    let (_, _, second) = open(&mut d);
    assert_ne!(first, second);
    d.popup_closed(root, first);
    assert_eq!(d.popup(), Some((owner, root, second)));
    assert!(d.dom().has_state(root, StateKind::Popup));
}

#[test]
fn stale_close_never_reports_closed_while_the_same_root_is_open() {
    let mut d = sample();
    let (_, root, first) = open(&mut d);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = observed.clone();
    d.on(root, EventKind::PopupClosed, move |doc, _| {
        log.borrow_mut()
            .push(doc.dom().has_state(root, StateKind::Popup));
    });
    d.close_popup(root);
    let (_, _, second) = open(&mut d);
    d.popup_closed(root, first);
    assert!(observed.borrow().is_empty());
    d.close_popup(root);
    d.popup_closed(root, second);
    assert_eq!(*observed.borrow(), [false]);
}

#[test]
fn a_replaced_document_cannot_reuse_a_native_instance_serial() {
    let mut d = sample();
    let (_, _, first) = open(&mut d);
    d.load_html(
        "<button id=b type=split menu=m>New</button><menu id=m popup><li value=x>New</li></menu>",
    );
    d.pump(&mut CrudeText);
    let (_, root, second) = open(&mut d);
    assert_ne!(first, second);
    d.popup_failed(root, first);
    assert_eq!(d.popup().unwrap().2, second);
}

#[test]
fn disabling_an_open_owner_closes_its_popup() {
    let mut d = sample();
    let (owner, root, _) = open(&mut d);
    d.set_attribute(owner, "disabled", "");
    d.pump(&mut CrudeText);
    assert!(d.popup().is_none());
    assert!(!d.dom().has_state(root, StateKind::Popup));
}

#[cfg(feature = "script")]
#[test]
fn inserted_items_are_normalized_and_explicit_disabled_survives_reparenting() {
    let mut d = sample();
    d.eval_script("const item = document.createElement('li'); item.id = 'new'; $('#m').insertBefore(item, $('#a'));").unwrap();
    d.pump(&mut CrudeText);
    let item = d.query("#new").unwrap();
    assert!(d.dom().is_disabled(item));
    d.set_attribute(item, "disabled", "");
    d.eval_script("$('#home').appendChild($('#new'));").unwrap();
    d.pump(&mut CrudeText);
    assert!(d.dom().is_disabled(item));
}

#[test]
fn pointer_regions_are_independent_and_cross_region_release_cancels() {
    use crate::MouseButton;
    for rtl in [false, true] {
        if rtl && !cfg!(feature = "rtl") {
            continue;
        }
        let mut d = sample();
        let owner = d.query("#b").unwrap();
        if rtl {
            d.set_attribute(owner, "dir", "rtl");
            d.pump(&mut CrudeText);
        }
        let rect = d.box_of(owner).unwrap();
        let left = Point::new(rect.x + 3.0, rect.center().y);
        let right = Point::new(rect.right() - 3.0, rect.center().y);
        let (primary, arrow) = if rtl { (right, left) } else { (left, right) };
        let clicks = Rc::new(RefCell::new(0));
        let seen = clicks.clone();
        d.on(owner, EventKind::Click, move |_, _| *seen.borrow_mut() += 1);
        d.pointer_moved(primary, Modifiers::default(), 0);
        d.pointer_down(primary, MouseButton::Left, Modifiers::default());
        d.pointer_up(primary, MouseButton::Left, Modifiers::default());
        assert_eq!(*clicks.borrow(), 1);
        assert!(d.popup().is_none());
        d.pointer_down(primary, MouseButton::Left, Modifiers::default());
        d.pointer_up(arrow, MouseButton::Left, Modifiers::default());
        assert_eq!(*clicks.borrow(), 1);
        assert!(d.popup().is_none());
        d.pointer_moved(arrow, Modifiers::default(), 0);
        d.pointer_down(arrow, MouseButton::Left, Modifiers::default());
        d.pointer_up(arrow, MouseButton::Left, Modifiers::default());
        assert!(d.popup().is_some());
        assert_eq!(*clicks.borrow(), 1);
        let root = d.popup().unwrap().1;
        d.pump(&mut CrudeText);
        d.close_popup(root);
    }
}

#[test]
fn keyboard_items_skip_disabled_wrap_and_tab_exits_after_the_owner() {
    let mut d = sample();
    let (owner, _, _) = open(&mut d);
    let a = d.query("#a").unwrap();
    let z = d.query("#z").unwrap();
    assert_eq!(d.focused(), Some(a));
    for (key, code, expected) in [
        (NamedKey::ArrowDown, Code::ArrowDown, z),
        (NamedKey::ArrowDown, Code::ArrowDown, a),
        (NamedKey::ArrowUp, Code::ArrowUp, z),
        (NamedKey::Home, Code::Home, a),
        (NamedKey::End, Code::End, z),
    ] {
        d.key_down(key, code, Modifiers::default(), false);
        assert_eq!(d.focused(), Some(expected));
    }
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert!(d.popup().is_none());
    assert_ne!(d.focused(), Some(owner));
    assert_eq!(d.focused(), d.query("#next"));
}

#[test]
fn failed_creation_and_root_removal_clear_state_and_capture() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    assert!(d.open_popup(owner));
    let (_, root, serial) = d.popup().unwrap();
    d.popup_failed(root, serial);
    assert!(d.popup().is_none());
    assert!(!d.dom().has_state(owner, StateKind::OwnsPopup));
    let (_, root, _) = open(&mut d);
    let item = d.query("#a").unwrap();
    d.set_pointer_capture(item);
    d.remove(root);
    d.pump(&mut CrudeText);
    assert!(d.popup().is_none());
    assert!(d.pointer_capture_element().is_none());
    assert_eq!(
        d.focused(),
        Some(owner),
        "removing the root must restore its surviving owner"
    );
}

#[cfg(feature = "textarea")]
#[test]
fn composition_keys_do_not_edit_commit_or_close_the_popup() {
    use crate::{Composition, CompositionData};
    let mut d = page(
        "<button id=b type=split menu=m>Edit</button><div id=m popup><textarea id=edit autofocus>before</textarea></div>",
    );
    let (_, root, _) = open(&mut d);
    let editor = d.query("#edit").unwrap();
    let value = |d: &mut Document| match d.invoke(editor, "value", &[]) {
        Some(Ok(rwg_value::Value::String(s))) => s.to_string(),
        other => panic!("textarea value: {other:?}"),
    };
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "candidate".into(),
        caret: 9,
        target: None,
    }));
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert_eq!(d.popup().unwrap().1, root);
    assert_eq!(value(&mut d), "before");
    d.text_input("committed");
    d.composition(Composition::End);
    d.pump(&mut CrudeText);
    assert!(value(&mut d).contains("committed"));
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert!(d.popup().is_none());
}

#[test]
fn placement_mirrors_flips_and_stays_in_the_work_area() {
    use rwg_geom::Rect;
    let work = Rect::new(100.0, 100.0, 800.0, 600.0);
    let anchor = Rect::new(400.0, 650.0, 100.0, 30.0);
    let ltr = popup_placement(anchor, Size::new(240.0, 200.0), work, false);
    let rtl = popup_placement(anchor, Size::new(240.0, 200.0), work, true);
    assert_eq!(ltr, Rect::new(400.0, 450.0, 240.0, 200.0));
    assert_eq!(rtl.right(), anchor.right());
    let clipped = popup_placement(
        Rect::new(850.0, 110.0, 80.0, 30.0),
        Size::new(2000.0, 2000.0),
        work,
        false,
    );
    assert_eq!(clipped.x, work.x);
    assert_eq!(clipped.w, work.w);
    assert!(clipped.y >= work.y && clipped.bottom() <= work.bottom());
}

#[cfg(feature = "script")]
#[test]
fn closest_finds_the_actual_popup_and_explicit_close_does_not_cancel_command() {
    let mut d = sample();
    d.eval_script("globalThis.savedRoot = $('#m'); globalThis.commands = []; $('#b').on('command', e => commands.push(e.detail.value)); document.on('click', '#m > li', function() { if (this.closest(':popup') !== savedRoot) throw Error('wrong root'); this.closest(':popup').closePopup(); });").unwrap();
    let (_, root, _) = open(&mut d);
    d.dispatch_event(Event::new(EventKind::Click, d.query("#label").unwrap()));
    assert!(d.popup().is_none());
    assert_eq!(
        d.eval_script("commands.join(',') === 'open' && savedRoot === $('#m')")
            .unwrap(),
        "true"
    );
    assert!(d.dom().get(root).is_some());
}

#[test]
fn an_external_popup_of_a_modal_dialog_remains_interactive() {
    let mut d = page(
        "<button id=outside type=split menu=m>Outside</button><dialog id=dialog><button id=b type=split menu=m>Inside</button></dialog><menu id=m popup><li id=command value=x>Command</li></menu>",
    );
    let dialog = d.query("#dialog").unwrap();
    d.invoke(dialog, "showModal", &[]).unwrap().unwrap();
    d.pump(&mut CrudeText);
    assert!(!d.open_popup(d.query("#outside").unwrap()));
    let (_, root, _) = open(&mut d);
    let item = d.query("#command").unwrap();
    assert!(!d.inner.borrow().is_inert(item));
    assert_eq!(d.focused(), Some(item));
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert!(d.popup().is_none());
    assert!(d.dom().get_attribute(dialog, "open").is_some());
    assert!(d.dom().get(root).is_some());
}

#[test]
fn select_and_split_popups_cannot_compete_for_input() {
    let mut d = page(
        "<button id=b type=split menu=m>Actions</button><menu id=m popup><li value=x>X</li></menu><select id=s><option>A</option><option>B</option></select>",
    );
    let select = d.query("#s").unwrap();
    open(&mut d);
    d.set_focus(Some(select), true);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert!(d.select_picker().is_some());
    assert!(d.popup().is_none());
    assert!(d.open_popup(d.query("#b").unwrap()));
    assert!(d.select_picker().is_none());
}

#[test]
fn beforepopup_mutations_are_used_by_measurement_and_owner_revalidation() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    let root = d.query("#m").unwrap();
    d.on(root, EventKind::BeforePopup, move |ctx, _| {
        assert!(!ctx.dom().has_state(root, StateKind::Popup));
        ctx.set_attribute(root, "style", "width:340px;height:120px");
    });
    assert!(d.open_popup(owner));
    let size = d.view_content_size(&mut CrudeText, root, Size::new(500.0, 350.0));
    assert!(size.w >= 340.0 && size.h >= 120.0);
    d.close_popup(root);
    d.on(root, EventKind::BeforePopup, move |ctx, _| {
        ctx.set_attribute(owner, "disabled", "")
    });
    assert!(!d.open_popup(owner));
    assert!(d.popup().is_none());
}

#[test]
fn keyboard_open_toggle_and_cancelled_key_follow_normal_dispatch() {
    let mut d = sample();
    let owner = d.query("#b").unwrap();
    d.set_focus(Some(owner), true);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert!(d.popup().is_some());
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), true);
    assert!(
        d.popup().is_some(),
        "held repeat must not toggle the popup again"
    );
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert!(d.popup().is_none());
    let cancel = d.on(owner, EventKind::KeyDown, |_, e| e.prevent_default());
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert!(
        d.popup().is_none(),
        "canceled keydown must not open a popup"
    );
    d.remove_listener(cancel);
}

#[test]
fn long_menu_keyboard_navigation_reveals_the_last_item() {
    let mut html = String::from(
        "<button id=b type=split menu=m>Many</button><menu id=m popup style='max-height:100px'>",
    );
    for n in 0..50 {
        html.push_str(&format!("<li id=i{n} value={n}>Item {n}</li>"));
    }
    html.push_str("</menu>");
    let mut d = page(&html);
    let (_, root, _) = open(&mut d);
    d.set_view_size(root, Size::new(240.0, 100.0));
    d.pump(&mut CrudeText);
    d.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
    assert_eq!(d.focused(), d.query("#i49"));
    assert!(d.scroll_offset(root).y > 0.0);
}

#[test]
fn menu_with_dialog_role_tabs_through_its_command_buttons() {
    let mut d = page(
        "<button id=b type=split menu=m>Tools</button><menu id=m popup role=dialog><input id=field autofocus><button id=apply role=menuitem value=apply>Apply</button><button id=close type=button>Close</button></menu>",
    );
    open(&mut d);
    assert_eq!(d.focused(), d.query("#field"));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), d.query("#apply"));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), d.query("#close"));
    assert!(d.popup().is_some());
}

#[test]
fn disabled_menu_items_use_the_disabled_theme_color() {
    let mut d = sample();
    open(&mut d);
    let enabled = d.query("#a").unwrap();
    let disabled = d.query("#explicit").unwrap();
    assert_ne!(
        d.computed_style(disabled).unwrap().color,
        d.computed_style(enabled).unwrap().color
    );
}

#[test]
fn autofocus_ignores_nonfocusable_content() {
    let mut d = page(
        "<button id=b type=split menu=m>Tools</button><menu id=m popup><h2 autofocus>Heading</h2><li id=action value=run>Run</li></menu>",
    );
    open(&mut d);
    assert_eq!(d.focused(), d.query("#action"));
}

#[test]
fn hiding_an_owner_does_not_restore_focus_to_a_hidden_button() {
    let mut d = sample();
    let (owner, _, _) = open(&mut d);
    d.set_attribute(owner, "style", "display:none");
    d.pump(&mut CrudeText);
    assert!(d.popup().is_none());
    assert!(d.focused().is_none());
}

#[test]
fn explicit_focus_outside_a_popup_survives_closing() {
    let mut d = sample();
    let (_, root, _) = open(&mut d);
    let next = d.query("#next").unwrap();
    d.set_focus(Some(next), true);
    d.close_popup(root);
    assert_eq!(d.focused(), Some(next));
}

#[test]
fn root_focus_can_reach_an_item_enabled_after_opening() {
    let mut d = page(
        "<button id=b type=split menu=m>Actions</button><menu id=m popup><li id=action>Action</li></menu>",
    );
    let (_, root, _) = open(&mut d);
    assert_eq!(d.focused(), Some(root));
    let item = d.query("#action").unwrap();
    d.set_attribute(item, "value", "run");
    d.pump(&mut CrudeText);
    d.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    assert_eq!(d.focused(), Some(item));
}

#[cfg(feature = "script")]
#[test]
fn popup_reparented_by_beforepopup_is_rejected_and_closed_dom_stays_connected() {
    let mut d = sample();
    d.eval_script("document.on('beforepopup', '#m', function() { $('#b').appendChild(this); });")
        .unwrap();
    assert!(!d.open_popup(d.query("#b").unwrap()));
    assert!(d.popup().is_none());
    assert!(d.views().is_empty());
}

#[test]
fn select_uses_shared_states_with_its_own_selection_controller() {
    let mut d = page("<select id=s><option>A</option><option>B</option></select>");
    let select = d.query("#s").unwrap();
    d.set_focus(Some(select), true);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    let (_, root) = d.select_picker().unwrap();
    assert!(d.dom().has_state(select, StateKind::OwnsPopup));
    assert!(d.dom().has_state(root, StateKind::Popup));
    assert!(d.popup().is_none());
}

#[cfg(feature = "a11y")]
#[test]
fn accessibility_exports_both_actions_and_preserves_native_control_identity() {
    use crate::accesskit::{Action, HasPopup, Role};
    let mut d = sample();
    let tree = d.accessibility_tree(1.0);
    let button = &tree
        .nodes
        .iter()
        .find(|(_, n)| n.html_id() == Some("b"))
        .unwrap()
        .1;
    assert_eq!(button.role(), Role::Button);
    assert_eq!(button.class_name(), Some("SplitButton"));
    assert_eq!(button.has_popup(), Some(HasPopup::Menu));
    assert!(button.supports_action(Action::Click));
    assert!(button.supports_action(Action::Expand));
    assert!(button.supports_action(Action::Collapse));
    let (_, root, _) = open(&mut d);
    let view = d.accessibility_view_tree(root, 1.0);
    let menu = &view
        .nodes
        .iter()
        .find(|(_, n)| n.html_id() == Some("m"))
        .unwrap()
        .1;
    assert_eq!(menu.role(), Role::Menu);
    let item = &view
        .nodes
        .iter()
        .find(|(_, n)| n.html_id() == Some("a"))
        .unwrap()
        .1;
    assert_eq!(item.role(), Role::MenuItem);
    let main = d.accessibility_tree(1.0);
    assert!(!main.nodes.iter().any(|(_, n)| n.html_id() == Some("m")));
}

fn nested_page() -> Document {
    page(
        "<button id=b type=split menu=panel>Settings</button><menu id=panel popup role=dialog><button id=child type=split menu=child-menu>More</button><select id=choice><option value=a>A</option><option value=b>B</option></select><input id=field value=retained></menu><menu id=child-menu popup><li id=command value=run>Run</li></menu><button id=outside type=split menu=other>Other</button><menu id=other popup><li value=x>X</li></menu>",
    )
}

#[test]
fn nested_split_retains_parent_and_escape_only_closes_child() {
    let mut d = nested_page();
    let (_, parent, parent_serial) = open(&mut d);
    assert!(d.open_popup(d.query("#child").unwrap()));
    assert!(
        d.dom().has_state(parent, StateKind::Popup),
        "keep the parent open"
    );
    let (_, child, serial) = acknowledge(&mut d);
    assert!(d.is_popup_instance(parent, parent_serial));
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    d.popup_closed(child, serial);
    assert_eq!(d.popup().map(|(_, root, _)| root), Some(parent));
    assert_eq!(d.focused(), d.query("#child"));
    assert!(d.dom().has_state(parent, StateKind::Popup));
}

#[test]
fn nested_select_choice_and_escape_keep_the_panel_open() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    let select = d.query("#choice").unwrap();
    d.set_focus(Some(select), true);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert!(
        d.dom().has_state(parent, StateKind::Popup),
        "select must not close its panel"
    );
    let (_, root) = d.select_picker().unwrap();
    d.set_view_size(root, Size::new(180.0, 100.0));
    d.pump(&mut CrudeText);
    assert!(d.pick_from_picker(1));
    assert_eq!(d.dom().get_attribute(select, "value"), Some("b"));
    assert_eq!(d.popup().map(|(_, root, _)| root), Some(parent));
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert!(d.select_picker().is_none());
    assert!(d.dom().has_state(parent, StateKind::Popup));
}

#[test]
fn nested_parent_close_cascades_to_external_child_roots_in_order() {
    let mut d = nested_page();
    let (_, parent, parent_serial) = open(&mut d);
    assert!(d.open_popup(d.query("#child").unwrap()));
    assert!(d.dom().has_state(parent, StateKind::Popup));
    let (_, child, child_serial) = acknowledge(&mut d);
    d.take_view_requests();
    assert!(d.close_popup(parent));
    assert!(d.popup().is_none());
    assert!(!d.dom().has_state(parent, StateKind::Popup));
    assert!(!d.dom().has_state(child, StateKind::Popup));
    assert_eq!(
        d.take_view_requests(),
        [
            ViewRequest::PopupClose {
                root: child,
                serial: child_serial
            },
            ViewRequest::PopupClose {
                root: parent,
                serial: parent_serial
            }
        ]
    );
    assert_eq!(d.focused(), d.query("#b"));
    assert!(d.dom().get(child).is_some(), "preserve authored DOM");
}

#[test]
fn nested_outside_press_closes_only_descendants_of_the_hit_panel() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    assert!(d.open_popup(d.query("#child").unwrap()));
    assert!(d.dom().has_state(parent, StateKind::Popup));
    acknowledge(&mut d);
    d.popup_outside(d.query("#field"));
    assert_eq!(d.popup().map(|(_, root, _)| root), Some(parent));
    d.popup_outside(None);
    assert!(d.popup().is_none());
}

#[test]
fn nested_parent_links_follow_owners_even_for_external_roots() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    let (_, child, _) = acknowledge(&mut d);
    assert_eq!(d.popup_parent(child), Some(parent));
    assert_eq!(d.popup_parent(parent), None);
    assert!(!contains(&d.dom(), parent, child));
    d.close_popup(child);
    d.request_select_popup(d.query("#choice").unwrap());
    let (_, picker) = d.select_picker().unwrap();
    assert_eq!(d.popup_parent(picker), Some(parent));
    d.close_popups();
    assert_eq!(d.popup_parent(picker), None);
    assert!(d.views().is_empty());
}

#[test]
fn nested_unrelated_opener_replaces_chain_and_releases_child_capture() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    let (_, child, _) = acknowledge(&mut d);
    d.set_pointer_capture(d.query("#command").unwrap());
    assert!(d.open_popup(d.query("#outside").unwrap()));
    let (_, other, _) = acknowledge(&mut d);
    assert_ne!(other, child);
    assert_eq!(d.popup_parent(other), None);
    assert!(!d.dom().has_state(parent, StateKind::Popup));
    assert!(d.pointer_capture_element().is_none());
    assert_eq!(d.focused(), d.query("#other > li"));
}

#[test]
fn nested_late_parent_ack_does_not_steal_child_focus() {
    let mut d = nested_page();
    let owner = d.query("#b").unwrap();
    d.interaction.keyboard_last = true;
    assert!(d.open_popup(owner));
    let (_, parent, serial) = d.popup().unwrap();
    d.set_view_size(parent, Size::new(240.0, 200.0));
    d.pump(&mut CrudeText);
    d.open_popup(d.query("#child").unwrap());
    acknowledge(&mut d);
    let focus = d.focused();
    assert!(d.popup_opened(parent, serial));
    assert_eq!(d.focused(), focus);
    d.popup_failed(parent, serial);
    assert!(d.popup().is_none());
    assert!(d.views().is_empty());
}

#[test]
fn nested_invalid_parent_cascades_without_removing_authored_child_content() {
    for invalid in ["disabled", "hidden", "inert", "remove"] {
        let mut d = nested_page();
        let (owner, parent, _) = open(&mut d);
        d.open_popup(d.query("#child").unwrap());
        let (_, child, _) = acknowledge(&mut d);
        match invalid {
            "remove" => d.remove(parent),
            "hidden" => d.set_attribute(owner, "style", "display:none"),
            attr => d.set_attribute(owner, attr, ""),
        }
        d.pump(&mut CrudeText);
        assert!(d.popup().is_none(), "{invalid}");
        assert!(d.dom().get(child).is_some(), "{invalid}");
        assert!(!d.dom().has_state(child, StateKind::Popup), "{invalid}");
    }
}

#[test]
fn nested_before_cancel_preserves_parent_and_failed_child_restores_opener() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    let child = d.query("#child-menu").unwrap();
    d.on(child, EventKind::BeforePopup, |_, e| e.prevent_default());
    assert!(!d.open_popup(d.query("#child").unwrap()));
    assert_eq!(d.popup().unwrap().1, parent);
    d.request_select_popup(d.query("#choice").unwrap());
    let (_, picker) = d.select_picker().unwrap();
    let serial = d.inner.borrow().picker.as_ref().unwrap().instance.serial;
    d.popup_failed(picker, serial);
    assert_eq!(d.popup().unwrap().1, parent);
    assert_eq!(d.focused(), d.query("#choice"));
}

#[cfg(feature = "script")]
#[test]
fn nested_sibling_replaces_only_child_and_parent_commands_cascade() {
    let mut d = nested_page();
    let (_, parent, _) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    let (_, child, _) = acknowledge(&mut d);
    d.request_select_popup(d.query("#choice").unwrap());
    assert!(!d.dom().has_state(child, StateKind::Popup));
    assert!(d.dom().has_state(parent, StateKind::Popup));
    assert!(d.select_picker().is_some());
    d.close_select_picker();
    d.eval_script("$('#panel').appendChild(document.createElement('button')); const action = $('#panel > button:last-child'); action.id='action'; action.setAttribute('role','menuitem'); action.value='apply';").unwrap();
    d.pump(&mut CrudeText);
    d.open_popup(d.query("#child").unwrap());
    acknowledge(&mut d);
    d.dispatch_event(Event::new(EventKind::Click, d.query("#action").unwrap()));
    assert!(
        d.popup().is_none(),
        "a command in the parent closes its branch"
    );
}

#[cfg(feature = "script")]
#[test]
fn nested_lifecycle_events_are_acknowledged_child_before_parent() {
    let mut d = nested_page();
    d.eval_script("globalThis.closed=[]; document.on('popupclosed','[popup]',function(){ closed.push(this.id); });").unwrap();
    let (_, parent, _) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    acknowledge(&mut d);
    d.take_view_requests();
    d.close_popup(parent);
    for req in d.take_view_requests() {
        if let ViewRequest::PopupClose { root, serial } = req {
            d.popup_closed(root, serial);
        }
    }
    assert_eq!(
        d.eval_script("closed.join(',') === 'child-menu,panel'")
            .unwrap(),
        "true"
    );
}

#[cfg(feature = "a11y")]
#[test]
fn nested_accessibility_expand_parent_is_noop_and_collapse_closes_branch() {
    use crate::accesskit::{Action, ActionRequest, TreeId};
    let mut d = nested_page();
    let (owner, parent, serial) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    let (_, child, child_serial) = acknowledge(&mut d);
    let mut req = ActionRequest {
        action: Action::Expand,
        target_tree: TreeId::ROOT,
        target_node: crate::accesskit::NodeId(rwg_dom::node_key(owner)),
        data: None,
    };
    assert!(d.accessibility_action(&req));
    assert!(d.is_popup_instance(parent, serial));
    assert!(d.is_popup_instance(child, child_serial));
    req.action = Action::Collapse;
    assert!(d.accessibility_action(&req));
    assert!(d.popup().is_none());
    assert_eq!(d.focused(), Some(owner));
}

#[test]
fn nested_child_editor_keeps_ime_keys_and_ancestor_escape_restores_focus() {
    let mut d = page(
        "<button id=b type=split menu=parent>Settings</button><menu id=parent popup role=dialog><button id=child type=split menu=child-menu>More</button><menu id=child-menu popup role=dialog><input id=edit autofocus value=before></menu></menu>",
    );
    let (_, parent, _) = open(&mut d);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    assert_ne!(
        d.popup().unwrap().1,
        parent,
        "F4 on the focused child opener opens its popup"
    );
    acknowledge(&mut d);
    assert_eq!(d.focused(), d.query("#edit"));
    d.composition(crate::Composition::Start);
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert_ne!(d.popup().unwrap().1, parent);
    d.composition(crate::Composition::End);
    d.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    assert_eq!(d.popup().unwrap().1, parent);
    assert_eq!(d.focused(), d.query("#child"));
    d.close_popups();
    assert_eq!(d.focused(), d.query("#b"));
}

#[cfg(feature = "script")]
#[test]
fn nested_beforepopup_closing_parent_aborts_split_and_select_children() {
    for id in ["child-menu", "choice"] {
        let mut d = nested_page();
        open(&mut d);
        d.eval_script(&format!(
            "$('#{id}').on('beforepopup', () => $('#panel').closePopup());"
        ))
        .unwrap();
        if id == "choice" {
            d.request_select_popup(d.query("#choice").unwrap());
        } else {
            assert!(!d.open_popup(d.query("#child").unwrap()));
        }
        assert!(d.popup().is_none());
        assert!(d.select_picker().is_none());
        assert!(d.views().is_empty());
    }
}

#[test]
fn nested_child_tab_visits_editors_in_both_directions_then_returns_to_parent() {
    let mut d = page(
        "<button id=b type=split menu=parent>Settings</button><menu id=parent popup role=dialog><button id=child type=split menu=child-menu>More</button><input id=after></menu><menu id=child-menu popup role=dialog><input id=first autofocus><input id=last></menu>",
    );
    let (_, parent, _) = open(&mut d);
    d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
    acknowledge(&mut d);
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), d.query("#last"));
    d.key_down(
        NamedKey::Tab,
        Code::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        false,
    );
    assert_eq!(d.focused(), d.query("#first"));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.popup().unwrap().1, parent);
    assert_eq!(d.focused(), d.query("#after"));
}

#[test]
fn nested_out_of_order_host_ack_waits_for_the_child_before_notifying_parent() {
    let mut d = nested_page();
    let (_, parent, parent_serial) = open(&mut d);
    d.open_popup(d.query("#child").unwrap());
    let (_, child, child_serial) = acknowledge(&mut d);
    let closed = Rc::new(RefCell::new(Vec::new()));
    for (root, name) in [(child, "child"), (parent, "parent")] {
        let closed = closed.clone();
        d.on(root, EventKind::PopupClosed, move |_, e| {
            if e.target == root {
                closed.borrow_mut().push(name);
            }
        });
    }
    d.close_popup(parent);
    d.popup_closed(parent, parent_serial);
    assert!(
        closed.borrow().is_empty(),
        "an early parent ack must wait for its child"
    );
    d.popup_closed(child, child_serial);
    assert_eq!(*closed.borrow(), ["child", "parent"]);
}

#[cfg(feature = "script")]
#[test]
fn delegated_document_click_cancels_only_command_and_closes_menu() {
    let mut d = sample();
    d.eval_script("globalThis.commands = []; document.on('click', '#m > li', function(e) { e.preventDefault(); }); $('#b').on('command', e => commands.push(e.detail.value));").unwrap();
    let (_, root, serial) = open(&mut d);
    let label = d.query("#label").unwrap();
    d.dispatch_event(Event::new(EventKind::Click, label));
    assert!(d.popup().is_none());
    assert_eq!(d.eval_script("commands.length").unwrap(), "0");
    assert_eq!(
        d.eval_script("$('#label').closest(':popup') === null && $('#m').closePopup() === false")
            .unwrap(),
        "true"
    );
    d.popup_closed(root, serial);
}
