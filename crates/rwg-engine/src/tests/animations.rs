//! Engine tests: transitions, `@keyframes`, view transitions, `@starting-style`.

use super::*;

#[cfg(feature = "vsync")]
#[test]
fn display_clock_samples_css_once_and_skips_missed_ticks() {
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear } #b.off { opacity: 0 }",
        "<div id=b>x</div>",
    );
    doc.use_frame_clock();
    doc.set_attribute(doc.query("#b").unwrap(), "class", "off");
    frame(&mut doc, 0.);
    assert!(doc.animating());
    frame(&mut doc, 19.);
    assert_eq!(opacity(&doc, "#b"), 1.);
    doc.begin_animation_frame();
    frame(&mut doc, 40.);
    assert!((opacity(&doc, "#b") - 0.6).abs() < 0.001);
    frame(&mut doc, 80.);
    assert!((opacity(&doc, "#b") - 0.6).abs() < 0.001);
    doc.begin_animation_frame();
    frame(&mut doc, 175.);
    assert_eq!(opacity(&doc, "#b"), 0.);
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in(), None);
}

/// A class change starts a transition at the frame's time; the value
/// follows the curve; it ends at the new value; the events come in order
/// with their elapsed times.
#[test]
fn opacity_transitions_on_a_class_change() {
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear } #b.off { opacity: 0 }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    for ty in [
        "transitionrun",
        "transitionstart",
        "transitionend",
        "transitioncancel",
    ] {
        let l = log.clone();
        doc.on(b, EventType::parse(ty), move |_, e| {
            let t = e.transition().unwrap();
            l.borrow_mut().push(format!(
                "{} {} {}",
                e.type_(),
                t.property_name,
                t.elapsed_time
            ));
        });
    }
    assert!(!doc.animating());

    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 0.0);
    assert_eq!(opacity(&doc, "#b"), 1.0, "starts from the old value");
    assert!(doc.animating());
    frame(&mut doc, 50.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#b"), 0.0);
    assert!(!doc.animating());
    assert_eq!(
        *log.borrow(),
        [
            "transitionrun opacity 0",
            "transitionstart opacity 0",
            "transitionend opacity 0.1"
        ]
    );
}

/// Going back mid-way reverses from the current value, taking only as long
/// as the way out did (the reversing shortening factor); the first
/// transition is cancelled.
#[test]
fn a_reversal_takes_as_long_as_the_way_out() {
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear } #b.off { opacity: 0 }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let cancels = Rc::new(std::cell::Cell::new(0));
    let c = cancels.clone();
    doc.on(b, EventKind::TransitionCancel, move |_, _| {
        c.set(c.get() + 1)
    });
    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 0.0);
    frame(&mut doc, 40.0);
    assert!((opacity(&doc, "#b") - 0.6).abs() < 1e-4);
    // back: 0.6 -> 1 over 40ms, not 100
    doc.set_attribute(b, "class", "");
    frame(&mut doc, 40.0);
    assert!(
        (opacity(&doc, "#b") - 0.6).abs() < 1e-4,
        "from where it was"
    );
    assert_eq!(cancels.get(), 1);
    frame(&mut doc, 60.0);
    assert!((opacity(&doc, "#b") - 0.8).abs() < 1e-4);
    frame(&mut doc, 80.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    assert!(!doc.animating());
}

/// A delay holds the start value; `transitionstart` waits for it; a
/// property not listed changes at once; `display: none` and a new element
/// don't transition.
#[test]
fn delays_unlisted_properties_and_no_before_style() {
    let mut doc = transition_doc(
        "#b { opacity: 1; color: black; transition: opacity 100ms 50ms linear } \
         #b.off { opacity: 0; color: red } \
         .t { opacity: 1; transition: opacity 100ms } .t.off { opacity: 0 } \
         #h.off { display: none }",
        "<div id=b>x</div><div id=h class=t>y</div>",
    );
    let b = doc.query("#b").unwrap();
    let started = Rc::new(std::cell::Cell::new(false));
    let s = started.clone();
    doc.on(b, EventKind::TransitionStart, move |_, _| s.set(true));
    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 0.0);
    frame(&mut doc, 25.0);
    assert_eq!(opacity(&doc, "#b"), 1.0, "in its delay");
    assert!(!started.get());
    let red = rwg_value::Color::rgb(255, 0, 0);
    assert_eq!(
        doc.computed_style(b).unwrap().color,
        red,
        "color isn't listed"
    );
    frame(&mut doc, 100.0);
    assert!(started.get());
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);

    // to display: none: not rendered, nothing to animate
    let h = doc.query("#h").unwrap();
    doc.set_attribute(h, "class", "t off");
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#h"), 0.0);

    // a new element appears with its final style
    doc.set_inner_html(doc.body(), "<div class='t off' id=n>z</div>");
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#n"), 0.0);
    assert!(!doc.animating());
}

/// `color` inherits: while it animates on a parent, the children show the
/// animated value (their subtree restyles every frame).
#[test]
fn an_inherited_colour_animates_the_children_too() {
    let mut doc = transition_doc(
        "#p { color: rgb(0, 0, 0); transition: color 100ms linear } \
         #p.on { color: rgb(200, 0, 0) }",
        "<div id=p><span id=c>x</span></div>",
    );
    let p = doc.query("#p").unwrap();
    doc.set_attribute(p, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let c = doc.query("#c").unwrap();
    assert_eq!(doc.computed_style(p).unwrap().color.r, 100);
    assert_eq!(
        doc.computed_style(c).unwrap().color.r,
        100,
        "inherited mid-way"
    );
    frame(&mut doc, 100.0);
    assert_eq!(doc.computed_style(c).unwrap().color.r, 200);
    assert!(!doc.animating());
}

/// Dropping the property from `transition` mid-way cancels the transition
/// and the value jumps to the end; removing the element drops its
/// transitions.
#[test]
fn transitions_cancel_and_go_with_their_element() {
    let mut doc = transition_doc(
        "#b { background-color: rgb(0,0,0); transition: background-color 100ms linear } \
         #b.on { background-color: rgb(0,0,200) } #b.on.now { transition: none }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    assert_eq!(doc.computed_style(b).unwrap().background_color.b, 100);
    doc.set_attribute(b, "class", "on now");
    frame(&mut doc, 60.0);
    assert_eq!(doc.computed_style(b).unwrap().background_color.b, 200);
    assert!(!doc.animating());

    // removed mid-flight
    doc.set_attribute(b, "class", "");
    frame(&mut doc, 60.0);
    assert!(doc.animating());
    doc.set_inner_html(doc.body(), "<p>gone</p>");
    frame(&mut doc, 70.0);
    assert!(!doc.animating());
}

/// The painted list follows the animated value.
#[test]
fn paint_follows_the_animated_background() {
    let mut doc = transition_doc(
        "body { margin: 0 } #b { width: 50px; height: 50px; background-color: rgb(0,0,0); \
         transition: background-color 100ms linear } #b.on { background-color: rgb(0,0,200) }",
        "<div id=b></div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let blue_mid = doc
        .display_list()
        .cmds()
        .iter()
        .any(|c| matches!(c, rwg_gfx::DrawCmd::FillRect { color, .. } | rwg_gfx::DrawCmd::BackgroundRect { color, .. } if color.b == 100));
    assert!(blue_mid, "a half-way fill is painted");
}

/// `transform` transitions function by function (ADR-0095); the frame's
/// damage covers where the box was and where it is; hit-testing follows.
#[test]
fn a_transform_transitions_and_repaints_both_places() {
    let mut doc = transition_doc(
        "body { margin: 0 } #b { width: 20px; height: 20px; background-color: #f00; \
         transform: translateX(0px); transition: transform 100ms linear } \
         #b.on { transform: translateX(100px) }",
        "<div id=b></div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let cs = doc.computed_style(b).unwrap();
    assert_eq!(cs.raw_get("transform"), Some("translate(50px, 0px)"));
    // the next frame moves it to 60px: the damage spans 50..80
    doc.set_animation_time(60.0);
    let mut mm = m();
    let stats = doc.pump_timed(&mut mm);
    let dmg = stats.damage.expect("an incremental repaint");
    assert!(dmg.x <= 50.0 && dmg.right() >= 80.0, "{dmg:?}");
    // hit at the new place, not the old
    assert_eq!(doc.hit_test(rwg_geom::Point::new(70.0, 10.0)), Some(b));
    assert_ne!(doc.hit_test(rwg_geom::Point::new(5.0, 10.0)), Some(b));
    frame(&mut doc, 100.0);
    assert!(!doc.animating());
}

/// A plain `transform` change (no transition) repaints where the box was
/// and where it went - the damage used to take the border box untransformed
/// on both sides (ADR-0095).
#[test]
fn a_transform_change_damages_old_and_new_places() {
    let mut doc = transition_doc(
        "body { margin: 0 } #w { width: 20px }          #b { width: 20px; height: 20px; background-color: #f00;          transform: translateX(30px) } #b.on { transform: translateX(100px) }",
        "<div id=w><div id=b></div></div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "on");
    let mut mm = m();
    let dmg = doc
        .pump_timed(&mut mm)
        .damage
        .expect("an incremental repaint");
    assert!(dmg.x <= 30.0 && dmg.right() >= 120.0, "{dmg:?}");
}

/// Lists that don't match function by function go through the matrix:
/// half-way between none and `rotate(90deg) scale(3)` is a 45 deg turn at
/// scale 2.
#[test]
fn a_mismatched_transform_goes_through_the_matrix() {
    let mut doc = transition_doc(
        "#b { transform: scale(1); transition: transform 100ms linear } \
         #b.on { transform: rotate(90deg) scale(3) }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let cs = doc.computed_style(b).unwrap();
    let list = rwg_css::transform::parse(cs.raw_get("transform").unwrap()).unwrap();
    let p = rwg_css::transform::to_affine(&list).transform_point(rwg_geom::Point::new(1.0, 0.0));
    let s = 2.0 * std::f32::consts::FRAC_1_SQRT_2;
    assert!((p.x - s).abs() < 1e-3 && (p.y - s).abs() < 1e-3, "{p:?}");
}

/// `box-shadow` interpolates shadow by shadow; a value the typed parser
/// can't take changes at once, unless `allow-discrete`, which flips it
/// half-way.
#[test]
fn box_shadow_transitions_and_discrete_values_flip() {
    let mut doc = transition_doc(
        "#b { box-shadow: 0 0 0 black; transition: box-shadow 100ms linear } \
         #b.on { box-shadow: 0 0 20px black } \
         #c { transform: translateX(0px); transition: transform 100ms linear } \
         #c.on { transform: translateX(10%) } \
         #d { transform: translateX(0px); transition: transform 100ms linear allow-discrete } \
         #d.on { transform: translateX(10%) }",
        "<div id=b>x</div><div id=c>y</div><div id=d>z</div>",
    );
    for id in ["#b", "#c", "#d"] {
        let n = doc.query(id).unwrap();
        doc.set_attribute(n, "class", "on");
    }
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let shadow = |doc: &Document, id: &str| {
        let cs = doc.computed_style(doc.query(id).unwrap()).unwrap();
        rwg_css::shadow::parse(cs.raw_get("box-shadow").unwrap()).unwrap()[0]
    };
    assert_eq!(shadow(&doc, "#b").blur, 10.0);
    let tf = |doc: &Document, id: &str| {
        let cs = doc.computed_style(doc.query(id).unwrap()).unwrap();
        cs.raw_get("transform").unwrap().to_string()
    };
    assert_eq!(tf(&doc, "#c"), "translateX(10%)", "no gradual way: at once");
    frame(&mut doc, 40.0);
    frame(&mut doc, 49.0);
    assert_ne!(
        tf(&doc, "#d"),
        "translateX(10%)",
        "discrete: before half-way"
    );
    frame(&mut doc, 50.0);
    assert_eq!(tf(&doc, "#d"), "translateX(10%)", "discrete: from half-way");
}

/// A layout property transitions too (ADR-0096): each frame relayouts, so
/// the box and its neighbours move; px and % mix through `calc()`; `auto`
/// doesn't interpolate.
#[test]
fn layout_properties_transition_and_relayout() {
    let mut doc = transition_doc(
        "body { margin: 0 } #w { width: 400px } \
         .t { height: 10px; transition: width 100ms linear, height 100ms linear } \
         #a { width: 100px } #a.on { width: 200px } \
         #b { width: 100px } #b.on { width: 50% } \
         #c { width: 100px } #c.on { width: auto }",
        "<div id=w><div id=a class=t></div><div id=b class=t></div><div id=c class=t></div>\
         <div id=after style='height: 5px'></div></div>",
    );
    for id in ["#a", "#b", "#c"] {
        let n = doc.query(id).unwrap();
        doc.set_attribute(n, "class", "t on");
    }
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let w = |doc: &Document, id: &str| doc.box_of(doc.query(id).unwrap()).unwrap().w;
    assert_eq!(w(&doc, "#a"), 150.0);
    // 100px -> 50% of 400px: half-way is calc(50px + 25%) = 150px
    assert_eq!(w(&doc, "#b"), 150.0);
    assert_eq!(w(&doc, "#c"), 400.0, "auto: at once");
    frame(&mut doc, 100.0);
    assert_eq!(w(&doc, "#a"), 200.0);
    assert_eq!(w(&doc, "#b"), 200.0);
    assert!(!doc.animating());

    // a height transition moves the boxes below it every frame
    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "style", "height: 30px");
    frame(&mut doc, 100.0);
    frame(&mut doc, 150.0);
    let after = doc.box_of(doc.query("#after").unwrap()).unwrap().y;
    // #a 20px tall half-way, #b and #c 10px each
    assert_eq!(after, 40.0);
}

/// Inherited layout properties restyle the subtree: children take the
/// in-between `font-size`; `font-weight` steps through whole numbers;
/// `border-radius` animates as paint only.
#[test]
fn font_size_weight_and_radius_transition() {
    let mut doc = transition_doc(
        "#p { font-size: 10px; font-weight: 400; border-radius: 0; \
         transition: font-size 100ms linear, font-weight 100ms linear, \
         border-radius 100ms linear } \
         #p.on { font-size: 20px; font-weight: 700; border-radius: 8px }",
        "<div id=p><span id=c>x</span></div>",
    );
    let p = doc.query("#p").unwrap();
    doc.set_attribute(p, "class", "on");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let c = doc.query("#c").unwrap();
    assert_eq!(doc.computed_style(c).unwrap().font_size, 15.0, "inherited");
    assert_eq!(doc.computed_style(p).unwrap().font_weight, 550);
    assert_eq!(doc.computed_style(p).unwrap().border_radius.tl, 4.0);
}

/// Scripts see `e.propertyName` / `e.elapsedTime` on transition events.
#[cfg(feature = "script")]
#[test]
fn a_script_sees_transition_events() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.set_animation_time(0.0);
    doc.load_html(
        "<style>#b { opacity: 1; transition: opacity 0.2s } #b.off { opacity: 0 }</style>\
         <div id=b>x</div><div id=log></div>\
         <script>
           document.querySelector('#b').on('transitionend', e => {
             document.querySelector('#log').textContent = e.propertyName + ' ' + e.elapsedTime;
           });
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 0.0);
    frame(&mut doc, 250.0);
    frame(&mut doc, 250.0);
    let log = doc.query("#log").unwrap();
    assert_eq!(doc.dom().text_content(log), "opacity 0.2");
}

// --- CSS animations (ADR-0097) -------------------------------------------------

/// `@keyframes` + `animation`: it runs from the first style (no
/// before-change style needed), follows the keyframes, and without a fill
/// the base value comes back at the end; start / end events.
#[test]
fn a_css_animation_runs_and_ends() {
    let mut doc = transition_doc(
        "@keyframes fade { from { opacity: 0 } to { opacity: 1 } } \
         #b { opacity: 0.3; animation: fade 100ms linear }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    for ty in [
        "animationstart",
        "animationiteration",
        "animationend",
        "animationcancel",
    ] {
        let l = log.clone();
        doc.on(b, EventType::parse(ty), move |_, e| {
            let a = e.animation().unwrap();
            l.borrow_mut().push(format!(
                "{} {} {}",
                e.type_(),
                a.animation_name,
                a.elapsed_time
            ));
        });
    }
    assert!(doc.animating());
    assert_eq!(opacity(&doc, "#b"), 0.0, "the `from` keyframe at once");
    frame(&mut doc, 50.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    frame(&mut doc, 100.0);
    assert!(
        (opacity(&doc, "#b") - 0.3).abs() < 1e-4,
        "no fill: the base value"
    );
    assert!(!doc.animating());
    assert_eq!(
        *log.borrow(),
        ["animationstart fade 0", "animationend fade 0.1"]
    );
}

/// The directions over two 100 ms iterations of 0 -> 1, a quarter into
/// each: `reverse` runs every one backwards, `alternate-reverse` the
/// first; `forwards` with no iterations holds the start; `backwards`
/// shows the start during the delay.
#[test]
fn animation_directions_and_fills() {
    let at = |anim: &str, times: &[f64]| -> Vec<f32> {
        let mut doc = transition_doc(
            &format!(
                "@keyframes f {{ from {{ opacity: 0 }} to {{ opacity: 1 }} }}\
                  #b {{ opacity: 0.5; animation: {anim} }}"
            ),
            "<div id=b>x</div>",
        );
        times
            .iter()
            .map(|&t| {
                frame(&mut doc, t);
                (opacity(&doc, "#b") * 100.0).round() / 100.0
            })
            .collect()
    };
    assert_eq!(at("f 100ms linear 2 reverse", &[25.0, 125.0]), [0.75, 0.75]);
    assert_eq!(
        at("f 100ms linear 2 alternate-reverse", &[25.0, 125.0]),
        [0.75, 0.25]
    );
    assert_eq!(
        at("f 100ms linear 2 alternate", &[25.0, 125.0]),
        [0.25, 0.75]
    );
    // no iterations: with `forwards`, the start holds; without, the base
    assert_eq!(at("f 100ms linear 0 forwards", &[10.0]), [0.0]);
    assert_eq!(at("f 100ms linear 0", &[10.0]), [0.5]);
    // `backwards` during the delay: the first keyframe, reversed the last
    assert_eq!(at("f 100ms linear 50ms backwards", &[10.0]), [0.0]);
    assert_eq!(at("f 100ms linear 50ms backwards reverse", &[10.0]), [1.0]);
}

/// A finished CSS animation keeps its entry (a restyle mustn't restart
/// it), which an idle frame skips; the entry goes with its element. A
/// running one rewrites last frame's style in place (ADR-0106).
#[test]
fn finished_animations_stay_put_and_frames_reuse_styles() {
    let mut doc = transition_doc(
        "@keyframes fade { from { opacity: 0 } }          #b { opacity: 0.3; animation: fade 100ms linear }",
        "<div id=p><div id=b>x</div></div>",
    );
    let b = doc.query("#b").unwrap();
    let slot = |doc: &Document| doc.inner.borrow().styles.get(&b).map(Rc::as_ptr);
    frame(&mut doc, 20.0);
    let first = slot(&doc);
    frame(&mut doc, 50.0);
    assert!((opacity(&doc, "#b") - 0.15).abs() < 1e-4);
    assert_eq!(slot(&doc), first, "the same allocation, new values");

    frame(&mut doc, 200.0);
    assert!(!doc.animating());
    let entries = |doc: &Document| doc.inner.borrow().animations.elements.len();
    assert_eq!(entries(&doc), 1, "kept: finished, not forgotten");
    doc.set_viewport(Size::new(280.0, 200.0));
    frame(&mut doc, 210.0);
    assert!((opacity(&doc, "#b") - 0.3).abs() < 1e-4, "not restarted");
    assert!(!doc.animating());

    let p = doc.query("#p").unwrap();
    doc.set_inner_html(p, "");
    frame(&mut doc, 220.0);
    assert_eq!(entries(&doc), 0, "gone with the element");
}

/// Iterations, `alternate`, `animationiteration` with its elapsed time.
#[test]
fn iterations_and_alternate_direction() {
    let mut doc = transition_doc(
        "@keyframes up { from { opacity: 0 } to { opacity: 1 } } \
         #b { animation: up 100ms linear 3 alternate }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let iters = Rc::new(RefCell::new(Vec::<f32>::new()));
    let i = iters.clone();
    doc.on(b, EventKind::AnimationIteration, move |_, e| {
        i.borrow_mut().push(e.animation().unwrap().elapsed_time)
    });
    frame(&mut doc, 25.0);
    assert!((opacity(&doc, "#b") - 0.25).abs() < 1e-4);
    frame(&mut doc, 125.0);
    assert!(
        (opacity(&doc, "#b") - 0.75).abs() < 1e-4,
        "second iteration runs back"
    );
    frame(&mut doc, 225.0);
    assert!(
        (opacity(&doc, "#b") - 0.25).abs() < 1e-4,
        "third forward again"
    );
    frame(&mut doc, 300.0);
    assert_eq!(*iters.borrow(), [0.1, 0.2]);
    assert!(!doc.animating());
}

/// A delay with `backwards` shows the first keyframe while waiting;
/// `forwards` keeps the last one after the end.
#[test]
fn fill_modes_hold_the_ends() {
    let mut doc = transition_doc(
        "@keyframes w { from { opacity: 0.2 } to { opacity: 0.8 } } \
         #a { animation: w 100ms linear 50ms backwards } \
         #b { animation: w 100ms linear 50ms forwards } \
         #c { animation: w 100ms linear 50ms }",
        "<div id=a>a</div><div id=b>b</div><div id=c>c</div>",
    );
    frame(&mut doc, 25.0);
    assert!(
        (opacity(&doc, "#a") - 0.2).abs() < 1e-4,
        "backwards fills the delay"
    );
    assert_eq!(opacity(&doc, "#b"), 1.0, "forwards doesn't");
    assert_eq!(opacity(&doc, "#c"), 1.0);
    frame(&mut doc, 200.0);
    assert_eq!(opacity(&doc, "#a"), 1.0);
    assert!(
        (opacity(&doc, "#b") - 0.8).abs() < 1e-4,
        "forwards holds the end"
    );
    assert_eq!(opacity(&doc, "#c"), 1.0);
    assert!(!doc.animating(), "holding a fill needs no frames");
}

/// A keyframe's own timing function governs its segment; a missing `from`
/// takes the element's value; `em` in a keyframe resolves against the
/// element's font size.
#[test]
fn keyframe_timing_implicit_from_and_em() {
    let mut doc = transition_doc(
        "body { margin: 0 } \
         @keyframes k { 50% { opacity: 1; animation-timing-function: steps(2, jump-end) } \
         to { opacity: 0 } } \
         @keyframes grow { to { width: 20em } } \
         #b { opacity: 0.5; animation: k 100ms linear } \
         #g { font-size: 10px; width: 100px; height: 5px; animation: grow 100ms linear }",
        "<div id=b>x</div><div id=g></div>",
    );
    frame(&mut doc, 25.0);
    // 0.5 -> 1 over the first half, linearly: a quarter of the way is 0.75
    assert!((opacity(&doc, "#b") - 0.75).abs() < 1e-4);
    // the second half steps: 1 until 75ms, then 0.5
    frame(&mut doc, 60.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    frame(&mut doc, 80.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    // 100px -> 20em = 200px, half-way
    frame(&mut doc, 50.0);
    let g = doc.query("#g").unwrap();
    assert_eq!(doc.box_of(g).unwrap().w, 150.0);
}

/// A `steps()` animation sleeps between its steps (ADR-0145): no frames,
/// a wake for the next step, the same values as frame by frame.
#[test]
fn a_steps_animation_sleeps_between_steps() {
    let mut doc = transition_doc(
        "@keyframes s { to { opacity: 0 } } \
         #b { animation: s 1000ms steps(4) infinite }",
        "<div id=b>x</div>",
    );
    assert!(!doc.animating(), "no frames between steps");
    assert_eq!(doc.next_timer_in(), Some(250.0));
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    frame(&mut doc, 250.0);
    assert_eq!(opacity(&doc, "#b"), 0.75);
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in(), Some(250.0));
    frame(&mut doc, 999.0);
    assert_eq!(opacity(&doc, "#b"), 0.25);
    // the next iteration starts over
    frame(&mut doc, 1000.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    assert_eq!(doc.next_timer_in(), Some(250.0));
    // the caret blinking from `@keyframes` (ADR-0144): two wakes a period
    let mut doc = transition_doc(
        "@keyframes blink { 50% { caret-color: transparent } }          #t { caret-animation: manual; caret-color: #000; animation: blink 1s step-end infinite }",
        "<textarea id=t></textarea>",
    );
    let t = doc.query("#t").unwrap();
    let caret = |doc: &Document| doc.computed_style(t).unwrap().inh().caret_color.unwrap().a;
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in().map(f64::round), Some(500.0));
    assert_eq!(caret(&doc), 255);
    frame(&mut doc, 501.0);
    assert_eq!(caret(&doc), 0);
    assert_eq!(doc.next_timer_in().map(f64::round), Some(499.0));
    frame(&mut doc, 1000.0);
    assert_eq!(caret(&doc), 255);

    // a smooth one still runs every frame
    let mut doc = transition_doc(
        "@keyframes s { to { opacity: 0 } } #b { animation: s 1000ms linear }",
        "<div id=b>x</div>",
    );
    assert!(doc.animating());
    frame(&mut doc, 500.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
}

/// A delay, a plateau between equal keyframes and a discrete keyframe
/// each sleep until the value changes (ADR-0145).
#[test]
fn delays_plateaus_and_discrete_keyframes_sleep() {
    // a transition's delay
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms 500ms linear } #b.off { opacity: 0 }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 0.0);
    assert!(!doc.animating(), "in its delay");
    assert_eq!(doc.next_timer_in(), Some(500.0));
    frame(&mut doc, 500.0);
    assert!(doc.animating(), "running");
    frame(&mut doc, 550.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);

    // a plateau: 0%..80% hold, then it fades
    let mut doc = transition_doc(
        "@keyframes p { 0%, 80% { opacity: 1 } 100% { opacity: 0 } } \
         #c { animation: p 1000ms linear infinite }",
        "<div id=c>x</div>",
    );
    assert!(!doc.animating());
    // (offsets are f32: a hair past 800 ms)
    assert_eq!(doc.next_timer_in().map(f64::round), Some(800.0));
    frame(&mut doc, 801.0);
    assert!(doc.animating());
    frame(&mut doc, 900.0);
    assert!((opacity(&doc, "#c") - 0.5).abs() < 1e-4);
    frame(&mut doc, 1000.0);
    assert_eq!(opacity(&doc, "#c"), 1.0);
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in().map(f64::round), Some(800.0));

    // a pair that doesn't interpolate flips half-way
    let mut doc = transition_doc(
        "@keyframes w { to { width: 100px } } \
         #d { width: auto; height: 5px; animation: w 1000ms linear }",
        "<div id=d></div>",
    );
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in().map(f64::round), Some(500.0));
    let d = doc.query("#d").unwrap();
    frame(&mut doc, 499.0);
    assert_eq!(doc.box_of(d).unwrap().w, 300.0);
    frame(&mut doc, 500.0);
    assert_eq!(doc.box_of(d).unwrap().w, 100.0);
}

/// `infinite` keeps running; `paused` freezes it; running again continues
/// from where it froze; removing the name cancels it and the base value
/// returns.
#[test]
fn infinite_paused_and_removed() {
    let mut doc = transition_doc(
        "@keyframes up { from { opacity: 0 } to { opacity: 1 } } \
         #b { animation: up 100ms linear infinite } \
         #b.hold { animation-play-state: paused } #b.off { animation: none }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let cancelled = Rc::new(std::cell::Cell::new(false));
    let c = cancelled.clone();
    doc.on(b, EventKind::AnimationCancel, move |_, _| c.set(true));
    frame(&mut doc, 1030.0);
    assert!(
        (opacity(&doc, "#b") - 0.3).abs() < 1e-3,
        "11th iteration, 30%"
    );
    doc.set_attribute(b, "class", "hold");
    frame(&mut doc, 1030.0);
    frame(&mut doc, 5000.0);
    assert!((opacity(&doc, "#b") - 0.3).abs() < 1e-3, "frozen");
    doc.set_attribute(b, "class", "");
    frame(&mut doc, 5000.0);
    frame(&mut doc, 5020.0);
    assert!(
        (opacity(&doc, "#b") - 0.5).abs() < 1e-3,
        "continues from 30%"
    );
    assert!(doc.animating());
    doc.set_attribute(b, "class", "off");
    frame(&mut doc, 5030.0);
    assert!(cancelled.get());
    assert_eq!(opacity(&doc, "#b"), 1.0);
    assert!(!doc.animating());
}

/// Scripts see `e.animationName` / `e.elapsedTime`.
#[cfg(feature = "script")]
#[test]
fn a_script_sees_animation_events() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.set_animation_time(0.0);
    doc.load_html(
        "<style>@keyframes pulse { to { opacity: 0 } } \
         #b { animation: pulse 0.2s 2 }</style>\
         <div id=b>x</div><div id=log></div>\
         <script>
           const log = s => document.querySelector('#log').textContent += s + ';';
           document.querySelector('#b').on('animationiteration', e => log(e.animationName + ' ' + e.elapsedTime));
           document.querySelector('#b').on('animationend', e => log('end ' + e.elapsedTime));
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    frame(&mut doc, 250.0);
    frame(&mut doc, 450.0);
    frame(&mut doc, 450.0);
    let log = doc.query("#log").unwrap();
    assert_eq!(doc.dom().text_content(log), "pulse 0.2;end 0.4;");
}

/// A blend: half-way, the old and the new paint together under opacity
/// layers; at the end only the new one is left, unwrapped.
#[test]
fn a_view_transition_blends_old_and_new() {
    use crate::view_transition::{Effect, ViewTransitionOptions};
    let mut doc = transition_doc(
        "body { margin: 0 } #b { width: 50px; height: 50px; background-color: rgb(200, 0, 0) } \
         #b.on { background-color: rgb(0, 0, 200) }",
        "<div id=b></div>",
    );
    let b = doc.query("#b").unwrap();
    let opts = ViewTransitionOptions {
        effect: Effect::Blend,
        duration: 100.0,
        easing: rwg_css::transition::Easing::Linear,
    };
    assert!(doc.view_transition(Some(b), opts, |d| d.set_attribute(b, "class", "on")));
    assert!(doc.animating());
    frame(&mut doc, 50.0);
    let f = fills(&doc);
    assert!(
        f.contains(&(200, 0, 0)) && f.contains(&(0, 0, 200)),
        "{f:?}"
    );
    let layers: Vec<f32> = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::PushOpacity(o) => Some(*o),
            _ => None,
        })
        .collect();
    assert_eq!(layers, [0.5, 0.5]);
    frame(&mut doc, 100.0);
    frame(&mut doc, 100.0);
    assert!(!doc.animating());
    let f = fills(&doc);
    assert!(
        !f.contains(&(200, 0, 0)) && f.contains(&(0, 0, 200)),
        "{f:?}"
    );
    assert!(
        !doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::PushOpacity(_))),
        "unwrapped at the end"
    );
}

/// A slide: clipped to the element, the old moves out and the new in by
/// the same distance.
#[test]
fn a_view_transition_slides() {
    use crate::view_transition::{Direction, Effect, ViewTransitionOptions};
    assert_eq!(
        Effect::parse("slide-left"),
        Some(Effect::Slide(Direction::Left))
    );
    assert_eq!(
        Effect::parse("scroll-top"),
        Some(Effect::Slide(Direction::Top))
    );
    assert_eq!(
        Effect::parse("slide-over-right"),
        Some(Effect::SlideOver(Direction::Right))
    );
    assert_eq!(
        Effect::parse("remove-bottom"),
        Some(Effect::Remove(Direction::Bottom))
    );
    assert_eq!(Effect::parse("wobble"), None);
    let mut doc = transition_doc(
        "body { margin: 0 } #b { width: 100px; height: 40px }",
        "<div id=b>one</div>",
    );
    let b = doc.query("#b").unwrap();
    let opts = ViewTransitionOptions {
        effect: Effect::Slide(Direction::Left),
        duration: 100.0,
        easing: rwg_css::transition::Easing::Linear,
    };
    doc.view_transition(Some(b), opts, |d| d.set_text(b, "two"));
    frame(&mut doc, 25.0);
    let cmds = doc.display_list().cmds();
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PushClip { .. })));
    let shifts: Vec<f32> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::PushTransform(m) => Some(m.tx),
            _ => None,
        })
        .collect();
    // (the first is the page's scroll offset)
    assert_eq!(
        shifts[shifts.len() - 2..],
        [-25.0, 75.0],
        "old 25% out to the left, new 75% from the right"
    );
}

/// Every effect and direction at a quarter of the way (ADR-0098): how
/// the old and new states move or fade; the names that aren't effects;
/// an element without a box doesn't start one; a control in the subtree
/// is in the old state; an element removed mid-way ends its transition.
#[test]
fn every_view_transition_effect() {
    use crate::view_transition::{Direction, Effect, ViewTransitionOptions};
    for bad in ["slide-up", "fade-left", "slide", "remove-", ""] {
        assert_eq!(Effect::parse(bad), None, "{bad:?}");
    }
    assert_eq!(Effect::parse("blend-atop"), Some(Effect::BlendAtop));
    assert_eq!(
        Effect::parse("slide-over-bottom"),
        Some(Effect::SlideOver(Direction::Bottom))
    );
    assert_eq!(ViewTransitionOptions::default().effect, Effect::Blend);
    let run = |effect: Effect| {
        let mut doc = transition_doc(
            "body { margin: 0 } #b { width: 100px; height: 40px }",
            "<div id=b>one <input type=checkbox checked></div>",
        );
        let b = doc.query("#b").unwrap();
        let opts = ViewTransitionOptions {
            effect,
            duration: 100.0,
            easing: rwg_css::transition::Easing::Linear,
        };
        assert!(doc.view_transition(Some(b), opts, |d| d.set_text(b, "two")));
        frame(&mut doc, 25.0);
        let cmds = doc.display_list().cmds().to_vec();
        let moves: Vec<(f32, f32)> = cmds
            .iter()
            .filter_map(|c| match c {
                // translations: the checkmark's strokes rotate
                DrawCmd::PushTransform(m) if m.b == 0.0 && m.c == 0.0 => Some((m.tx, m.ty)),
                _ => None,
            })
            .skip(1) // the page's scroll offset
            .collect();
        let fades: Vec<f32> = cmds
            .iter()
            .filter_map(|c| match c {
                DrawCmd::PushOpacity(o) => Some(*o),
                _ => None,
            })
            .collect();
        (moves, fades, doc)
    };
    use Direction::*;
    for (effect, moves) in [
        (Effect::Slide(Right), vec![(25.0, 0.0), (-75.0, 0.0)]),
        (Effect::Slide(Top), vec![(0.0, -10.0), (0.0, 30.0)]),
        (Effect::Slide(Bottom), vec![(0.0, 10.0), (0.0, -30.0)]),
        // only the new state moves in, over the old
        (Effect::SlideOver(Left), vec![(75.0, 0.0)]),
        // only the old state moves out, off the new
        (Effect::Remove(Right), vec![(25.0, 0.0)]),
    ] {
        assert_eq!(run(effect).0, moves, "{effect:?}");
    }
    // the new state fades in over the old, which stays
    let (moves, fades, _) = run(Effect::BlendAtop);
    assert!(moves.is_empty());
    assert_eq!(fades, [0.25]);
    let (_, fades, _) = run(Effect::Blend);
    assert_eq!(fades, [0.75, 0.25]);

    // the old state holds the checkbox's own drawing; removed mid-way,
    // the element ends its transition
    let (_, _, mut doc) = run(Effect::Blend);
    let b = doc.query("#b").unwrap();
    doc.remove(b);
    frame(&mut doc, 50.0);
    assert!(
        !doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::PushOpacity(_)))
    );

    // no box, nothing to animate
    let mut doc = transition_doc("#n { display: none }", "<div id=n>x</div>");
    let n = doc.query("#n").unwrap();
    assert!(!doc.start_view_transition(Some(n), ViewTransitionOptions::default()));
}

/// Scripts: `document.startViewTransition(cb, {effect, duration})` and
/// the element form.
#[cfg(feature = "script")]
#[test]
fn a_script_starts_a_view_transition() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.set_animation_time(0.0);
    doc.load_html(
        "<style>body { margin: 0 } #b { width: 50px; height: 50px; background-color: rgb(200,0,0) } \
         #b.on { background-color: rgb(0,0,200) }</style><div id=b></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc.eval_script(
        "const b = document.querySelector('#b'); \
         b.startViewTransition(() => b.classList.add('on'), { effect: 'blend', duration: 100, ease: 'linear' });",
    )
    .unwrap();
    frame(&mut doc, 50.0);
    let f = fills(&doc);
    assert!(
        f.contains(&(200, 0, 0)) && f.contains(&(0, 0, 200)),
        "{f:?}"
    );
    assert!(doc.animating());
}

// --- el.animate (ADR-0102) -----------------------------------------------------

#[cfg(feature = "script")]
fn waapi_doc(script: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.set_animation_time(0.0);
    doc.load_html(&format!(
        "<style>#b {{ opacity: 0.4; width: 50px; height: 10px }} #b.wide {{ width: 80px }}</style>\
         <div id=b></div><div id=log></div><script>{script}</script>"
    ));
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

/// `el.animate([...], ms)` runs the keyframes on the clock; without a fill
/// the base value comes back; `finished` resolves and `onfinish` runs; a
/// restyle meanwhile doesn't stop it.
#[cfg(feature = "script")]
#[test]
fn el_animate_runs_keyframes_and_finishes() {
    let mut doc = waapi_doc(
        "const log = s => document.querySelector('#log').textContent += s + ';';
         const b = document.querySelector('#b');
         const a = b.animate([{ opacity: 0 }, { opacity: 1 }], 100);
         a.onfinish = () => log('onfinish');
         a.finished.then(() => log('finished ' + a.playState));
         log(a.playState + ' ' + b.getAnimations().length);",
    );
    let log = |doc: &Document| doc.dom().text_content(doc.query("#log").unwrap());
    assert_eq!(log(&doc), "running 1;");
    frame(&mut doc, 50.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    // a restyle keeps it going
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "wide");
    frame(&mut doc, 75.0);
    assert!((opacity(&doc, "#b") - 0.75).abs() < 1e-4);
    assert_eq!(doc.box_of(b).unwrap().w, 80.0);
    frame(&mut doc, 100.0);
    frame(&mut doc, 100.0);
    assert!(
        (opacity(&doc, "#b") - 0.4).abs() < 1e-4,
        "no fill: the base value"
    );
    assert_eq!(log(&doc), "running 1;onfinish;finished finished;");
    assert_eq!(
        doc.eval_script("document.querySelector('#b').getAnimations().length")
            .unwrap(),
        "0"
    );
}

/// Property-indexed keyframes (camelCase names), options, `fill:
/// forwards` holding the end, `getAnimations()` while it holds.
#[cfg(feature = "script")]
#[test]
fn el_animate_property_indexed_with_fill() {
    let mut doc = waapi_doc(
        "globalThis.a = document.querySelector('#b').animate(
           { opacity: [0, 0.2, 1], backgroundColor: ['rgb(0, 0, 0)', 'rgb(0, 0, 200)'] },
           { duration: 200, delay: 100, fill: 'forwards', easing: 'linear' });",
    );
    let b = doc.query("#b").unwrap();
    frame(&mut doc, 50.0);
    assert!(
        (opacity(&doc, "#b") - 0.4).abs() < 1e-4,
        "in its delay, no backwards fill"
    );
    frame(&mut doc, 150.0);
    // a quarter: opacity half-way to the 0.2 keyframe, the colour a quarter
    assert!((opacity(&doc, "#b") - 0.1).abs() < 1e-4);
    assert_eq!(doc.computed_style(b).unwrap().background_color.b, 50);
    frame(&mut doc, 400.0);
    assert_eq!(opacity(&doc, "#b"), 1.0, "filled forwards");
    assert_eq!(doc.eval_script("a.playState").unwrap(), "\"finished\"");
    assert_eq!(
        doc.eval_script("document.querySelector('#b').getAnimations().length")
            .unwrap(),
        "1"
    );
    assert!(!doc.animating());
}

/// `pause` freezes, `play` resumes, `finish` jumps to the end, `cancel`
/// removes the effect at once.
#[cfg(feature = "script")]
#[test]
fn el_animate_controls() {
    let mut doc = waapi_doc(
        "globalThis.a = document.querySelector('#b').animate(
           [{ opacity: 0 }, { opacity: 1 }], { duration: 100, fill: 'both' });",
    );
    frame(&mut doc, 20.0);
    doc.eval_script("a.pause()").unwrap();
    frame(&mut doc, 500.0);
    assert!((opacity(&doc, "#b") - 0.2).abs() < 1e-4, "paused");
    doc.eval_script("a.play()").unwrap();
    frame(&mut doc, 530.0);
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4, "resumed from 20%");
    doc.eval_script("a.finish()").unwrap();
    frame(&mut doc, 530.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    assert_eq!(doc.eval_script("a.playState").unwrap(), "\"finished\"");
    doc.eval_script("a.cancel()").unwrap();
    frame(&mut doc, 540.0);
    assert!(
        (opacity(&doc, "#b") - 0.4).abs() < 1e-4,
        "cancelled: the base value"
    );
    assert!(!doc.animating());
}

/// `visibility` transitions as CSS defines (ADR-0103): visible for the
/// whole way between when one end is `visible` - the fade-out-then-hide
/// pattern keeps the box visible while it fades; showing is immediate.
#[test]
fn visibility_stays_visible_while_fading() {
    use rwg_css::properties::Visibility as V;
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear, visibility 100ms }          #b.hide { opacity: 0; visibility: hidden }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let vis = |doc: &Document| doc.computed_style(b).unwrap().visibility;
    doc.set_attribute(b, "class", "hide");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    assert_eq!(vis(&doc), V::Visible, "still shown while it fades");
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    frame(&mut doc, 100.0);
    assert_eq!(vis(&doc), V::Hidden);
    // and back: visible from the first moment
    doc.set_attribute(b, "class", "");
    frame(&mut doc, 100.0);
    frame(&mut doc, 101.0);
    assert_eq!(vis(&doc), V::Visible);
}

// --- display transitions (ADR-0107) --------------------------------------------

/// `display: none` with `display ... allow-discrete` in the transition: the
/// element stays laid out and shown while its opacity fades, and goes at
/// the end; its events include `display`.
#[test]
fn display_none_waits_for_the_fade_with_allow_discrete() {
    use rwg_css::properties::Display as D;
    let mut doc = transition_doc(
        "#b { width: 50px; height: 20px; opacity: 1;               transition: opacity 100ms linear, display 100ms allow-discrete }          #b.hide { display: none; opacity: 0 }",
        "<div id=b></div><div id=after>x</div>",
    );
    let b = doc.query("#b").unwrap();
    let ends = Rc::new(RefCell::new(Vec::<String>::new()));
    let e = ends.clone();
    doc.on(b, EventKind::TransitionEnd, move |_, ev| {
        e.borrow_mut()
            .push(ev.transition().unwrap().property_name.to_string());
    });
    let display = |doc: &Document| doc.computed_style(b).unwrap().display;
    let after_y = |doc: &Document| doc.box_of(doc.query("#after").unwrap()).unwrap().y;
    assert_eq!(after_y(&doc), 20.0);

    doc.set_attribute(b, "class", "hide");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    assert_eq!(display(&doc), D::Block, "still shown half-way");
    assert!((opacity(&doc, "#b") - 0.5).abs() < 1e-4);
    assert_eq!(after_y(&doc), 20.0, "and still taking its room");
    frame(&mut doc, 100.0);
    assert_eq!(display(&doc), D::None);
    assert_eq!(after_y(&doc), 0.0, "gone at the end");
    assert_eq!(*ends.borrow(), ["opacity", "display"]);
    assert!(!doc.animating());
}

/// Shown again half-way through the hide: it turns back from where the
/// fade is, never leaving the layout.
#[test]
fn display_hide_reverses_mid_way() {
    use rwg_css::properties::Display as D;
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear, display 100ms allow-discrete }          #b.hide { display: none; opacity: 0 }",
        "<div id=b>x</div>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "class", "hide");
    frame(&mut doc, 0.0);
    frame(&mut doc, 60.0);
    doc.set_attribute(b, "class", "");
    frame(&mut doc, 60.0);
    assert_eq!(doc.computed_style(b).unwrap().display, D::Block);
    assert!(
        (opacity(&doc, "#b") - 0.4).abs() < 1e-4,
        "from where it was"
    );
    frame(&mut doc, 80.0);
    assert!(opacity(&doc, "#b") > 0.4, "on its way back");
    frame(&mut doc, 200.0);
    assert_eq!(opacity(&doc, "#b"), 1.0);
    assert_eq!(doc.computed_style(b).unwrap().display, D::Block);
}

// --- height: auto (ADR-0109) ---------------------------------------------------

/// An accordion: `height: 0` <-> `auto` with `interpolate-size:
/// allow-keywords` (inherited from `:root`), both ways, its content 80px
/// tall; the base `auto` comes back at the end, so later content changes
/// follow it.
#[test]
fn height_transitions_to_and_from_auto_with_allow_keywords() {
    let mut doc = transition_doc(
        ":root { interpolate-size: allow-keywords }          #a { height: 0px; overflow: hidden; transition: height 100ms linear }          #a.open { height: auto } .c { height: 80px }",
        "<div id=a><div class=c></div></div><div id=after>x</div>",
    );
    let a = doc.query("#a").unwrap();
    let h = |doc: &Document| doc.box_of(a).unwrap().h;
    let after_y = |doc: &Document| doc.box_of(doc.query("#after").unwrap()).unwrap().y;
    assert_eq!(h(&doc), 0.0);

    doc.set_attribute(a, "class", "open");
    frame(&mut doc, 0.0);
    assert_eq!(h(&doc), 0.0, "the first frame shows the start, not `auto`");
    frame(&mut doc, 50.0);
    assert_eq!(h(&doc), 40.0);
    assert_eq!(after_y(&doc), 40.0, "what follows moves with it");
    frame(&mut doc, 100.0);
    assert_eq!(h(&doc), 80.0);
    assert_eq!(
        doc.computed_style(a).unwrap().height,
        rwg_css::values::LengthValue::Auto,
        "the base `auto` back"
    );
    assert!(!doc.animating());

    // closing: from its laid-out size
    doc.set_attribute(a, "class", "");
    frame(&mut doc, 200.0);
    frame(&mut doc, 225.0);
    assert_eq!(h(&doc), 60.0);
    // and reopening mid-way heads back to `auto` from where it is
    doc.set_attribute(a, "class", "open");
    frame(&mut doc, 225.0);
    assert_eq!(h(&doc), 60.0);
    frame(&mut doc, 275.0);
    assert_eq!(h(&doc), 70.0, "60 -> 80 over 100ms, half-way");
    // a restyle while heading to `auto` doesn't restart it
    doc.set_attribute(a, "data-x", "1");
    frame(&mut doc, 300.0);
    assert_eq!(h(&doc), 75.0);
    frame(&mut doc, 400.0);
    assert_eq!(h(&doc), 80.0);
}

/// Without `interpolate-size` `auto` doesn't animate; with it, the size
/// measured follows `box-sizing` (here the border box: padding counts).
#[test]
fn auto_needs_allow_keywords_and_follows_box_sizing() {
    let mut doc = transition_doc(
        "#a, #b { width: 20px; transition: width 100ms linear; padding: 0 10px;                   box-sizing: border-box }          #b { interpolate-size: allow-keywords }          #a.wide, #b.wide { width: auto }",
        "<div id=a>x</div><div id=b>y</div>",
    );
    let (a, b) = (doc.query("#a").unwrap(), doc.query("#b").unwrap());
    doc.set_attribute(a, "class", "wide");
    doc.set_attribute(b, "class", "wide");
    frame(&mut doc, 0.0);
    assert_eq!(
        doc.box_of(a).unwrap().w,
        300.0,
        "no keyword interpolation: at once"
    );
    assert_eq!(doc.box_of(b).unwrap().w, 20.0);
    frame(&mut doc, 50.0);
    assert_eq!(
        doc.box_of(b).unwrap().w,
        160.0,
        "20 -> 300 (the border box)"
    );
    frame(&mut doc, 100.0);
    assert_eq!(doc.box_of(b).unwrap().w, 300.0);
}

// --- @starting-style (ADR-0108) -------------------------------------------------

/// An element inserted with `@starting-style` transitions from its
/// starting values; without a matching rule it just appears.
#[test]
fn an_inserted_element_transitions_from_its_starting_style() {
    let mut doc = transition_doc(
        ".toast { opacity: 1; width: 100px; transition: opacity 100ms linear, width 100ms linear }          @starting-style { .toast { opacity: 0; width: 0px } }          .plain { opacity: 1; transition: opacity 100ms linear }",
        "<div id=box></div>",
    );
    let bx = doc.query("#box").unwrap();
    doc.set_inner_html(
        bx,
        "<div class=toast id=t>hi</div><div class=plain id=p>x</div>",
    );
    frame(&mut doc, 0.0);
    assert_eq!(opacity(&doc, "#t"), 0.0, "from its starting style");
    assert_eq!(opacity(&doc, "#p"), 1.0, "no @starting-style for it");
    frame(&mut doc, 50.0);
    assert!((opacity(&doc, "#t") - 0.5).abs() < 1e-4);
    let t = doc.query("#t").unwrap();
    assert_eq!(doc.box_of(t).unwrap().w, 50.0);
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#t"), 1.0);
    assert!(!doc.animating());
    // a later restyle doesn't start it again: it's shown now
    doc.set_attribute(t, "data-x", "1");
    frame(&mut doc, 110.0);
    assert_eq!(opacity(&doc, "#t"), 1.0);
}

/// Out of `display: none` (nested `@starting-style`), and back into it
/// with `allow-discrete` (ADR-0107): a dialog that fades both ways. On
/// load, an element with a starting style fades in too, as in browsers.
#[test]
fn shown_from_display_none_fades_in_and_out() {
    use rwg_css::properties::Display as D;
    let mut doc = transition_doc(
        "#d { display: none; opacity: 0;               transition: opacity 100ms linear, display 100ms allow-discrete }          #d.open { display: block; opacity: 1; @starting-style { opacity: 0 } }          #l { opacity: 1; transition: opacity 100ms linear }          @starting-style { #l { opacity: 0 } }",
        "<div id=d>dialog</div><div id=l>on load</div>",
    );
    assert_eq!(opacity(&doc, "#l"), 0.0, "fading in from the load");
    frame(&mut doc, 100.0);
    assert_eq!(opacity(&doc, "#l"), 1.0);

    let d = doc.query("#d").unwrap();
    doc.set_attribute(d, "class", "open");
    frame(&mut doc, 100.0);
    assert_eq!(doc.computed_style(d).unwrap().display, D::Block);
    assert_eq!(opacity(&doc, "#d"), 0.0);
    frame(&mut doc, 150.0);
    assert!((opacity(&doc, "#d") - 0.5).abs() < 1e-4);
    frame(&mut doc, 200.0);
    assert_eq!(opacity(&doc, "#d"), 1.0);

    doc.set_attribute(d, "class", "");
    frame(&mut doc, 200.0);
    frame(&mut doc, 250.0);
    assert_eq!(
        doc.computed_style(d).unwrap().display,
        D::Block,
        "fading out"
    );
    assert!((opacity(&doc, "#d") - 0.5).abs() < 1e-4);
    frame(&mut doc, 300.0);
    assert_eq!(doc.computed_style(d).unwrap().display, D::None);
}

/// Without `allow-discrete` `display: none` applies at once and cancels
/// the element's transitions (as before); with it, two shown values flip
/// half-way.
#[test]
fn display_without_allow_discrete_and_between_shown_values() {
    use rwg_css::properties::Display as D;
    let mut doc = transition_doc(
        "#b { opacity: 1; transition: opacity 100ms linear, display 100ms }          #b.hide { display: none; opacity: 0 }          #c { display: block; transition: display 100ms linear allow-discrete }          #c.flex { display: flex }",
        "<div id=b>x</div><div id=c>y</div>",
    );
    let (b, c) = (doc.query("#b").unwrap(), doc.query("#c").unwrap());
    doc.set_attribute(b, "class", "hide");
    doc.set_attribute(c, "class", "flex");
    frame(&mut doc, 0.0);
    assert_eq!(doc.computed_style(b).unwrap().display, D::None, "at once");
    frame(&mut doc, 40.0);
    assert_eq!(doc.computed_style(c).unwrap().display, D::Block);
    frame(&mut doc, 60.0);
    assert_eq!(doc.computed_style(c).unwrap().display, D::Flex);
}

/// An inherited property animated on the element itself repaints it: a
/// `caret-color` keyframe reaches the caret, though the restyle the frame
/// asks for sees no change for the element (ADR-0145).
#[test]
fn a_caret_color_keyframe_repaints_the_caret() {
    let mut doc = transition_doc(
        "@keyframes blink { 50% { caret-color: transparent } } \
         #t { caret-color: #ff0000 } \
         #t:focus { caret-animation: manual; animation: blink 1s step-end infinite }",
        "<input id=t value=abc>",
    );
    let t = doc.query("#t").unwrap();
    doc.set_animation_time(100.0);
    doc.set_focus(Some(t), true);
    frame(&mut doc, 100.0);
    assert_eq!(doc.next_timer_in(), Some(500.0));
    let caret = |doc: &Document| {
        doc.display_list().cmds().iter().find_map(|c| match c {
            DrawCmd::FillRect { rect, color, .. } | DrawCmd::BackgroundRect { rect, color, .. }
                if rect.w <= 1.5 =>
            {
                Some(color.a)
            }
            _ => None,
        })
    };
    assert_eq!(caret(&doc), Some(255));
    frame(&mut doc, 650.0);
    assert_eq!(caret(&doc), Some(0));
    frame(&mut doc, 1200.0);
    assert_eq!(caret(&doc), Some(255));

    // ADR-0150: a key in the off phase starts the blink over - on at once,
    // off half a period later
    frame(&mut doc, 1700.0);
    assert_eq!(caret(&doc), Some(0));
    doc.key_down(
        NamedKey::ArrowLeft,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    frame(&mut doc, 1700.0);
    assert_eq!(caret(&doc), Some(255), "on after a key");
    assert_eq!(doc.next_timer_in().map(f64::round), Some(500.0));
    frame(&mut doc, 2100.0);
    assert_eq!(caret(&doc), Some(255));
    frame(&mut doc, 2250.0);
    assert_eq!(caret(&doc), Some(0));
}

/// The restart is for `caret-animation: manual` and `caret-color` only: an
/// element's other animations, and a caret the engine blinks, go on as
/// they were (ADR-0150).
#[test]
fn a_key_restarts_only_caret_keyframes() {
    let mut doc = transition_doc(
        "@keyframes blink { 50% { caret-color: transparent } }          @keyframes glow { to { opacity: 0 } }          #t { caret-color: #ff0000; caret-animation: manual;               animation: blink 1s step-end infinite, glow 1s linear infinite }",
        "<input id=t value=abc>",
    );
    let t = doc.query("#t").unwrap();
    doc.set_focus(Some(t), true);
    frame(&mut doc, 300.0);
    doc.key_down(
        NamedKey::ArrowLeft,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    frame(&mut doc, 300.0);
    // `glow` went on: 30% of the way
    assert!(
        (opacity(&doc, "#t") - 0.7).abs() < 0.01,
        "{}",
        opacity(&doc, "#t")
    );
}

/// Every animatable property: a value an animation writes is the value the
/// style then reads - so a frame's animated value reaches layout and paint
/// for each of them (ADR-0094 ... ADR-0097).
#[test]
fn every_animatable_property_takes_the_value_an_animation_writes() {
    let doc = transition_doc(
        "#s { color: #102030; background-color: #203040; \
              border: 3px solid #304050; border-top-color: #405060; \
              border-right-color: #506070; border-bottom-color: #607080; \
              border-left-color: #708090; outline: 2px solid #8090a0; \
              outline-offset: 3px; scrollbar-color: #111111 #222222; \
              caret-color: #333333; transform: translate(4px, 5px); \
              box-shadow: 1px 2px 3px #444444; border-radius: 6px 7px 8px 9px; \
              visibility: hidden; width: 40px; height: 30px; min-width: 5px; \
              min-height: 6px; max-width: 400px; max-height: 300px; \
              margin: 1px 2px 3px 4px; padding: 5px 6px 7px 8px; \
              position: relative; top: 1px; right: 2px; bottom: 3px; left: 4px; \
              flex-grow: 2; flex-shrink: 3; flex-basis: 50px; row-gap: 7px; \
              column-gap: 8px; font-size: 17px; font-weight: 700; \
              letter-spacing: 2px; line-height: 21px; text-indent: 9px; \
              opacity: 0.5; display: inline-block }",
        "<div id=s>x</div>",
    );
    let styled = doc.computed_style(doc.query("#s").unwrap()).unwrap();
    for prop in crate::animation::AnimProp::ALL {
        let v = prop.get(&styled);
        let mut cs = rwg_css::ComputedStyle::initial();
        prop.set(&mut cs, v.clone());
        assert_eq!(prop.get(&cs), v, "{prop:?}");
    }
}

/// A keyframe that restates the element's own value is still a keyframe:
/// the value holds there instead of being interpolated across it - for
/// each kind of property a keyframe can name.
#[test]
fn a_keyframe_restating_the_base_value_holds_it() {
    let props = [
        ("opacity", "1", "0"),
        ("color", "#000000", "#ffffff"),
        ("background-color", "#000000", "#ffffff"),
        ("border-top-color", "#000000", "#ffffff"),
        ("border-left-color", "#000000", "#ffffff"),
        ("outline-color", "#000000", "#ffffff"),
        ("outline-width", "0px", "20px"),
        ("outline-offset", "0px", "20px"),
        ("caret-color", "#000000", "#ffffff"),
        ("width", "10px", "50px"),
        ("height", "10px", "50px"),
        ("min-width", "0px", "40px"),
        ("max-height", "100px", "20px"),
        ("margin-left", "0px", "40px"),
        ("padding-right", "0px", "40px"),
        ("left", "0px", "40px"),
        ("border-bottom-width", "0px", "20px"),
        ("flex-grow", "0", "4"),
        ("row-gap", "0px", "40px"),
        ("font-size", "10px", "30px"),
        ("letter-spacing", "0px", "8px"),
        ("text-indent", "0px", "40px"),
        ("line-height", "10px", "30px"),
        ("border-radius", "0px", "20px"),
        ("transform", "translateX(0px)", "translateX(40px)"),
    ];
    for (p, base, to) in props {
        let mut doc = transition_doc(
            &format!(
                "@keyframes k {{ 50% {{ {p}: {base} }} to {{ {p}: {to} }} }} \
                 #a {{ {p}: {base}; position: relative; border-style: solid; \
                       outline-style: solid; animation: k 100ms linear }} \
                 #b {{ {p}: {base}; position: relative; border-style: solid; \
                       outline-style: solid; }}"
            ),
            "<div id=a>x</div><div id=b>x</div>",
        );
        frame(&mut doc, 25.0);
        let a = doc.computed_style(doc.query("#a").unwrap()).unwrap();
        let b = doc.computed_style(doc.query("#b").unwrap()).unwrap();
        let prop = crate::animation::AnimProp::ALL
            .into_iter()
            .find(|x| x.names()[0] == p)
            .unwrap_or_else(|| panic!("{p} is animatable"));
        assert_eq!(prop.get(&a), prop.get(&b), "{p} holds its base until 50%");
    }
}

/// Lengths interpolate in the same unit (em, rem, vw, ...), and px with %
/// through a `calc()`; `line-height` lengths too (ADR-0096).
#[test]
fn lengths_interpolate_per_unit_and_mixed() {
    let mut doc = transition_doc(
        "html { font-size: 10px } body { margin: 0 } \
         #e { width: 2em; transition: width 100ms linear } #e.on { width: 4em } \
         #r { width: 2rem; transition: width 100ms linear } #r.on { width: 6rem } \
         #v { width: 10vw; transition: width 100ms linear } #v.on { width: 20vw } \
         #m { width: 100px; transition: width 100ms linear } #m.on { width: 50% } \
         #l { line-height: 10px; transition: line-height 100ms linear } #l.on { line-height: 30px }",
        "<div id=e></div><div id=r></div><div id=v></div><div id=m></div><div id=l>x</div>",
    );
    for id in ['e', 'r', 'v', 'm', 'l'] {
        let n = doc.query(&format!("#{id}")).unwrap();
        doc.set_attribute(n, "class", "on");
    }
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let w = |doc: &Document, id: &str| doc.box_of(doc.query(id).unwrap()).unwrap().w;
    // body is 300px wide; font-size 10px everywhere
    assert!((w(&doc, "#e") - 30.0).abs() < 0.5, "em: {}", w(&doc, "#e"));
    assert!((w(&doc, "#r") - 40.0).abs() < 0.5, "rem: {}", w(&doc, "#r"));
    assert!((w(&doc, "#v") - 45.0).abs() < 0.5, "vw: {}", w(&doc, "#v"));
    // 100px -> 150px (50% of 300): half way through a px/% calc
    assert!(
        (w(&doc, "#m") - 125.0).abs() < 0.5,
        "px->%: {}",
        w(&doc, "#m")
    );
    let l = doc.computed_style(doc.query("#l").unwrap()).unwrap();
    assert_eq!(l.line_height_px(), 20.0);
}
