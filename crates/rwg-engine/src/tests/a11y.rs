//! Engine tests: the accessibility tree and its actions (ADR-0201).

use super::*;
use accesskit::{
    Action, ActionRequest, Live, Node, NodeId as AkId, Role, Toggled, TreeId, TreeUpdate,
};

fn a11y_doc(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(html);
    doc.pump(&mut m());
    doc
}

fn ak(doc: &Document, sel: &str) -> AkId {
    use slotmap::Key;
    AkId(doc.query(sel).unwrap().data().as_ffi())
}

fn node(tree: &TreeUpdate, id: AkId) -> &Node {
    &tree
        .nodes
        .iter()
        .find(|(n, _)| *n == id)
        .expect("in the tree")
        .1
}

fn in_tree(tree: &TreeUpdate, id: AkId) -> bool {
    tree.nodes.iter().any(|(n, _)| *n == id)
}

fn request(action: Action, target: AkId) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: None,
    }
}

/// The document is a window named by its title; its boxes are in DIPs,
/// scaled into client pixels by the root's transform; every node but the
/// root is some node's child.
#[test]
fn the_tree_is_a_window_of_the_document() {
    let doc = a11y_doc("<title>Orbit</title><p>Hello</p>");
    let tree = doc.accessibility_tree(1.5);
    let info = tree.tree.as_ref().unwrap();
    let root = node(&tree, info.root);
    assert_eq!(root.role(), Role::Window);
    assert_eq!(root.label(), Some("Orbit"));
    assert_eq!(root.transform().map(|t| t.as_coeffs()[0]), Some(1.5));
    assert_eq!(tree.focus, info.root);
    for (id, _) in &tree.nodes {
        let parents = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.children().contains(id))
            .count();
        assert_eq!(parents, usize::from(*id != info.root), "{id:?}");
    }
    let p = node(&tree, ak(&doc, "p"));
    assert_eq!(p.role(), Role::Paragraph);
    let text = node(&tree, p.children()[0]);
    assert_eq!((text.role(), text.value()), (Role::Label, Some("Hello")));
    let b = p.bounds().unwrap();
    let r = doc.box_of(doc.query("p").unwrap()).unwrap();
    assert_eq!(
        (b.x0, b.y0, b.width()),
        (f64::from(r.x), f64::from(r.y), f64::from(r.w))
    );
}

/// A sentence with plain inline markup in it is one text node, read as one
/// (Narrator read `<code>value</code>` and a lone "," apart); a link, or a
/// span a page names by `id` or `lang`, is a node of its own between runs.
#[test]
fn a_sentence_with_inline_markup_is_one_text() {
    let doc = a11y_doc(
        "<p id=p>live <code>value</code>, <b>per <i>key</i></b> stroke \
         <a href=#x>link</a> after <span id=n>7</span> \
         <span lang=fr>oui</span> end</p>",
    );
    let tree = doc.accessibility_tree(1.0);
    let kids: Vec<(Role, Option<&str>)> = node(&tree, ak(&doc, "#p"))
        .children()
        .iter()
        .map(|&c| {
            let n = node(&tree, c);
            (n.role(), n.value().or(n.label()))
        })
        .collect();
    assert_eq!(
        kids,
        [
            (Role::Label, Some("live value, per key stroke")),
            (Role::Link, Some("link")),
            (Role::Label, Some("after")),
            (Role::GenericContainer, None),
            (Role::GenericContainer, None),
            (Role::Label, Some("end")),
        ]
    );
}

/// Controls take their role from their tag and type, their name from
/// their content, their `<label>`s, `alt`, `aria-label` or
/// `aria-labelledby`, and their states from the element's.
#[test]
fn controls_have_roles_names_and_states() {
    let doc = a11y_doc(
        "<button id=b>Save <img alt=now></button>\
         <label><input id=c type=checkbox checked> Open when ready</label>\
         <button id=bc type=checkbox indeterminate>Mixed</button>\
         <label for=n>Name</label><input id=n value=Orbit placeholder=Required>\
         <input id=p type=password value=secret>\
         <input id=s type=submit>\
         <select id=t><option value=d>Desktop app</option><option value=w>Tool window</option></select>\
         <h2 id=h>Settings</h2>\
         <a id=a href=https://example.com>Docs</a>\
         <img id=i alt=Logo><img id=deco alt=''>\
         <span id=sp>Count</span><div id=lb role=button aria-labelledby=sp></div>\
         <button id=al aria-label=Close>x</button>\
         <button id=d disabled>Off</button>         <button id=sw role=switch aria-checked=true aria-label=Sync></button>         <div id=ad role=button aria-disabled=true aria-expanded=false>More</div>",
    );
    let tree = doc.accessibility_tree(1.0);
    let n = |sel| node(&tree, ak(&doc, sel));
    assert_eq!(
        (n("#b").role(), n("#b").label()),
        (Role::Button, Some("Save now"))
    );
    assert!(
        n("#b").children().is_empty(),
        "a button's content is its name"
    );
    assert_eq!(
        (n("#c").role(), n("#c").label()),
        (Role::CheckBox, Some("Open when ready"))
    );
    assert_eq!(n("#c").toggled(), Some(Toggled::True));
    assert_eq!(n("#bc").toggled(), Some(Toggled::Mixed));
    assert_eq!(
        (n("#n").role(), n("#n").label()),
        (Role::TextInput, Some("Name"))
    );
    assert_eq!(
        (n("#n").value(), n("#n").placeholder()),
        (Some("Orbit"), Some("Required"))
    );
    assert_eq!(
        (n("#p").role(), n("#p").value()),
        (Role::PasswordInput, None)
    );
    assert_eq!(
        (n("#s").role(), n("#s").label()),
        (Role::Button, Some("Submit"))
    );
    assert_eq!(
        (n("#t").role(), n("#t").value()),
        (Role::ComboBox, Some("Desktop app"))
    );
    assert_eq!((n("#h").role(), n("#h").level()), (Role::Heading, Some(1)));
    assert_eq!(
        (n("#a").role(), n("#a").url()),
        (Role::Link, Some("https://example.com"))
    );
    assert_eq!(
        (n("#i").role(), n("#i").label()),
        (Role::Image, Some("Logo"))
    );
    assert_eq!(n("#deco").role(), Role::GenericContainer);
    assert_eq!(
        (n("#lb").role(), n("#lb").label()),
        (Role::Button, Some("Count"))
    );
    assert_eq!(n("#al").label(), Some("Close"));
    assert!(n("#d").is_disabled());
    assert!(!n("#d").supports_action(Action::Click));
    assert!(n("#b").supports_action(Action::Click) && n("#b").supports_action(Action::Focus));
    // ARIA states: what a component's inner control reports for its host
    assert_eq!(
        (n("#sw").role(), n("#sw").label()),
        (Role::Switch, Some("Sync"))
    );
    assert_eq!(n("#sw").toggled(), Some(Toggled::True));
    assert!(n("#ad").is_disabled());
    assert_eq!(n("#ad").is_expanded(), Some(false));
}

/// What isn't rendered isn't in the tree: `display: none`, `aria-hidden`
/// and an inert subtree; a `visibility: hidden` element keeps only its
/// shown children.
#[test]
fn hidden_and_inert_content_is_left_out() {
    let doc = a11y_doc(
        "<p id=none style='display:none'>x</p>\
         <p id=aria aria-hidden=true>x</p><div id=inert inert><button id=ib>x</button></div>\
         <div id=v style='visibility:hidden'>hidden <span id=back style='visibility:visible'>shown</span></div>",
    );
    let tree = doc.accessibility_tree(1.0);
    for sel in ["#none", "#aria", "#inert", "#ib"] {
        assert!(!in_tree(&tree, ak(&doc, sel)), "{sel}");
    }
    let v = node(&tree, ak(&doc, "#v"));
    assert_eq!(v.role(), Role::GenericContainer);
    assert_eq!(v.children(), [ak(&doc, "#back")], "only the shown text");
}

/// The focused element is the tree's focus; an assistive technology's
/// Focus, Click and Blur act on the element, and a disabled one isn't
/// clicked.
#[test]
fn actions_focus_and_click_the_element() {
    let mut doc = a11y_doc(
        "<button id=b>Go</button><input id=c type=checkbox>\
         <button id=d disabled>Off</button><div id=w><p id=out></p></div>",
    );
    let b = doc.query("#b").unwrap();
    let hits = Rc::new(Cell::new(0));
    let h = hits.clone();
    doc.on(b, EventKind::Click, move |_, _| h.set(h.get() + 1));

    assert!(doc.accessibility_action(&request(Action::Focus, ak(&doc, "#b"))));
    assert_eq!(doc.focused(), Some(b));
    doc.pump(&mut m());
    assert_eq!(doc.accessibility_tree(1.0).focus, ak(&doc, "#b"));

    doc.accessibility_action(&request(Action::Click, ak(&doc, "#b")));
    assert_eq!(hits.get(), 1);
    doc.accessibility_action(&request(Action::Click, ak(&doc, "#c")));
    doc.pump(&mut m());
    let c = doc.query("#c").unwrap();
    assert!(
        doc.dom().has_state(c, StateKind::Checked),
        "a click toggles"
    );
    assert_eq!(
        node(&doc.accessibility_tree(1.0), ak(&doc, "#c")).toggled(),
        Some(Toggled::True)
    );

    assert!(!doc.accessibility_action(&request(Action::Click, ak(&doc, "#d"))));
    doc.accessibility_action(&request(Action::Blur, ak(&doc, "#b")));
    assert_eq!(doc.focused(), None);

    // a node that's gone is ignored
    let gone = ak(&doc, "#out");
    doc.set_inner_html(doc.query("#w").unwrap(), "");
    assert!(!doc.accessibility_action(&request(Action::Click, gone)));
}

fn request_with(action: Action, target: AkId, data: accesskit::ActionData) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: Some(data),
    }
}

/// ADR-0207: a `<select>`'s options are list items, the chosen one
/// selected; clicking one picks it (`change` fires); Expand opens the list
/// as a click does.
#[test]
fn select_options_are_items_a_reader_can_pick() {
    let mut doc = a11y_doc(
        "<select id=s><option value=a>Alpha</option><option value=b selected>Beta</option></select>",
    );
    let s = doc.query("#s").unwrap();
    let changes = Rc::new(Cell::new(0));
    let c = changes.clone();
    doc.on(s, EventKind::Change, move |_, _| c.set(c.get() + 1));
    let tree = doc.accessibility_tree(1.0);
    let sel = node(&tree, ak(&doc, "#s"));
    assert_eq!(sel.children().len(), 2);
    let items: Vec<(Option<&str>, Option<bool>)> = sel
        .children()
        .iter()
        .map(|&i| (node(&tree, i).label(), node(&tree, i).is_selected()))
        .collect();
    assert_eq!(
        items,
        [(Some("Alpha"), Some(false)), (Some("Beta"), Some(true))]
    );
    assert!(sel.supports_action(Action::Expand));

    let alpha = sel.children()[0];
    assert!(doc.accessibility_action(&request(Action::Click, alpha)));
    assert_eq!(doc.dom().get_attribute(s, "value"), Some("a"));
    assert_eq!(changes.get(), 1);

    doc.accessibility_action(&request(Action::Expand, ak(&doc, "#s")));
    assert!(doc.take_pending_select_popup().is_some(), "the list opens");
}

#[test]
fn grouped_select_accessibility_names_states_and_actions_use_source_options() {
    let mut doc = a11y_doc(
        "<select id=s><option id=a value=a label=Alpha>A</option><optgroup id=g label=Formats><option id=b label=Markdown selected>md</option></optgroup><optgroup id=off label=Unavailable disabled><option id=c value=c>C</option></optgroup></select>",
    );
    let tree = doc.accessibility_tree(1.0);
    let group = node(&tree, ak(&doc, "#g"));
    assert_eq!(group.role(), Role::Group);
    assert_eq!(group.label(), Some("Formats"));
    assert_eq!(group.children(), [ak(&doc, "#b")]);
    let option = node(&tree, ak(&doc, "#b"));
    assert_eq!(option.label(), Some("Markdown"));
    assert_eq!(option.is_selected(), Some(true));
    assert!(node(&tree, ak(&doc, "#c")).is_disabled());
    assert!(node(&tree, ak(&doc, "#off")).is_disabled());
    assert!(!doc.accessibility_action(&request(Action::Click, ak(&doc, "#c"))));
    assert!(doc.accessibility_action(&request(Action::Click, ak(&doc, "#a"))));
    assert_eq!(
        doc.dom().get_attribute(doc.query("#s").unwrap(), "value"),
        Some("a")
    );
    doc.set_window_views(true);
    doc.accessibility_action(&request(Action::Expand, ak(&doc, "#s")));
    let (_, root) = doc.select_picker().unwrap();
    doc.set_view_size(root, Size::new(200.0, 240.0));
    doc.pump(&mut m());
    let view = doc.accessibility_view_tree(root, 1.0);
    let group = view
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Group && n.label() == Some("Formats"))
        .unwrap()
        .1
        .clone();
    let item = node(&view, group.children()[0]);
    assert_eq!(item.label(), Some("Markdown"));
    assert_eq!(item.role(), Role::ListBoxOption);
    assert!(
        view.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::ListBoxOption
                && n.label() == Some("C")
                && n.is_disabled())
    );
    // An original source ID remains actionable while the generated view exists.
    doc.accessibility_action(&request(Action::Click, ak(&doc, "#b")));
    assert!(doc.select_picker().is_none());
    assert_eq!(
        doc.dom().get_attribute(doc.query("#s").unwrap(), "value"),
        Some("md")
    );
}

/// ADR-0207: SetValue types into a field (`input` and `change` fire); a
/// read-only field offers no SetValue and refuses it.
#[test]
fn set_value_types_into_a_field() {
    let mut doc = a11y_doc("<input id=f value=old><input id=r readonly value=x>");
    let f = doc.query("#f").unwrap();
    let inputs = Rc::new(Cell::new(0));
    let c = inputs.clone();
    doc.on(f, EventKind::Input, move |_, _| c.set(c.get() + 1));
    let tree = doc.accessibility_tree(1.0);
    assert!(node(&tree, ak(&doc, "#f")).supports_action(Action::SetValue));
    assert!(!node(&tree, ak(&doc, "#r")).supports_action(Action::SetValue));
    let v = accesskit::ActionData::Value("new".into());
    assert!(doc.accessibility_action(&request_with(Action::SetValue, ak(&doc, "#f"), v.clone())));
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("new"));
    assert_eq!(inputs.get(), 1);
    assert!(!doc.accessibility_action(&request_with(Action::SetValue, ak(&doc, "#r"), v)));
    doc.pump(&mut m());
    assert_eq!(
        node(&doc.accessibility_tree(1.0), ak(&doc, "#f")).value(),
        Some("new")
    );
}

/// The same for a `<textarea>`, whose text lives in its behavior.
#[cfg(feature = "textarea")]
#[test]
fn set_value_types_into_a_textarea() {
    let mut doc = a11y_doc("<textarea id=t>old</textarea>");
    let v = accesskit::ActionData::Value("two\nlines".into());
    assert!(doc.accessibility_action(&request_with(Action::SetValue, ak(&doc, "#t"), v)));
    doc.pump(&mut m());
    assert_eq!(
        node(&doc.accessibility_tree(1.0), ak(&doc, "#t")).value(),
        Some("two\nlines")
    );
}

/// A native control describes itself (`Behavior::describe`): a switch,
/// on, with its own name.
#[test]
fn a_native_control_describes_itself() {
    struct Switch;
    impl crate::Behavior for Switch {
        fn describe(&self, _: NodeId) -> Option<crate::Describe> {
            Some(crate::Describe {
                role: Some("switch"),
                label: Some("Wi-Fi".into()),
                checked: Some(true),
                ..Default::default()
            })
        }
    }
    let mut doc = Document::new();
    doc.register_behavior("sw", |_| Switch);
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html("<div id=s style='behavior: sw; width: 40px; height: 20px'></div>");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let s = node(&tree, ak(&doc, "#s"));
    assert_eq!((s.role(), s.label()), (Role::Switch, Some("Wi-Fi")));
    assert_eq!(s.toggled(), Some(Toggled::True));
}

/// ARIA ranges: a slider's value, min and max; Increment presses its up
/// arrow, which the page handles.
#[test]
fn an_aria_slider_steps() {
    let mut doc = a11y_doc(
        "<div id=v role=slider tabindex=0 aria-valuenow=3 aria-valuemin=0 aria-valuemax=10 \
         aria-valuetext='3 of 10'>x</div>",
    );
    let v = doc.query("#v").unwrap();
    let keys = Rc::new(std::cell::RefCell::new(Vec::new()));
    let k = keys.clone();
    doc.on(v, EventKind::KeyDown, move |_, e| {
        if let Some(kd) = e.key() {
            k.borrow_mut().push(kd.key.as_str().to_string());
        }
    });
    let tree = doc.accessibility_tree(1.0);
    let s = node(&tree, ak(&doc, "#v"));
    assert_eq!(
        (
            s.numeric_value(),
            s.min_numeric_value(),
            s.max_numeric_value()
        ),
        (Some(3.0), Some(0.0), Some(10.0))
    );
    assert_eq!(s.value(), Some("3 of 10"));
    doc.accessibility_action(&request(Action::Increment, ak(&doc, "#v")));
    doc.accessibility_action(&request(Action::Decrement, ak(&doc, "#v")));
    assert_eq!(*keys.borrow(), ["ArrowUp", "ArrowDown"]);
}

/// ADR-0208: the id is the AutomationId; `lang` is inherited (`lang=""`
/// = unknown); the access key, and `aria-keyshortcuts` as the page writes
/// it (ADR-0226); a description from `aria-describedby` or a `title` that
/// isn't the name.
#[test]
fn ids_languages_and_descriptions() {
    let mut doc = a11y_doc(
        "<div lang=he><button id=b accesskey=s aria-keyshortcuts='Control+S' \
         title='Saves it'>Save</button>\
         <p lang=''><button id=u>?</button></p></div>\
         <input id=f aria-describedby=h><span id=h>Your full name</span>\
         <button id=t title=Close></button>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let b = node(&tree, ak(&doc, "#b"));
    assert_eq!(b.html_id(), Some("b"));
    assert_eq!(b.language(), Some("he"));
    assert_eq!(b.access_key(), Some("s"));
    assert_eq!(b.keyboard_shortcut(), Some("Control+S"));
    assert_eq!(b.description(), Some("Saves it"));
    let u = node(&tree, ak(&doc, "#u"));
    assert_eq!((u.language(), u.keyboard_shortcut()), (None, None));
    assert_eq!(
        node(&tree, ak(&doc, "#f")).description(),
        Some("Your full name")
    );
    let t = node(&tree, ak(&doc, "#t"));
    assert_eq!((t.label(), t.description()), (Some("Close"), None));
}

/// ADR-0208: a tab list's chosen tab, the current page's link, a menu
/// button, an item's place in its set.
#[test]
fn selected_current_popup_and_set_position() {
    let mut doc = a11y_doc(
        "<div role=tablist><div id=a role=tab aria-selected=true>A</div>\
         <div id=b role=tab aria-selected=false aria-posinset=2 aria-setsize=5>B</div></div>\
         <a id=l href=/x aria-current=page>Home</a>\
         <button id=m aria-haspopup=true>Menu</button><select id=s><option>x</option></select>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    assert_eq!(node(&tree, ak(&doc, "#a")).is_selected(), Some(true));
    let b = node(&tree, ak(&doc, "#b"));
    assert_eq!(b.is_selected(), Some(false));
    assert_eq!((b.position_in_set(), b.size_of_set()), (Some(1), Some(5)));
    assert_eq!(
        node(&tree, ak(&doc, "#l")).aria_current(),
        Some(accesskit::AriaCurrent::Page)
    );
    assert_eq!(
        node(&tree, ak(&doc, "#m")).has_popup(),
        Some(accesskit::HasPopup::Menu)
    );
    assert_eq!(
        node(&tree, ak(&doc, "#s")).has_popup(),
        Some(accesskit::HasPopup::Listbox)
    );
}

/// The other `aria-current` and `aria-haspopup` tokens, explicit roles,
/// a progress bar's and a meter's values, a splitter's orientation.
#[test]
fn aria_tokens_roles_values_and_orientation() {
    use accesskit::{AriaCurrent, HasPopup, Orientation};
    let doc = a11y_doc(
        "<a id=c1 href=/1 aria-current=step>1</a><a id=c2 href=/2 aria-current=location>2</a>\
         <a id=c3 href=/3 aria-current=date>3</a><a id=c4 href=/4 aria-current=time>4</a>\
         <a id=c5 href=/5 aria-current=yes>5</a><a id=c6 href=/6 aria-current=false>6</a>\
         <button id=h1 aria-haspopup=listbox>a</button><button id=h2 aria-haspopup=tree>b</button>\
         <button id=h3 aria-haspopup=grid>c</button><button id=h4 aria-haspopup=dialog>d</button>\
         <button id=h5 aria-haspopup=nonsense>e</button>\
         <div id=r1 role=navigation>n</div><div id=r2 role=toolbar>t</div>\
         <div id=r3 role=note>x</div><div id=r4 role=timer>0</div>\
         <div id=p role=progressbar value=0.25>p</div>\
         <div id=mt role=meter value=5 min=2 max=10>m</div>\
         <frameset id=fs cols=\"50%,*\"><div>a</div><splitter id=sp></splitter><div>b</div></frameset>\
         <frameset rows=\"50%,*\"><div>a</div><splitter id=sp2></splitter><div>b</div></frameset>",
    );
    let tree = doc.accessibility_tree(1.0);
    let n = |sel: &str| node(&tree, ak(&doc, sel));
    for (sel, want) in [
        ("#c1", Some(AriaCurrent::Step)),
        ("#c2", Some(AriaCurrent::Location)),
        ("#c3", Some(AriaCurrent::Date)),
        ("#c4", Some(AriaCurrent::Time)),
        ("#c5", Some(AriaCurrent::True)),
        ("#c6", None),
    ] {
        assert_eq!(n(sel).aria_current(), want, "{sel}");
    }
    for (sel, want) in [
        ("#h1", Some(HasPopup::Listbox)),
        ("#h2", Some(HasPopup::Tree)),
        ("#h3", Some(HasPopup::Grid)),
        ("#h4", Some(HasPopup::Dialog)),
        ("#h5", None),
    ] {
        assert_eq!(n(sel).has_popup(), want, "{sel}");
    }
    for (sel, role) in [
        ("#r1", Role::Navigation),
        ("#r2", Role::Toolbar),
        ("#r3", Role::Note),
        ("#r4", Role::Timer),
    ] {
        assert_eq!(n(sel).role(), role, "{sel}");
    }
    let p = n("#p");
    assert_eq!(
        (
            p.numeric_value(),
            p.min_numeric_value(),
            p.max_numeric_value()
        ),
        (Some(0.25), Some(0.0), Some(1.0))
    );
    let mt = n("#mt");
    assert_eq!(
        (
            mt.numeric_value(),
            mt.min_numeric_value(),
            mt.max_numeric_value()
        ),
        (Some(5.0), Some(2.0), Some(10.0))
    );
    assert_eq!(n("#sp").orientation(), Some(Orientation::Vertical));
    assert_eq!(n("#sp2").orientation(), Some(Orientation::Horizontal));
}

/// ADR-0208: `hidden` hides, on screen and so in the tree; an author's
/// `display` overrides it.
#[test]
fn the_hidden_attribute_hides() {
    let mut doc = a11y_doc(
        "<button id=h hidden>H</button><input id=i type=hidden value=x>\
         <style>#v { display: block }</style><button id=v hidden>V</button>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    assert!(!tree.nodes.iter().any(|(id, _)| *id == ak(&doc, "#h")));
    assert!(!tree.nodes.iter().any(|(id, _)| *id == ak(&doc, "#i")));
    assert!(tree.nodes.iter().any(|(id, _)| *id == ak(&doc, "#v")));
}

/// ADR-0209: after the whole tree, an update carries only what changed -
/// nothing at all when nothing did; a node that leaves goes with its
/// parent's new children.
#[test]
fn updates_carry_only_what_changed() {
    let mut doc = a11y_doc("<div id=box><button id=a>A</button><button id=b>B</button></div>");
    let mut sent = crate::AccessibilitySent::default();
    let whole = sent.whole(doc.accessibility_tree(1.0));
    assert!(whole.tree.is_some() && whole.nodes.len() > 3);
    let same = doc.accessibility_update(1.0, &mut sent);
    assert!(same.nodes.is_empty() && same.tree.is_none());

    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "aria-label", "Apply");
    doc.pump(&mut m());
    let up = doc.accessibility_update(1.0, &mut sent);
    let ids: Vec<AkId> = up.nodes.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [ak(&doc, "#a")], "only the renamed button");

    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "hidden", "");
    doc.pump(&mut m());
    let up = doc.accessibility_update(1.0, &mut sent);
    assert!(
        up.nodes.iter().any(|(id, _)| *id == ak(&doc, "#box")),
        "its parent"
    );
    assert!(!up.nodes.iter().any(|(id, _)| *id == ak(&doc, "#b")));
    // and b, shown again, is new to the adapter
    doc.remove_attribute(b, "hidden");
    doc.pump(&mut m());
    let up = doc.accessibility_update(1.0, &mut sent);
    assert!(up.nodes.iter().any(|(id, _)| *id == ak(&doc, "#b")));
}

/// ADR-0209: a live region - `aria-live`, or a status / alert / log role,
/// or `<output>` - says how it's announced, and is named by its text, so
/// that new text is announced.
#[test]
fn live_regions_are_named_by_their_text() {
    let mut doc = a11y_doc(
        "<div id=s role=status>Saved</div><div id=a role=alert aria-atomic=true>Oops</div>\
         <p id=p aria-live=polite>3 results</p><div id=o role=status aria-live=off>x</div>\
         <output id=out>42</output>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let s = node(&tree, ak(&doc, "#s"));
    assert_eq!((s.live(), s.label()), (Some(Live::Polite), Some("Saved")));
    let a = node(&tree, ak(&doc, "#a"));
    assert_eq!(a.live(), Some(Live::Assertive));
    assert!(a.is_live_atomic());
    assert_eq!(node(&tree, ak(&doc, "#p")).label(), Some("3 results"));
    assert_eq!(node(&tree, ak(&doc, "#o")).live(), None);
    assert_eq!(node(&tree, ak(&doc, "#out")).live(), Some(Live::Polite));

    let p = doc.query("#p").unwrap();
    doc.set_text(p, "5 results");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    assert_eq!(node(&tree, ak(&doc, "#p")).label(), Some("5 results"));
}

/// ADR-0209: every node can be scrolled into view (UI Automation's
/// ScrollItem); a text node scrolls its element.
#[test]
fn a_reader_scrolls_text_into_view() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html("<div style='height: 600px'></div><p id=p>far below</p>");
    doc.pump(&mut m());
    let p = doc.query("#p").unwrap();
    let text = doc.dom().children(p).next().unwrap();
    let text_id = {
        use slotmap::Key;
        AkId(text.data().as_ffi())
    };
    let tree = doc.accessibility_tree(1.0);
    assert!(node(&tree, text_id).supports_action(Action::ScrollIntoView));
    assert!(doc.accessibility_action(&request(Action::ScrollIntoView, text_id)));
    doc.pump(&mut m());
    assert!(
        doc.scroll_offset(doc.document()).y > 0.0,
        "the page scrolled"
    );
}

/// A field's text runs (ADR-0210).
fn runs(tree: &TreeUpdate, field: AkId) -> Vec<&Node> {
    node(tree, field)
        .children()
        .iter()
        .map(|&id| node(tree, id))
        .collect()
}

/// ADR-0210: a field's text is a text run with its characters, words,
/// direction and boxes; the caret is a position in it.
#[test]
fn a_field_is_read_by_character_and_word() {
    let mut doc = a11y_doc("<input id=f value='hello  world e\u{301}'>");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let field = node(&tree, ak(&doc, "#f"));
    assert!(field.supports_action(Action::SetTextSelection));
    let rs = runs(&tree, ak(&doc, "#f"));
    assert_eq!(rs.len(), 1);
    let r = rs[0];
    assert_eq!(r.role(), Role::TextRun);
    assert_eq!(r.value(), Some("hello  world e\u{301}"));
    // "é" is one character of three bytes
    assert_eq!(r.character_lengths().len(), 14);
    assert_eq!(r.character_lengths().last(), Some(&3));
    assert_eq!(r.word_starts(), [0, 7, 13]);
    assert_eq!(
        r.text_direction(),
        Some(accesskit::TextDirection::LeftToRight)
    );
    let pos = r.character_positions().expect("laid out");
    assert_eq!(pos.len(), 14);
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
    assert_eq!(r.character_widths().map(<[f32]>::len), Some(14));
    // a value set from outside puts the caret at the end
    let sel = field.text_selection().expect("a selection");
    assert_eq!(
        (sel.focus.node, sel.focus.character_index),
        (field.children()[0], 14)
    );
}

/// ADR-0210: a textarea's lines are runs, each ending with its `\n`; the
/// line after a last `\n` is an empty run; a line longer than a run holds
/// goes on in the next, chained.
#[cfg(feature = "textarea")]
#[test]
fn a_textarea_is_read_by_line() {
    let long = "x".repeat(300);
    let mut doc = a11y_doc(&format!(
        "<textarea id=t wrap=off>ab\ncd\n{long}\n</textarea>"
    ));
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let rs = runs(&tree, ak(&doc, "#t"));
    let values: Vec<&str> = rs.iter().map(|r| r.value().unwrap_or("")).collect();
    assert_eq!(values[..2], ["ab\n", "cd\n"]);
    assert_eq!(values[2].len(), 255);
    assert_eq!(values[3].len(), 46, "45 x and the \\n");
    assert_eq!(values[4], "");
    let ids = node(&tree, ak(&doc, "#t")).children();
    assert_eq!(rs[2].next_on_line(), Some(ids[3]));
    assert_eq!(rs[3].previous_on_line(), Some(ids[2]));
    assert_eq!(rs[0].next_on_line(), None);
    // the second run starts mid-word: no word start in it
    assert!(rs[3].word_starts().is_empty());
}

/// ADR-0210: a reader puts the caret or a selection; a field and a
/// textarea take it, and the tree tells it back.
#[test]
fn a_reader_selects_text() {
    let mut doc = a11y_doc("<input id=f value='hello world'>");
    let f = ak(&doc, "#f");
    let run = node(&doc.accessibility_tree(1.0), f).children()[0];
    let pos = |i| accesskit::TextPosition {
        node: run,
        character_index: i,
    };
    let sel = accesskit::TextSelection {
        anchor: pos(6),
        focus: pos(11),
    };
    let data = accesskit::ActionData::SetTextSelection(sel);
    assert!(doc.accessibility_action(&request_with(Action::SetTextSelection, f, data)));
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let got = node(&tree, f).text_selection().unwrap();
    assert_eq!(
        (got.anchor.character_index, got.focus.character_index),
        (6, 11)
    );
    // a position in no run of this field is refused
    let bad = accesskit::TextSelection {
        anchor: accesskit::TextPosition {
            node: f,
            character_index: 0,
        },
        focus: pos(1),
    };
    let data = accesskit::ActionData::SetTextSelection(bad);
    assert!(!doc.accessibility_action(&request_with(Action::SetTextSelection, f, data)));
}

#[cfg(feature = "textarea")]
#[test]
fn a_reader_selects_text_in_a_textarea() {
    let mut doc = a11y_doc("<textarea id=t>ab\ncd</textarea>");
    let t = ak(&doc, "#t");
    let second = node(&doc.accessibility_tree(1.0), t).children()[1];
    let p = accesskit::TextPosition {
        node: second,
        character_index: 1,
    };
    let sel = accesskit::TextSelection {
        anchor: p,
        focus: p,
    };
    let data = accesskit::ActionData::SetTextSelection(sel);
    assert!(doc.accessibility_action(&request_with(Action::SetTextSelection, t, data)));
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let got = node(&tree, t).text_selection().unwrap();
    assert_eq!((got.focus.node, got.focus.character_index), (second, 1));
}

/// ADR-0210: a password's text isn't told: no runs.
#[test]
fn a_password_has_no_text_runs() {
    let doc = a11y_doc("<input id=p type=password value=secret>");
    let tree = doc.accessibility_tree(1.0);
    assert!(node(&tree, ak(&doc, "#p")).children().is_empty());
}

/// ADR-0210: a right-to-left field's run reads right to left, its
/// positions from the right edge.
#[cfg(feature = "rtl")]
#[test]
fn a_right_to_left_field_runs_from_the_right() {
    let mut doc = a11y_doc("<input id=f dir=rtl value='\u{5d0}\u{5d1}\u{5d2}'>");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let r = runs(&tree, ak(&doc, "#f"))[0];
    assert_eq!(
        r.text_direction(),
        Some(accesskit::TextDirection::RightToLeft)
    );
    let pos = r.character_positions().unwrap();
    assert_eq!(pos[0], 0.0, "the first letter at the right edge: {pos:?}");
}

/// ADR-0211: a view in a window of its own has a tree of its own - a
/// window named by its title, its boxes in its own coordinates, the focus
/// when it's in it - and the page's tree leaves it out.
#[test]
fn a_view_window_has_its_own_tree() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.set_window_views(true);
    doc.load_html(
        "<button id=page>Page</button>\
         <dialog id=d open><input id=name><button id=ok>OK</button></dialog>",
    );
    doc.pump(&mut m());
    let d = doc.query("#d").unwrap();
    doc.inner
        .borrow_mut()
        .open_view(d, "Settings".into(), false);
    doc.set_view_size(d, Size::new(300.0, 200.0));
    doc.pump(&mut m());
    let ok = doc.query("#ok").unwrap();
    doc.set_focus(Some(ok), true);
    doc.pump(&mut m());

    let page = doc.accessibility_tree(1.0);
    assert!(in_tree(&page, ak(&doc, "#page")));
    assert!(!in_tree(&page, ak(&doc, "#d")) && !in_tree(&page, ak(&doc, "#ok")));
    assert_eq!(
        page.focus,
        page.tree.as_ref().unwrap().root,
        "not the page's"
    );

    let view = doc.accessibility_view_tree(d, 1.5);
    let info = view.tree.as_ref().unwrap();
    let window = node(&view, info.root);
    assert_eq!(
        (window.role(), window.label()),
        (Role::Window, Some("Settings"))
    );
    assert_eq!(window.transform().map(|t| t.as_coeffs()[0]), Some(1.5));
    assert!(!in_tree(&view, ak(&doc, "#page")));
    assert_eq!(view.focus, ak(&doc, "#ok"));
    let b = node(&view, ak(&doc, "#ok")).bounds().unwrap();
    assert!(
        b.x0 >= 0.0 && b.y0 >= 0.0 && b.x1 <= 300.0 && b.y1 <= 200.0,
        "{b:?}"
    );
}

/// A dropdown chosen from with the keyboard is gone from the DOM in the
/// same frame, its window only when the host gets to the close: until
/// then that window's tree is an empty window (it panicked on the removed
/// root with a screen reader listening).
#[test]
fn a_closed_views_tree_is_an_empty_window() {
    let mut doc = a11y_doc("<select id=s><option>A</option><option>B</option></select>");
    doc.set_window_views(true);
    let s = doc.query("#s").unwrap();
    doc.set_focus(Some(s), true);
    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    doc.pump(&mut m());
    let (_, root) = doc.select_picker().expect("open");
    let mut sent = AccessibilitySent::default();
    let open = doc.accessibility_view_update(root, 1.0, &mut sent);
    assert!(open.nodes.len() > 1, "the rows");

    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    doc.pump(&mut m());
    assert!(doc.select_picker().is_none(), "chosen and closed");
    let closed = doc.accessibility_view_tree(root, 1.0);
    let info = closed.tree.as_ref().unwrap();
    assert_eq!(closed.nodes.len(), 1, "{:?}", closed.nodes);
    assert_eq!(node(&closed, info.root).children(), &[] as &[AkId]);
    doc.accessibility_view_update(root, 1.0, &mut sent);
}

/// ADR-0212: a textarea's lines in view have their characters' boxes,
/// and a line it wraps reads as rows, each a line of its own, the row's
/// trailing space ending it.
#[cfg(feature = "textarea")]
#[test]
fn a_wrapped_textarea_reads_by_row() {
    let mut doc = a11y_doc(
        "<textarea id=t style='width: 90px; height: 200px'>aaaa bbbb cccc dddd</textarea>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let rs = runs(&tree, ak(&doc, "#t"));
    assert!(rs.len() > 1, "wrapped into rows");
    let text: String = rs.iter().map(|r| r.value().unwrap_or("")).collect();
    assert_eq!(text, "aaaa bbbb cccc dddd");
    for r in &rs {
        assert_eq!(r.next_on_line(), None, "each row a line");
        let pos = r.character_positions().expect("in view: laid out");
        assert_eq!(pos.len(), r.character_lengths().len());
    }
    assert!(rs[0].value().unwrap().ends_with(' '));
    // the rows go down
    let tops: Vec<f64> = rs.iter().map(|r| r.bounds().unwrap().y0).collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
}

/// ADR-0228: once a reader asks for the tree, a textarea lays out the
/// lines near its view too - their characters get places - while lines
/// far off stay whole, without them.
#[cfg(feature = "textarea")]
#[test]
fn a_textarea_lays_out_the_lines_a_reader_may_reach() {
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let mut doc = a11y_doc(&format!(
        "<textarea id=t style='width: 200px; height: 60px'>{text}</textarea>"
    ));
    doc.pump(&mut m());
    let line = |tree: &TreeUpdate, doc: &Document, i: usize| {
        let rs = runs(tree, ak(doc, "#t"));
        rs[i].character_positions().is_some()
    };
    let first = doc.accessibility_tree(1.0);
    assert!(line(&first, &doc, 0), "in view");
    assert!(!line(&first, &doc, 10), "not laid out yet");
    // the tree asked for: the next frame lays out what's near
    assert!(doc.needs_pump());
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    assert!(line(&tree, &doc, 10), "near the view: laid out");
    assert!(!line(&tree, &doc, 250), "far off: whole");
}

/// ADR-0228: a line mixing directions reads as runs of one direction
/// each, chained as one line, their characters placed the way each
/// reads.
#[cfg(feature = "rtl")]
#[test]
fn a_line_mixing_directions_reads_in_runs_of_one() {
    use accesskit::TextDirection::{LeftToRight as L, RightToLeft as R};
    let mut doc = a11y_doc("<input id=f value='abc \u{05D0}\u{05D1}\u{05D2} def'>");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let rs = runs(&tree, ak(&doc, "#f"));
    let got: Vec<(&str, Option<accesskit::TextDirection>)> = rs
        .iter()
        .map(|r| (r.value().unwrap_or(""), r.text_direction()))
        .collect();
    assert_eq!(
        got,
        [
            ("abc ", Some(L)),
            ("\u{05D0}\u{05D1}\u{05D2}", Some(R)),
            (" def", Some(L))
        ]
    );
    // one line, chained
    let ids = node(&tree, ak(&doc, "#f")).children().to_vec();
    assert_eq!(rs[0].next_on_line(), Some(ids[1]));
    assert_eq!(rs[1].previous_on_line(), Some(ids[0]));
    assert_eq!(rs[1].next_on_line(), Some(ids[2]));
    // the Hebrew run's characters placed from its right, as it reads
    let pos = rs[1].character_positions().expect("laid out");
    assert_eq!(pos.len(), 3);
    assert!(
        pos[0] >= 0.0 && pos.windows(2).all(|w| w[0] < w[1]),
        "{pos:?}"
    );
}

/// ADR-0228: the same in a textarea's row: its pieces' directions.
#[cfg(all(feature = "rtl", feature = "textarea"))]
#[test]
fn a_textarea_row_mixing_directions_reads_in_runs_of_one() {
    use accesskit::TextDirection::{LeftToRight as L, RightToLeft as R};
    let mut doc = a11y_doc(
        "<textarea id=t style='width: 300px; height: 60px'>abc \u{05D0}\u{05D1}\u{05D2} def</textarea>",
    );
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    let rs = runs(&tree, ak(&doc, "#t"));
    let got: Vec<(&str, Option<accesskit::TextDirection>)> = rs
        .iter()
        .map(|r| (r.value().unwrap_or(""), r.text_direction()))
        .collect();
    assert_eq!(
        got,
        [
            ("abc ", Some(L)),
            ("\u{05D0}\u{05D1}\u{05D2}", Some(R)),
            (" def", Some(L))
        ]
    );
}

/// A closed `<details>` (ADR-0264) is its summary, collapsed: its content
/// isn't in the tree until it opens.
#[test]
fn a_closed_details_shows_its_summary_only() {
    let mut doc = a11y_doc(
        "<details id=d><summary id=s>More</summary><button id=b>Inside</button></details>",
    );
    let tree = doc.accessibility_tree(1.0);
    assert_eq!(node(&tree, ak(&doc, "#s")).role(), Role::DisclosureTriangle);
    assert_eq!(node(&tree, ak(&doc, "#s")).is_expanded(), Some(false));
    assert!(!in_tree(&tree, ak(&doc, "#b")));
    let d = doc.query("#d").unwrap();
    doc.set_attribute(d, "open", "");
    doc.pump(&mut m());
    let tree = doc.accessibility_tree(1.0);
    assert_eq!(node(&tree, ak(&doc, "#s")).is_expanded(), Some(true));
    assert!(in_tree(&tree, ak(&doc, "#b")));
}

/// A progress bar and a meter (ADR-0265) tell their value and range.
#[test]
fn a_gauge_tells_its_value() {
    let doc = a11y_doc(
        "<progress id=p value=3 max=4></progress><meter id=m value=7 min=5 max=15></meter>",
    );
    let tree = doc.accessibility_tree(1.0);
    let p = node(&tree, ak(&doc, "#p"));
    assert_eq!(p.role(), Role::ProgressIndicator);
    assert_eq!(
        (p.numeric_value(), p.max_numeric_value()),
        (Some(3.0), Some(4.0))
    );
    let m = node(&tree, ak(&doc, "#m"));
    assert_eq!(m.role(), Role::Meter);
    assert_eq!(
        (
            m.numeric_value(),
            m.min_numeric_value(),
            m.max_numeric_value()
        ),
        (Some(7.0), Some(5.0), Some(15.0))
    );
}

#[cfg(feature = "textarea")]
#[test]
fn unchanged_text_runs_survive_other_edits_and_leave_with_the_field() {
    let mut doc = a11y_doc(&format!(
        "<div id=p><textarea id=t>{}</textarea></div><button id=b>ok</button>",
        "row\n".repeat(512)
    ));
    let mut sent = crate::AccessibilitySent::default();
    let t = doc.query("#t").unwrap();
    let b = doc.query("#b").unwrap();
    doc.set_focus(Some(t), true);
    doc.accessibility_tree(1.0);
    doc.pump(&mut m());
    let initial = doc.accessibility_initial(None, 1.0, &mut sent);
    assert!(initial.nodes.len() > 512);
    assert!(doc.accessibility_update(1.0, &mut sent).nodes.is_empty());
    assert!(!doc.accessibility_update(2.0, &mut sent).nodes.is_empty());
    doc.set_attribute(b, "aria-label", "Apply");
    doc.pump(&mut m());
    let update = doc.accessibility_update(2.0, &mut sent);
    assert_eq!(update.focus, initial.focus);
    assert_eq!(update.nodes.len(), 1);
    assert_eq!(update.nodes[0].0, ak(&doc, "#b"));
    doc.invoke(t, "setSelectionRange", &[3.0.into(), 3.0.into()]);
    doc.pump(&mut m());
    assert!(
        doc.accessibility_update(2.0, &mut sent)
            .nodes
            .iter()
            .any(|(id, _)| *id == ak(&doc, "#t"))
    );
    doc.set_attribute(t, "hidden", "");
    doc.pump(&mut m());
    doc.accessibility_update(2.0, &mut sent);
    doc.remove_attribute(t, "hidden");
    doc.pump(&mut m());
    assert!(doc.accessibility_update(2.0, &mut sent).nodes.len() > 512);
}
