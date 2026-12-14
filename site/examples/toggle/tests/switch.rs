use rwg::dom::{NodeId, State, StateKind};
use rwg::events::{Code, EventKind, Modifiers, MouseButton, NamedKey};
use rwg::gfx::DrawCmd;
use rwg::{Document, Point, Size};

fn settle(document: &mut Document) {
    for _ in 0..3 {
        document.pump(&mut rwg::CrudeText);
    }
}

fn page() -> Document {
    let mut document = Document::new();
    document.set_animation_time(0.0);
    document.set_viewport(Size::new(1000.0, 600.0));
    document.load_html(rwg_docs_toggle::PAGE);
    rwg_docs_toggle::install(&mut document);
    document.eval_script("onSwitchHostReady()").unwrap();
    settle(&mut document);
    document.eval_script("globalThis.notices=[]; for(const id of ['native','javascript']) { const el=document.getElementById(id); el.on('input',()=>notices.push(id+':input:'+el.state('checked'))); el.on('change',()=>notices.push(id+':change:'+el.state('checked'))); }").unwrap();
    document
}

fn node(document: &Document, id: &str) -> NodeId {
    document.query(&format!("#{id}")).unwrap()
}
fn checked(document: &Document, id: &str) -> bool {
    document
        .dom()
        .has_state(node(document, id), StateKind::Checked)
}

#[test]
fn all_implementations_initialize_from_checked_not_aria_metadata() {
    let mut document = Document::new();
    document.set_viewport(Size::new(1000.0, 600.0));
    let html = rwg_docs_toggle::PAGE
        .replace(
            "checked aria-label",
            "checked aria-checked=\"false\" aria-label",
        )
        .replace(
            "type=\"button\" aria-label",
            "type=\"button\" aria-checked=\"true\" aria-label",
        )
        .replace(
            "class=\"switch-host\" aria-label",
            "class=\"switch-host\" aria-checked=\"true\" aria-label",
        );
    document.load_html(&html);
    rwg_docs_toggle::install(&mut document);
    document.eval_script("onSwitchHostReady()").unwrap();
    settle(&mut document);
    for id in ["native", "javascript", "component"] {
        assert!(checked(&document, id), "{id} must initialize from checked");
    }
    for id in ["native-off", "javascript-off", "component-off"] {
        assert!(!checked(&document, id), "{id} must ignore aria-checked");
    }
}

#[test]
fn controller_recreation_preserves_live_state_and_component_skips_noop_render()
{
    let mut document = page();
    document.eval_script("SwitchDemo.javascript.setChecked(false, false); SwitchDemo.javascript.dispose(); document.getElementById('javascript').setAttribute('aria-checked','true'); globalThis.recreated=createSwitch(document.getElementById('javascript')); globalThis.renderCount=0; const render=Switch.prototype.render; Switch.prototype.render=function(){renderCount++; return render.call(this)}; SwitchDemo.component.setChecked(true)").unwrap();
    settle(&mut document);
    assert_eq!(
        document.eval_script("recreated.getChecked()").unwrap(),
        "false"
    );
    assert_eq!(document.eval_script("renderCount").unwrap(), "0");
    document.eval_script("SwitchDemo.component.setChecked(false, false); SwitchDemo.component.setAttribute('disabled','')").unwrap();
    settle(&mut document);
    assert!(!checked(&document, "component"));
    assert_eq!(document.eval_script("document.getElementById('component-control').getAttribute('aria-checked') === 'false' && document.getElementById('component-control').matches(':disabled')").unwrap(), "true");
    document
        .eval_script("SwitchDemo.component.removeAttribute('disabled')")
        .unwrap();
    settle(&mut document);
    assert_eq!(
        document
            .eval_script("document.getElementById('component-control').matches(':disabled')")
            .unwrap(),
        "false"
    );
}

#[test]
fn component_render_preserves_nodes_focus_and_animation_continuity() {
    let mut document = page();
    let button = node(&document, "component-control");
    let thumb_node =
        document.query("#component-control .switch-thumb").unwrap();
    let track = document.box_of(button).unwrap();
    let offset =
        |document: &Document| document.box_of(thumb_node).unwrap().x - track.x;
    assert!(
        (offset(&document) - 28.0).abs() < 0.1,
        "initial On must not animate"
    );
    document.set_focus(Some(button), true);
    document
        .eval_script("SwitchDemo.component.setChecked(false, false)")
        .unwrap();
    settle(&mut document);
    assert_eq!(node(&document, "component-control"), button);
    assert_eq!(
        document.query("#component-control .switch-thumb"),
        Some(thumb_node)
    );
    assert_eq!(document.focused(), Some(button));
    assert!(document.dom().has_state(button, StateKind::FocusVisible));
    document.set_animation_time(80.0);
    settle(&mut document);
    let halfway = offset(&document);
    assert!(halfway > 4.0 && halfway < 28.0);
    document
        .eval_script("SwitchDemo.component.setChecked(true, false)")
        .unwrap();
    settle(&mut document);
    assert!(
        (offset(&document) - halfway).abs() < 0.1,
        "re-render must not restart or jump the transition"
    );
    assert_eq!(document.focused(), Some(button));
    document.set_animation_time(300.0);
    settle(&mut document);
    assert!((offset(&document) - 28.0).abs() < 0.1);
}

#[test]
fn component_mounts_handles_input_and_exposes_live_api() {
    let mut document = page();
    assert_eq!(
        document
            .eval_script("SwitchDemo.component instanceof Switch")
            .unwrap(),
        "true"
    );
    assert!(checked(&document, "component"));
    assert!(!checked(&document, "component-off"));
    assert!(
        !checked(&document, "component-control"),
        "the host alone owns checked state"
    );
    document.eval_script("globalThis.componentEvents=[]; SwitchDemo.component.on('input',()=>componentEvents.push('input')); SwitchDemo.component.on('change',()=>componentEvents.push('change'))").unwrap();
    click(&mut document, "component-control");
    assert!(!checked(&document, "component"));
    assert_eq!(
        document
            .eval_script("componentEvents.join(',') === 'input,change'")
            .unwrap(),
        "true"
    );
    let target = node(&document, "component-control");
    document.set_focus(Some(target), true);
    document.key_down(' ', Code::Space, Modifiers::default(), false);
    document.key_down(' ', Code::Space, Modifiers::default(), true);
    assert!(!checked(&document, "component"));
    document.key_up(' ', Code::Space, Modifiers::default());
    settle(&mut document);
    assert!(checked(&document, "component"));
    document.key_down(' ', Code::Space, Modifiers::default(), false);
    assert!(checked(&document, "component"));
    assert!(
        document.dom().has_state(
            node(&document, "component"),
            State::custom("key-pressed")
        )
    );
    assert!(
        !document
            .dom()
            .has_state(target, State::custom("key-pressed"))
    );
    document.set_focus(None, false);
    settle(&mut document);
    assert!(
        !document.dom().has_state(
            node(&document, "component"),
            State::custom("key-pressed")
        )
    );
    document.set_focus(Some(target), true);
    document.key_up(' ', Code::Space, Modifiers::default());
    settle(&mut document);
    assert!(checked(&document, "component"));
    document
        .eval_script("SwitchDemo.component.setDisabled(true)")
        .unwrap();
    settle(&mut document);
    click(&mut document, "component-control");
    assert!(checked(&document, "component"));
    document
        .eval_script("SwitchDemo.component.setChecked(false, false)")
        .unwrap();
    settle(&mut document);
    assert!(!checked(&document, "component"));
    assert_eq!(document.eval_script("componentEvents.length").unwrap(), "4");
    document.eval_script("SwitchDemo.component.setDisabled(false); SwitchDemo.component.removeAttribute('checked')").unwrap();
    settle(&mut document);
    document
        .eval_script("SwitchDemo.component.setAttribute('checked','')")
        .unwrap();
    settle(&mut document);
    assert!(checked(&document, "component"));
}
fn click(document: &mut Document, id: &str) {
    let rect = document.box_of(node(document, id)).unwrap();
    let point = Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    document.pointer_down(point, MouseButton::Left, Modifiers::default());
    document.pointer_up(point, MouseButton::Left, Modifiers::default());
    settle(document);
}

#[test]
fn both_mount_without_events_or_initial_slide_and_expose_the_same_state() {
    let mut document = page();
    for id in [
        "native",
        "javascript",
        "native-disabled",
        "javascript-disabled",
    ] {
        assert!(checked(&document, id));
        assert_eq!(
            document.dom().get_attribute(node(&document, id), "role"),
            Some("switch")
        );
        assert_eq!(
            document
                .dom()
                .get_attribute(node(&document, id), "aria-checked"),
            Some("true")
        );
    }
    for id in ["native-off", "javascript-off"] {
        assert!(!checked(&document, id));
    }
    assert_eq!(document.eval_script("notices.length").unwrap(), "0");
    assert_eq!(
        document
            .eval_script("SwitchDemo.native.getChecked() === SwitchDemo.javascript.getChecked()")
            .unwrap(),
        "true"
    );
    let native_thumb = thumb(&document, "native");
    let js = document
        .box_of(document.query("#javascript .switch-thumb").unwrap())
        .unwrap();
    let native_box = document.box_of(node(&document, "native")).unwrap();
    let js_box = document.box_of(node(&document, "javascript")).unwrap();
    assert!((native_thumb.x - native_box.x - 28.0).abs() < 0.1);
    assert!((native_thumb.x - native_box.x - (js.x - js_box.x)).abs() < 0.1);
}

#[test]
fn pointer_and_label_activate_once_and_notify_after_state_changes() {
    let mut document = page();
    click(&mut document, "native");
    click(&mut document, "javascript");
    assert!(!checked(&document, "native") && !checked(&document, "javascript"));
    assert_eq!(
        document.eval_script("notices").unwrap(),
        "[\"native:input:false\",\"native:change:false\",\"javascript:input:false\",\"javascript:change:false\"]"
    );
    for id in ["native", "javascript"] {
        let label = document.query(&format!("label[for={id}]")).unwrap();
        document.dispatch_dom_event(label, EventKind::Click);
        settle(&mut document);
        assert!(checked(&document, id));
    }
    assert_eq!(document.eval_script("notices.length").unwrap(), "8");
}

#[test]
fn keyboard_release_repeat_escape_blur_and_deactivation_match() {
    for id in ["native", "javascript"] {
        let mut document = page();
        let target = node(&document, id);
        document.set_focus(Some(target), true);
        assert!(document.dom().has_state(target, StateKind::FocusVisible));
        document.key_down(' ', Code::Space, Modifiers::default(), false);
        document.key_down(' ', Code::Space, Modifiers::default(), true);
        assert!(checked(&document, id));
        assert!(
            document
                .dom()
                .has_state(target, State::custom("key-pressed"))
        );
        document.key_up(' ', Code::Space, Modifiers::default());
        settle(&mut document);
        assert!(!checked(&document, id));
        assert_eq!(document.eval_script("notices.length").unwrap(), "2");
        document.key_down(
            NamedKey::ArrowRight,
            Code::ArrowRight,
            Modifiers::default(),
            false,
        );
        document.key_down(
            NamedKey::ArrowRight,
            Code::ArrowRight,
            Modifiers::default(),
            true,
        );
        settle(&mut document);
        assert!(checked(&document, id));
        assert_eq!(document.eval_script("notices.length").unwrap(), "4");
        document.key_down(
            NamedKey::Enter,
            Code::Enter,
            Modifiers::default(),
            false,
        );
        document.key_up(NamedKey::Enter, Code::Enter, Modifiers::default());
        assert!(checked(&document, id));
        document.key_down(' ', Code::Space, Modifiers::default(), false);
        document.key_down(
            NamedKey::Escape,
            Code::Escape,
            Modifiers::default(),
            false,
        );
        document.key_up(' ', Code::Space, Modifiers::default());
        assert!(checked(&document, id));
        document.key_down(' ', Code::Space, Modifiers::default(), false);
        document.set_focus(None, false);
        document.set_focus(Some(target), true);
        document.key_up(' ', Code::Space, Modifiers::default());
        assert!(checked(&document, id));
        document.key_down(' ', Code::Space, Modifiers::default(), false);
        document.set_window_active(false);
        document.key_up(' ', Code::Space, Modifiers::default());
        assert!(checked(&document, id));
    }
}

#[test]
fn disabled_user_input_is_inert_but_programmatic_changes_and_silent_updates_work()
 {
    let mut document = page();
    for id in ["native-disabled", "javascript-disabled"] {
        click(&mut document, id);
        assert!(checked(&document, id));
    }
    document
        .eval_script("SwitchDemo.native.setDisabled(true); SwitchDemo.javascript.setDisabled(true)")
        .unwrap();
    for id in ["native", "javascript"] {
        document.dispatch_dom_event(node(&document, id), EventKind::Click);
    }
    settle(&mut document);
    assert!(checked(&document, "native") && checked(&document, "javascript"));
    document.eval_script("SwitchDemo.native.setChecked(false, false); SwitchDemo.javascript.setChecked(false, false)").unwrap();
    settle(&mut document);
    assert!(!checked(&document, "native") && !checked(&document, "javascript"));
    assert_eq!(document.eval_script("notices.length").unwrap(), "0");
    document
        .eval_script("SwitchDemo.native.setChecked(true); SwitchDemo.javascript.setChecked(true)")
        .unwrap();
    settle(&mut document);
    assert_eq!(document.eval_script("notices.length").unwrap(), "4");
    document
        .eval_script("SwitchDemo.native.setChecked(true); SwitchDemo.javascript.setChecked(true)")
        .unwrap();
    settle(&mut document);
    assert_eq!(document.eval_script("notices.length").unwrap(), "4");

    // A disabled ancestor must be honored even without changing each button.
    document.eval_script("SwitchDemo.native.setDisabled(false); SwitchDemo.javascript.setDisabled(false); globalThis.disabledGroup=document.createElement('fieldset'); disabledGroup.setAttribute('disabled',''); document.body.appendChild(disabledGroup); disabledGroup.appendChild(document.getElementById('native')); disabledGroup.appendChild(document.getElementById('javascript'));").unwrap();
    settle(&mut document);
    assert_eq!(document.eval_script("document.getElementById('native').matches(':disabled') && document.getElementById('javascript').matches(':disabled')").unwrap(), "true");
    for id in ["native", "javascript"] {
        document.dispatch_dom_event(node(&document, id), EventKind::Click);
        assert!(checked(&document, id));
    }
    settle(&mut document);
    assert_eq!(document.eval_script("notices.length").unwrap(), "4");
}

fn thumb(document: &Document, id: &str) -> rwg::Rect {
    let rect = document.box_of(node(document, id)).unwrap();
    document
        .display_list()
        .cmds()
        .iter()
        .find_map(|command| match command {
            DrawCmd::FillRoundRect { rect: r, .. }
                if (r.w - 18.0).abs() < 0.1
                    && (r.h - 18.0).abs() < 0.1
                    && r.x >= rect.x
                    && r.x < rect.x + rect.w
                    && r.y >= rect.y
                    && r.y < rect.y + rect.h =>
            {
                Some(*r)
            }
            _ => None,
        })
        .expect("native thumb draw command")
}

#[test]
fn animation_geometry_matches_midflight_reversal_and_reduced_motion() {
    let mut document = page();
    document
        .eval_script("SwitchDemo.native.setChecked(false); SwitchDemo.javascript.setChecked(false)")
        .unwrap();
    settle(&mut document);
    document.set_animation_time(80.0);
    settle(&mut document);
    let n = thumb(&document, "native");
    let native_box = document.box_of(node(&document, "native")).unwrap();
    let js_box = document.box_of(node(&document, "javascript")).unwrap();
    let js_thumb = document
        .box_of(document.query("#javascript .switch-thumb").unwrap())
        .unwrap();
    let offset = n.x - native_box.x;
    assert!(
        offset > 4.0 && offset < 28.0,
        "intermediate offset: {offset}"
    );
    assert!((offset - (js_thumb.x - js_box.x)).abs() < 0.1);
    document
        .eval_script("SwitchDemo.native.setChecked(true); SwitchDemo.javascript.setChecked(true)")
        .unwrap();
    settle(&mut document);
    assert!(
        (thumb(&document, "native").x - n.x).abs() < 0.1,
        "reversal should not jump"
    );
    document.set_animation_time(300.0);
    settle(&mut document);
    assert!((thumb(&document, "native").x - native_box.x - 28.0).abs() < 0.1);
    document.set_reduced_motion(true);
    document
        .eval_script("SwitchDemo.native.setChecked(false); SwitchDemo.javascript.setChecked(false)")
        .unwrap();
    settle(&mut document);
    assert!((thumb(&document, "native").x - native_box.x - 4.0).abs() < 0.1);
}

#[test]
fn javascript_dispose_removes_its_input_handlers() {
    let mut document = page();
    document
        .eval_script(
            "SwitchDemo.javascript.dispose(); SwitchDemo.javascript.dispose()",
        )
        .unwrap();
    click(&mut document, "javascript");
    assert!(checked(&document, "javascript"));
}

#[test]
fn release_outside_and_disabling_during_space_cancel_both_controls() {
    for (id, api) in [("native", "native"), ("javascript", "javascript")] {
        let mut document = page();
        let target = node(&document, id);
        let rect = document.box_of(target).unwrap();
        document.pointer_down(
            Point::new(rect.x + 10.0, rect.y + 10.0),
            MouseButton::Left,
            Modifiers::default(),
        );
        document.pointer_up(
            Point::new(980.0, 580.0),
            MouseButton::Left,
            Modifiers::default(),
        );
        settle(&mut document);
        assert!(checked(&document, id));
        document.set_focus(Some(target), true);
        document.key_down(' ', Code::Space, Modifiers::default(), false);
        document
            .eval_script(&format!("SwitchDemo.{api}.setDisabled(true)"))
            .unwrap();
        document.key_up(' ', Code::Space, Modifiers::default());
        settle(&mut document);
        assert!(checked(&document, id));
        assert!(
            !document
                .dom()
                .has_state(target, State::custom("key-pressed"))
        );
        assert_eq!(document.eval_script("notices.length").unwrap(), "0");
    }
}

#[test]
fn tab_order_skips_disabled_and_native_reattachment_preserves_live_state() {
    let mut document = page();
    document.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(document.focused(), Some(node(&document, "native")));
    document.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(document.focused(), Some(node(&document, "native-off")));
    document.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(document.focused(), Some(node(&document, "javascript")));
    document
        .eval_script("SwitchDemo.native.setChecked(false, false); document.getElementById('native').setAttribute('aria-checked','true')")
        .unwrap();
    settle(&mut document);
    document.add_author_css("#native {behavior:none}");
    settle(&mut document);
    document.add_author_css("#native {behavior:toggle-switch}");
    settle(&mut document);
    assert!(!checked(&document, "native"));
}
