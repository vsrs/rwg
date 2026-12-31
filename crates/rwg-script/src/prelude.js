// rwg-script prelude - wraps the native __rwg_* globals in a DOM-ish surface.
// Loaded once at engine start. Keep it small and dependency-free.

"use strict";

const __els = new Map();  // nid -> Element  (identity cache)
const __regs = new Map(); // nid -> [{t, fn, capture, lid}]  (for removeEventListener by identity)
const __rwgListenerNodes = new Map(); // lid -> nid, including pending once callbacks
const __rwgEmptyNames = Object.freeze([]);
// The weak index preserves externally held views; only the recent working
// set is strongly pinned. Neither index captures an Element wrapper.
class __rwgViewCache {
  constructor(limit) {
    this.limit = limit;
    this.index = new WeakMap();
    this.strong = new Map(); // view -> nid, in access order
    this.byNode = new Map(); // nid -> Set<view>, bounded by strong.size
  }
  get(el, kind, make) {
    const nid = el.nid;
    let entry = this.index.get(el);
    if (entry && entry.nid !== nid) {
      this.unpin(entry.style && entry.style.deref());
      this.unpin(entry.dataset && entry.dataset.deref());
      this.index.delete(el);
      entry = null;
    }
    let view = entry && entry[kind] && entry[kind].deref();
    if (!view) {
      view = make(nid);
      if (!entry) {
        entry = { nid, style: null, dataset: null };
        this.index.set(el, entry);
      }
      entry[kind] = new WeakRef(view);
    }
    this.pin(view, nid);
    return view;
  }
  pin(view, nid) {
    if (this.limit === 0) return;
    if (this.strong.delete(view)) {
      this.strong.set(view, nid);
      return;
    }
    this.strong.set(view, nid);
    let group = this.byNode.get(nid);
    if (!group) { group = new Set(); this.byNode.set(nid, group); }
    group.add(view);
    if (this.strong.size > this.limit) this.unpin(this.strong.keys().next().value);
  }
  unpin(view) {
    const nid = this.strong.get(view);
    if (!this.strong.delete(view)) return;
    const group = this.byNode.get(nid);
    group.delete(view);
    if (!group.size) this.byNode.delete(nid);
  }
  drop(nid, el) {
    const group = this.byNode.get(nid);
    if (group) for (const view of group) this.strong.delete(view);
    this.byNode.delete(nid);
    if (el) this.index.delete(el);
  }
  clear() {
    this.strong.clear();
    this.byNode.clear();
    this.index = new WeakMap();
  }
}
const __rwgViews = new __rwgViewCache(256);
const __rwgComponentAttached = Symbol("rwgComponentAttached");
const __rwgDetachingComponents = new WeakSet();
// Node-specific constructors and pending inputs; never resolve JSX by name.
const __rwgJsxComponents = new Map();
// Attribute names authored by the last vnode, not runtime DOM state (for
// example an Edit's value attribute). Reuse applyProps' existing seen Set.
const __rwgDomProps = new Map();
globalThis.__rwgDropNode = function (nid) {
  const regs = __regs.get(nid);
  if (regs) {
    for (const r of regs) __rwgListenerNodes.delete(r.lid);
    __regs.delete(nid);
  }
// #if textarea
  __hl.delete(nid);
// #endif

  __native.delete(nid);
  __rwgJsxComponents.delete(nid);
  __rwgDomProps.delete(nid);
  const el = __els.get(nid);
  __rwgViews.drop(nid, el);
  // A wrapper retained by page code must lose methods/properties supplied by
  // behaviors even after it leaves the identity cache.
  if (el && el[__nativeOwn]) __rwgApplyNative(el, nid);
  // Script components keep their identity until the deferred detached()
  // lifecycle call. Ordinary wrappers have no lifecycle and leave at once.
  if (el && __rwgComponentAttached in el) el[__rwgComponentAttached] = false;
  else __els.delete(nid);
};
globalThis.__rwgResetPageSubscriptions = function () {
  __regs.clear();
  __rwgListenerNodes.clear();
  __rwgViews.clear();
  // References held by page code can outlive the identity cache. Retire the
  // instances before a replacement DOM reuses the old page's node handles.
  for (const el of __els.values()) {
    el[__rwgComponentAttached] = false;
  }
  __els.clear();
  __rwgJsxComponents.clear();
  __rwgDomProps.clear();
// #if textarea
  __hl.clear();
// #endif

  __native.clear();
// #if textarea
  __early.clear();
// #endif

  __timers.clear();
  __frames = [];
  __anims.clear();
  __mutObservers.clear();
  __resizeObservers.clear();
};

class Element {
  constructor(nid) { this.nid = nid; }

  get tagName()      { return __rwg_tag(this.nid) || ""; }
  get nodeName()     { return this.tagName.toUpperCase(); }
  // `<html>`'s parent is the document: its node, not an element (ADR-0161)
  get parentElement(){ const p = __rwg_parent(this.nid); return p === __rwg_documentNode() ? null : __rwg_makeElement(p); }
  get parentNode()   { return __rwg_makeElement(__rwg_parent(this.nid)); }

  get children() {
    return __rwg_children(this.nid).map(__rwg_makeElement).filter(Boolean);
  }
  get firstElementChild() { return __rwg_makeElement(__rwg_firstElementChild(this.nid)); }
  get lastElementChild() { return __rwg_makeElement(__rwg_related(this.nid, "last")); }
  get nextElementSibling() { return __rwg_makeElement(__rwg_related(this.nid, "next")); }
  get previousElementSibling() { return __rwg_makeElement(__rwg_related(this.nid, "previous")); }
  get childElementCount() { return __rwg_metric(this.nid, "children"); }
  get isConnected() { return !!__rwg_metric(this.nid, "connected"); }

  get textContent()  { return __rwg_text(this.nid); }
  set textContent(v) { __rwg_setText(this.nid, String(v)); }
  get innerText()    { return __rwg_text(this.nid); }
  set innerText(v)   { __rwg_setText(this.nid, String(v)); }

  get innerHTML()  { return __rwg_innerHTML(this.nid); }
  set innerHTML(v) { __rwg_setHTML(this.nid, String(v)); }
  get outerHTML()  { return __rwg_outerHTML(this.nid); }

  getAttribute(name)    { return __rwg_getAttr(this.nid, String(name)); }
  setAttribute(name, v) { __rwg_setAttr(this.nid, String(name), String(v)); }
  removeAttribute(name) { __rwg_removeAttr(this.nid, String(name)); }
  hasAttribute(name)    { return this.getAttribute(name) != null; }
  getAttributeNames()   { return __rwg_attrNames(this.nid); }
  toggleAttribute(name, force) {
    name = String(name);
    const present = this.hasAttribute(name);
    const on = force === undefined ? !present : !!force;
    if (on !== present) {
      if (on) this.setAttribute(name, "");
      else this.removeAttribute(name);
    }
    return on;
  }
  get hidden() { return this.hasAttribute("hidden"); }
  set hidden(v) { this.toggleAttribute("hidden", !!v); }
  get disabled() { return this.hasAttribute("disabled"); }
  set disabled(v) { this.toggleAttribute("disabled", !!v); }
  get readOnly() { return this.hasAttribute("readonly"); }
  set readOnly(v) { this.toggleAttribute("readonly", !!v); }
  get tabIndex() { return __rwg_metric(this.nid, "tabIndex"); }
  set tabIndex(v) { this.setAttribute("tabindex", v | 0); }
  get title() { return this.getAttribute("title") ?? ""; }
  set title(v) { this.setAttribute("title", v); }
  get name() { return this.getAttribute("name") ?? ""; }
  set name(v) {
    // A JSX component can keep a local name (including in detached()
    // after its host node is gone). Its inputs are not DOM attributes.
    if (__rwgJsxComponents.has(this.nid)) {
      Object.defineProperty(this, "name", { value: v, writable: true, enumerable: true, configurable: true });
    } else this.setAttribute("name", v);
  }
  get placeholder() { return this.getAttribute("placeholder") ?? ""; }
  set placeholder(v) { this.setAttribute("placeholder", v); }
  get src() { return __rwg_sourceURL(this.nid) || this.getAttribute("src") || ""; }
  set src(v) { this.setAttribute("src", v); }
  get currentSrc() { return __rwg_sourceURL(this.nid); }
  get naturalWidth() { return __rwg_metric(this.nid, "naturalWidth"); }
  get naturalHeight() { return __rwg_metric(this.nid, "naturalHeight"); }
  get complete() { return !!__rwg_metric(this.nid, "complete"); }

  get classList() {
    const nid = this.nid;
    const list = __rwg_classList(nid);
    list.add      = (...cs) => { for (const c of cs) __rwg_setClass(nid, String(c), true); };
    list.remove   = (...cs) => { for (const c of cs) __rwg_setClass(nid, String(c), false); };
    // as the DOM's: `force` sets it on or off; the answer is whether it's on
    list.toggle   = (c, force) => {
      c = String(c);
      const on = force === undefined ? __rwg_classList(nid).indexOf(c) < 0 : !!force;
      __rwg_setClass(nid, c, on);
      return on;
    };
    list.contains = (c) => __rwg_classList(nid).indexOf(String(c)) >= 0;
    return list;
  }
  get className()  { return __rwg_classList(this.nid).join(" "); }
  set className(v) {
    const want = String(v).split(/\s+/).filter(Boolean);
    for (const c of __rwg_classList(this.nid)) __rwg_setClass(this.nid, c, false);
    for (const c of want) __rwg_setClass(this.nid, c, true);
  }

  // after this script turn (ADR-0181); a ring if the last input was a key
  focus() { __rwg_focus(this.nid, true); }
  blur()  { __rwg_focus(this.nid, false); }

  // the `style` attribute as declarations (ADR-0178)
  get style()  { return __rwgViews.get(this, "style", __rwgStyle); }
  set style(v) { __rwgViews.get(this, "style", __rwgStyle).cssText = v; }

  get id()  { return __rwg_getAttr(this.nid, "id") || ""; }
  set id(v) { __rwg_setAttr(this.nid, "id", String(v)); }

  // dynamic pseudo-states (:name)
  state(name, on) {
    if (on === undefined) return __rwg_hasState(this.nid, String(name));
    __rwg_setState(this.nid, String(name), !!on);
  }

  querySelector(sel)    { sel = String(sel); return __rwg_makeElement(__rwgSel(__rwg_query(this.nid, sel), sel)); }
  querySelectorAll(sel) { sel = String(sel); return __rwgSel(__rwg_queryAll(this.nid, sel), sel).map(__rwg_makeElement).filter(Boolean); }
  closest(sel)          { sel = String(sel); return __rwg_makeElement(__rwgSel(__rwg_closest(this.nid, sel), sel)); }
  closePopup()          { return __rwg_closePopup(this.nid); }
  matches(sel)          { sel = String(sel); return __rwgSel(__rwg_matches(this.nid, sel), sel); }
  $(sel)                { return this.querySelector(sel); }
  $$(sel)               { return this.querySelectorAll(sel); }

  appendChild(child)  { __rwg_append(this.nid, child.nid); return child; }
  append(...nodes)    { for (const n of nodes) __rwg_append(this.nid, n.nid); }
  insertBefore(child, ref) {
    __rwg_insertBefore(this.nid, child.nid, ref ? ref.nid : 0);
    return child;
  }
  remove()            { __rwg_remove(this.nid); }

  // Reconcile this element's content to match `vnode` (ADR-0035 step B). The
  // render root becomes this element's children: a lone element vnode is one
  // child, an array is many, a string / null sets (or clears) the text. See
  // `__rwg_reconcileKids`.
  //
  // An element marked `controlTarget` in the render becomes the control
  // this element stands for (ADR-0134): focusing it, a `<label for>`
  // naming it and an access key on it reach that element. One per render;
  // none drops the link the previous render made.
  patch(vnode) {
    const list = [];
    __rwg_pushKid(list, vnode);
    const outer = __rwgTargets;
    __rwgTargets = [];
    let found;
    try { __rwg_reconcileKids(this.nid, list); }
    finally { found = __rwgTargets; __rwgTargets = outer; }
    if (found.length || this[__rwgHasTarget]) {
      if (found.length > 1) {
        console.log("rwg: <" + this.tagName + "> render() marks " + found.length +
          " controlTarget elements; the first one is used");
      }
      __rwg_setControlTarget(this.nid, found.length ? found[0] : 0);
      this[__rwgHasTarget] = found.length > 0;
    }
    return this;
  }

  // Composite controls (ADR-0134). With `disabledScope` set, this
  // element's `disabled` also disables the form controls inside it, as a
  // `<fieldset disabled>` does - at once, before any re-render. A
  // component class turns it on with `static disabledScope = true`.
  // `el.matches(":disabled")` is the effective state, in JS as in CSS.
  get disabledScope()  { return __rwg_disabledScope(this.nid); }
  set disabledScope(v) { __rwg_setDisabledScope(this.nid, !!v); }
  // The control this element stands for (see `patch`), or null.
  get controlTarget()  { return __rwg_makeElement(__rwg_controlTarget(this.nid)); }

  // Reactor update (ADR-0035/0317). Object patches assign differing own
  // enumerable fields and request render only on change. Without an object,
  // explicitly request render. Pending requests coalesce; a no-op patch does
  // not cancel one. Object identity is shallow: invalidate nested mutations
  // explicitly. componentDidUpdate() follows a successful local patch.
  componentUpdate(newdata) {
    if (newdata && typeof newdata === "object") {
      let changed = false;
      for (const key of Reflect.ownKeys(newdata)) {
        if (!Object.prototype.propertyIsEnumerable.call(newdata, key)) continue;
        const value = newdata[key];
        if (Object.is(this[key], value)) continue;
        this[key] = value;
        changed = true;
      }
      if (!changed) return;
    }
    if (this.__rwgUpdatePending) return;
    this.__rwgUpdatePending = true;
    Promise.resolve().then(() => {
      this.__rwgUpdatePending = false;
      if (this[__rwgComponentAttached] === false) return;
      if (typeof this.render !== "function") return;
      // An earlier job can free this host before the deferred detach/cache
      // cleanup runs. Do not render into that gap or allocate orphan nodes.
      if (!__rwg_nodeAlive(this.nid)) return;
      try {
        this.patch(this.render());
        if (typeof this.componentDidUpdate === "function") this.componentDidUpdate();
      } catch (e) {
        console.log("rwg: componentUpdate render() threw:", e);
      }
    });
  }

  addEventListener(type, fn, opts) {
    // opts may be a boolean (legacy `useCapture`) or { once, capture, passive }
    const once = !!(opts && typeof opts === "object" && opts.once);
    const capture = opts === true || !!(opts && typeof opts === "object" && opts.capture);
    const t = __rwg_eventName(String(type));
    // a passive listener can't cancel the event (ADR-0163)
    const run = opts && typeof opts === "object" && opts.passive
      ? function (e) {
          // the event object is shared with the other listeners: put it back
          const pd = e.preventDefault;
          e.preventDefault = () => {};
          try { return fn.call(this, e); } finally { e.preventDefault = pd; }
        }
      : fn;
    const execute = once && typeof run === "function" ? function (e) {
      __rwgForgetListener(lid);
      return run.call(this, e);
    } : run;
    const lid = __rwg_on(this.nid, t, execute, once, capture);
    let arr = __regs.get(this.nid);
    if (!arr) { arr = []; __regs.set(this.nid, arr); }
    arr.push({ t, fn, capture, lid });
    __rwgListenerNodes.set(lid, this.nid);
    return lid;
  }
  removeEventListener(type, fn, opts) {
    const arr = __regs.get(this.nid);
    if (!arr) return;
    const t = __rwg_eventName(String(type));
    const capture = opts === true || !!(opts && typeof opts === "object" && opts.capture);
    for (let i = arr.length - 1; i >= 0; i--) {
      if (arr[i].t === t && arr[i].fn === fn && arr[i].capture === capture) {
        __rwg_off(arr[i].lid);
        __rwgListenerNodes.delete(arr[i].lid);
        arr.splice(i, 1);
      }
    }
    if (!arr.length) __regs.delete(this.nid);
  }
  on(type, selector, handler, opts) {
    if (typeof selector === "function") return this.addEventListener(type, selector, handler);
    if (typeof selector !== "string" || typeof handler !== "function") {
      throw new TypeError("on expects a callback, or a selector and callback");
    }
    __rwgSel(null, selector);
    const scope = this;
    const once = !!(opts && typeof opts === "object" && opts.once);
    const options = once ? Object.assign({}, opts, {once:false}) : opts;
    const lid = this.addEventListener(type, function(event) {
      const matched = __rwgDelegatedTarget(scope, event, selector);
      if (!matched) return;
      if (once) scope.off(lid);
      return handler.call(matched, event);
    }, options);
    return lid;
  }
  once(type, fn)      { return this.addEventListener(type, fn, { once: true }); }
  off(lid) {
    __rwg_off(lid);
    __rwgForgetListener(lid);
  }

  // geometry and style as of the last frame (ADR-0163)
  getBoundingClientRect() {
    const [x, y, width, height] = __rwg_clientRect(this.nid);
    const r = { x: x || 0, y: y || 0, width: width || 0, height: height || 0 };
    r.left = r.x; r.top = r.y; r.right = r.x + r.width; r.bottom = r.y + r.height;
    return r;
  }
  get offsetWidth()  { return Math.round(__rwg_clientRect(this.nid)[2] || 0); }
  get offsetHeight() { return Math.round(__rwg_clientRect(this.nid)[3] || 0); }
  get offsetParent() { return __rwg_makeElement(__rwg_related(this.nid, "offsetParent")); }
  get offsetLeft() { return Math.round(__rwg_metric(this.nid, "offsetLeft")); }
  get offsetTop() { return Math.round(__rwg_metric(this.nid, "offsetTop")); }
  get clientWidth() { return Math.round(__rwg_metric(this.nid, "clientWidth")); }
  get clientHeight() { return Math.round(__rwg_metric(this.nid, "clientHeight")); }
  get clientTop() { return Math.round(__rwg_metric(this.nid, "clientTop")); }
  get clientLeft() { return Math.round(__rwg_metric(this.nid, "clientLeft")); }
  get scrollWidth() { return Math.round(__rwg_metric(this.nid, "scrollWidth")); }
  get scrollHeight() { return Math.round(__rwg_metric(this.nid, "scrollHeight")); }
  // `data-*` attributes by camelCase name (ADR-0163)
  get dataset() {
    return __rwgViews.get(this, "dataset", __rwgDataset);
  }

  // scrolling (ADR-0101): offsets read live; `behavior` "smooth" /
  // "instant" / "auto" (the container's `scroll-behavior`)
  get scrollLeft() { return __rwg_scrollPos(this.nid)[0]; }
  get scrollTop()  { return __rwg_scrollPos(this.nid)[1]; }
  set scrollLeft(v) { __rwg_scroll(this.nid, Number(v), this.scrollTop, false, "instant"); }
  set scrollTop(v)  { __rwg_scroll(this.nid, this.scrollLeft, Number(v), false, "instant"); }
  scrollTo(a, b)    { __rwg_scrollCall(this.nid, false, a, b); }
  scrollBy(a, b)    { __rwg_scrollCall(this.nid, true, a, b); }
  scrollIntoView(opts) {
    const b = opts && typeof opts === "object" ? opts.behavior : undefined;
    __rwg_scrollIntoView(this.nid, String(b || "auto"));
  }

  // Web Animations (ADR-0102): keyframes as an array of objects or
  // property-indexed; options a duration in ms or { duration, delay,
  // easing, iterations, direction, fill }
  animate(keyframes, options) { return __rwg_animateOn(this, keyframes, options); }
  getAnimations() {
    return [...__anims.values()].filter(a => a.effect.target.nid === this.nid && a._live());
  }

  // A view transition on this element (ADR-0098): snapshot it, run
  // `update`, animate to the result. `opts`: { effect: "blend" |
  // "slide-left" | ..., duration: ms, ease: "ease" | ... }; or one object
  // with `update` in it, as browsers take.
  startViewTransition(update, opts) { return __rwg_viewTransition(this.nid, update, opts); }

  // A method of an attached native behavior (ADR-0132) - synchronous, on
  // this thread. Throws a TypeError when no behavior handles `method`, an
  // Error with the native message when it fails.
  invoke(method, ...args) {
    const name = String(method);
    const r = __rwg_invoke(name, this.nid, ...args);
    if (r === undefined) {
      throw new TypeError("no native method '" + name + "' on <" + this.tagName + ">");
    }
    if (r[0] === "!") throw new Error(r.slice(1));
    return r.length > 1 ? JSON.parse(r.slice(1)) : undefined;
  }

  // Fire `ev` (an `Event`) through the engine's capture / target / bubble walk
  // rooted at this element. **Deferred** - it runs on the next drain, not
  // synchronously (the script host reaches `DocInner`, a full dispatch needs
  // `Document`); returns `true` optimistically. `ev.detail` (JSON-able) rides
  // along to the listeners as `event.detail` / `event.data`.
  dispatchEvent(ev) {
    const detail = ev && (ev.detail !== undefined ? ev.detail : ev.data);
    let json = "null";
    try { json = JSON.stringify(detail ?? null); } catch (_) {}
    __rwg_dispatch(this.nid, String(ev && ev.type), ev ? ev.bubbles !== false : true,
                   ev ? ev.cancelable !== false : true, json);
    return true;
  }

  // `post`: run `x` on the next event cycle. A function is called; an
  // `Event` is dispatched (via `dispatchEvent`). Collapses re-entrancy.
  post(x) {
    Promise.resolve().then(() => {
      try {
        if (typeof x === "function") x.call(this);
        else if (x) this.dispatchEvent(x);
      } catch (e) { console.log("rwg: post() threw:", e); }
    });
  }

  // `value` is the `value` attribute. The `edit` behaviour (ADR-0038) mirrors
  // its live buffer there on every keystroke, so this reads back typed text;
  // the setter re-syncs that buffer through `attributeChanged`.
  //
  // A `<textarea>` keeps its text in its behavior (ADR-0141). Once that
  // attaches, `value`, `selectionStart` / `End` / `Direction` and `version`
  // are the behavior's own properties on the element (ADR-0166), and this
  // getter isn't reached. But behaviors attach in a pump: a page's
  // `<script>`s run before the first one (in `load_html`), and a textarea
  // a script creates waits for the next. In that window this getter
  // answers what the behavior will start from: the `value` attribute if
  // one was set (the setter writes it, the behavior takes it on attach),
  // else the element's text. A plain attribute read would give "": a
  // `<textarea>` has no `value` attribute.
  get value() {
    if (__rwg_tag(this.nid) === "textarea") {
      const v = __rwg_getAttr(this.nid, "value");
      return v == null ? this.textContent : v;
    }
    return __rwg_getAttr(this.nid, "value") || "";
  }
  set value(v) {
    __rwg_setAttr(this.nid, "value", String(v));
  }
  // A checkbox's / radio's `checked` and `indeterminate` come from its
  // behavior (ADR-0166) once it attaches; a page's own `<script>` runs
  // before that. Until then these stand in: the attribute the behavior
  // starts from (ADR-0056).
  get checked() { return __rwg_getAttr(this.nid, "checked") != null; }
  set checked(v) {
    if (v) __rwg_setAttr(this.nid, "checked", ""); else __rwg_removeAttr(this.nid, "checked");
  }
  get indeterminate() { return __rwg_getAttr(this.nid, "indeterminate") != null; }
  set indeterminate(v) {
    if (v) __rwg_setAttr(this.nid, "indeterminate", ""); else __rwg_removeAttr(this.nid, "indeterminate");
  }
// #if textarea
  // A mark's widget may be an element or a JSX vnode (ADR-0141 section 6): the
  // vnode is mounted into a fresh `<rwg-widget>`; either goes to the engine
  // as its node id, placed in the text (ADR-0140).
  setMarks(layer, version, marks) {
    const el = (w) => {
      if (__rwg_isVNode(w)) {
        const box = document.createElement("rwg-widget");
        box.patch(w);
        return { nid: box.nid };
      }
      return w instanceof Element ? { nid: w.nid } : w;
    };
    const list = (marks || []).map((m) => (m && m.widget != null ? Object.assign({}, m, { widget: el(m.widget) }) : m));
    if (__rwg_invoke("version", this.nid) === undefined) {
      // no behavior yet (a page script runs before it attaches): later
      if (!__early.has(this.nid)) __early.set(this.nid, []);
      __early.get(this.nid).push([layer, version, list]);
      return undefined;
    }
    return this.invoke("setMarks", layer, version, list);
  }
// #endif

  // a text field's overwrite mode (Insert), its `:overwrite` state (ADR-0143)
  get overwrite()  { return __rwg_hasState(this.nid, "overwrite"); }
  set overwrite(v) { __rwg_setState(this.nid, "overwrite", !!v); }
// #if textarea
  // A `<textarea>`'s highlighter (ADR-0141 section 5): `(text, state) => ({ runs:
  // [[from, to, "classes", tip?]], line: "classes", state })`, offsets in
  // UTF-16 units, `state` any JSON value carried to the next line.
  get highlighter() { return __hl.get(this.nid) || null; }
  set highlighter(f) {
    if (typeof f === "function") __hl.set(this.nid, f); else __hl.delete(this.nid);
    __rwg_invoke("setScriptHighlighter", this.nid, typeof f === "function");
  }
// #endif


  // DOM `contains` - self-inclusive, walks parents.
  contains(other) {
    if (!other) return false;
    let n = other.nid;
    while (n) { if (n === this.nid) return true; n = __rwg_parent(n); }
    return false;
  }
}

function __rwgForgetListener(lid) {
  const nid = __rwgListenerNodes.get(lid);
  if (nid === undefined) return;
  __rwgListenerNodes.delete(lid);
  const arr = __regs.get(nid);
  if (!arr) return;
  const i = arr.findIndex(r => r.lid === lid);
  if (i >= 0) arr.splice(i, 1);
  if (!arr.length) __regs.delete(nid);
}

const __rwgViewNode = Symbol("rwg.viewNode");
const __rwgDatasetHandler = {
    get: (t, k) => typeof k === "string" ? (__rwg_dataGet(t[__rwgViewNode], k) ?? undefined) : undefined,
    set: (t, k, v) => { __rwg_dataSet(t[__rwgViewNode], String(k), String(v)); return true; },
    has: (t, k) => typeof k === "string" && __rwg_dataHas(t[__rwgViewNode], k),
    deleteProperty: (t, k) => { __rwg_dataDelete(t[__rwgViewNode], String(k)); return true; },
    ownKeys: t => __rwg_dataKeys(t[__rwgViewNode]),
    getOwnPropertyDescriptor: (t, k) => {
      const v = typeof k === "string" ? __rwg_dataGet(t[__rwgViewNode], k) : null;
      return v == null ? undefined : { value: v, writable: true, enumerable: true, configurable: true };
    },
};
function __rwgDataset(nid) {
  return new Proxy({[__rwgViewNode]: nid}, __rwgDatasetHandler);
}

// A minimal `Event` for script-authored events (`new Event("do-search",
// { data })`). Arbitrary options become own properties; `detail` / `data`
// are aliased.
class Event {
  constructor(type, opts) {
    opts = opts || {};
    Object.assign(this, opts);
    this.type = __rwg_eventName(String(type));
    this.bubbles = opts.bubbles !== false;
    this.cancelable = opts.cancelable !== false;
    const d = opts.detail !== undefined ? opts.detail
            : (opts.data !== undefined ? opts.data : null);
    this.detail = d;
    this.data = d;
    this.defaultPrevented = false;
    this.target = null;
    this.currentTarget = null;
  }
  preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
  stopPropagation() { this.__stop = true; }
  stopImmediatePropagation() { this.__stop = true; this.__stopNow = true; }
}
globalThis.Event = Event;

// A search that found nothing may have had a selector that doesn't parse:
// that throws a SyntaxError, as in browsers (ADR-0164). Additional validation
// runs only on a miss, unless the valid string is still in the bounded set.
// This caches no AST or results; the host query still parses each call.
const __validSelectors = new Set();
function __rwgSel(result, sel) {
  const miss = !result || (Array.isArray(result) && result.length === 0);
  if (miss && !__validSelectors.has(sel)) {
    const err = __rwg_selectorError(sel);
    if (err) throw new SyntaxError(err);
    if (__validSelectors.size > 256) __validSelectors.clear();
    __validSelectors.add(sel);
  }
  return result;
}

globalThis.__rwg_makeElement = function (nid) {
  if (!nid) return null;
  let e = __els.get(nid);
  if (!e) {
    // the document node is the `document` object (ADR-0161): what a
    // listener on it sees as `currentTarget`, `<html>`'s `parentNode`
    if (nid === __rwg_documentNode()) return document;
    e = new Element(nid); __els.set(nid, e); __rwgApplyNative(e, nid);
  }
  return e;
};

// Native methods declared by a node's behaviors (ADR-0132): nid -> names.
// Each becomes an own, non-enumerable method of the node's wrapper calling
// `invoke`, unless the wrapper already has the name (DOM API, a component's
// member, an earlier name) or it is `then` (a wrapper must never look like
// a promise).
// #if textarea
// textarea highlighters by node (ADR-0141 section 5); the engine sends batches of
// lines with the state the line before them ended in
const __hl = new Map();
globalThis.__rwgHighlight = function (nid, stateJson, texts) {
  const f = __hl.get(nid);
  let state = JSON.parse(stateJson);
  const out = [];
  for (const t of texts) {
    let r = {};
    if (f) {
      try { r = f(t, state) || {}; } catch (e) { console.log("rwg: highlighter threw:", e); }
    }
    state = r.state === undefined ? null : r.state;
    const runs = (r.runs || []).map((x) => Array.isArray(x)
      ? [x[0], x[1], String(x[2]), x[3] == null ? null : String(x[3])]
      : [x.from, x.to, String(x.class), x.tip == null ? null : String(x.tip)]);
    // widgets: [from, to, "class", "text"?] - `from == to` inserts one
    const widgets = (r.widgets || []).map((w) => [w[0], w[1], String(w[2]), w[3] == null ? null : String(w[3])]);
    out.push([runs, r.line == null ? null : String(r.line), JSON.stringify(state), widgets]);
  }
  return out;
};
// #endif


const __native = new Map();
const __nativeOwn = Symbol("rwg.native");
// Where `n` is defined on `e`: a script component's own members win over
// a native property, the `Element` API's don't (ADR-0166).
function __rwgOwnMember(e, n) {
  for (let o = e; o && o !== Element.prototype; o = Object.getPrototypeOf(o)) {
    if (Object.prototype.hasOwnProperty.call(o, n)) return true;
  }
  return false;
}
function __rwgApplyNative(e, nid) {
  for (const n of e[__nativeOwn] || []) delete e[n];
  const put = [];
  for (const entry of __native.get(nid) || []) {
    // a property: ".name" read-only, ":name" writable (ADR-0166)
    if (entry[0] === "." || entry[0] === ":") {
      const n = entry.slice(1);
      if (n === "then" || __rwgOwnMember(e, n)) continue;
      const desc = {
        get() {
          const r = __rwg_getProp(this.nid, n);
          return r === undefined ? undefined : JSON.parse(r.slice(1));
        },
        configurable: true,
      };
      if (entry[0] === ":") {
        desc.set = function (v) {
          const r = __rwg_setProp(this.nid, n, v);
          if (r && r[0] === "!") throw new Error(r.slice(1));
        };
      }
      Object.defineProperty(e, n, desc);
      put.push(n);
      continue;
    }
    const n = entry;
    if (n === "then" || n in e) continue;
    Object.defineProperty(e, n, {
      value: function (...args) { return this.invoke(n, ...args); },
      writable: true, configurable: true,
    });
    put.push(n);
  }
  if (put.length || e[__nativeOwn]) {
    Object.defineProperty(e, __nativeOwn, { value: put, writable: true, configurable: true });
  }
}
globalThis.__rwgNativeMethods = function (nid, names) {
  if (names.length) __native.set(nid, names); else __native.delete(nid);
  const e = __els.get(nid);
  if (e) __rwgApplyNative(e, nid);
// #if textarea
  // a textarea set up by a page script before its behavior attached
  // (ADR-0141): hand over what waited
  if (names.length) {
    if (__hl.has(nid)) __rwg_invoke("setScriptHighlighter", nid, true);
    for (const args of __early.get(nid) || []) __rwg_invoke("setMarks", nid, ...args);
    __early.delete(nid);
  }
// #endif

};
// #if textarea
// `setMarks` calls made before the element's behavior attached
const __early = new Map();
// #endif


// --- timers (ADR-0099): callbacks here, due times in the host ---------------
const __timers = new Map();
let __frames = [];
let __frameSeq = 0;
globalThis.setTimeout = function (fn, ms, ...args) {
  const id = __rwg_timerAdd(Number(ms) || 0, false);
  __timers.set(id, { fn, args, repeat: false });
  return id;
};
globalThis.setInterval = function (fn, ms, ...args) {
  const id = __rwg_timerAdd(Number(ms) || 0, true);
  __timers.set(id, { fn, args, repeat: true });
  return id;
};
globalThis.clearTimeout = globalThis.clearInterval = function (id) {
  if (__timers.delete(id)) __rwg_timerClear(Number(id));
};
globalThis.requestAnimationFrame = function (fn) {
  const id = ++__frameSeq;
  __frames.push([id, fn]);
  __rwg_requestFrame();
  return id;
};
globalThis.cancelAnimationFrame = function (id) {
  __frames = __frames.filter(f => f[0] !== id);
};
function __rwg_fireTimers(ids) {
  for (const id of ids) {
    const t = __timers.get(id);
    if (!t) continue;
    if (!t.repeat) __timers.delete(id);
    try { if (typeof t.fn === "function") t.fn(...t.args); }
    catch (e) { console.error("timer: " + e); }
  }
}
function __rwg_fireFrames(now) {
  const list = __frames;
  __frames = [];
  for (const [, fn] of list) {
    try { fn(now); } catch (e) { console.error("requestAnimationFrame: " + e); }
  }
}

// `scrollTo(x, y)` / `scrollTo({ left, top, behavior })`, and `scrollBy`
// alike: a missing coordinate stays (to) or is 0 (by)
function __rwg_scrollCall(nid, by, a, b) {
  const cur = __rwg_scrollPos(nid);
  let x, y, behavior = "auto";
  if (a && typeof a === "object") {
    x = a.left; y = a.top; behavior = a.behavior || "auto";
  } else {
    x = a; y = b;
  }
  const keep = by ? 0 : undefined;
  x = x === undefined ? (keep ?? cur[0]) : Number(x);
  y = y === undefined ? (keep ?? cur[1]) : Number(y);
  __rwg_scroll(nid, x, y, by, String(behavior));
}
globalThis.scrollTo = (a, b) => __rwg_scrollCall(0, false, a, b);
globalThis.scrollBy = (a, b) => __rwg_scrollCall(0, true, a, b);

// --- Web Animations (ADR-0102) ----------------------------------------------
const __anims = new Map();
class Animation {
  constructor(id, target, fill) {
    this.id = id;
    this.effect = { target };
    this.onfinish = null;
    this._fill = fill;
    this._state = id ? "running" : "idle";
    this.finished = new Promise(r => { this._resolve = r; });
  }
  get playState() { return this._state; }
  _live() {
    return this._state === "running" || this._state === "paused"
      || (this._state === "finished" && (this._fill === "forwards" || this._fill === "both"));
  }
  cancel() { __rwg_animCtl(this.id, "cancel"); this._state = "idle"; __anims.delete(this.id); }
  finish() { __rwg_animCtl(this.id, "finish"); }
  pause()  { if (this._state !== "idle") { __rwg_animCtl(this.id, "pause"); this._state = "paused"; } }
  play() {
    if (this._state === "idle") return;
    if (this._state === "finished") this.finished = new Promise(r => { this._resolve = r; });
    __rwg_animCtl(this.id, "play");
    this._state = "running";
  }
}
globalThis.Animation = Animation;
const __rwg_kebab = __rwg_cssName;
function __rwg_animateOn(el, keyframes, options) {
  const o = typeof options === "number" ? { duration: options } : (options || {});
  const offsets = [], easings = [], decls = [];
  if (Array.isArray(keyframes)) {
    for (const k of keyframes) {
      offsets.push(k.offset === undefined || k.offset === null ? NaN : Number(k.offset));
      easings.push(k.easing ? String(k.easing) : "");
      decls.push(Object.keys(k).filter(p => p !== "offset" && p !== "easing" && p !== "composite")
        .map(p => __rwg_kebab(p) + ": " + k[p]).join("; "));
    }
  } else if (keyframes && typeof keyframes === "object") {
    // property-indexed: each property's values spread evenly on its own
    const at = new Map();
    for (const p of Object.keys(keyframes)) {
      if (p === "offset" || p === "easing" || p === "composite") continue;
      const vals = Array.isArray(keyframes[p]) ? keyframes[p] : [keyframes[p]];
      vals.forEach((v, i) => {
        const off = vals.length === 1 ? 1 : i / (vals.length - 1);
        if (!at.has(off)) at.set(off, []);
        at.get(off).push(__rwg_kebab(p) + ": " + v);
      });
    }
    for (const off of [...at.keys()].sort((a, b) => a - b)) {
      offsets.push(off); easings.push(""); decls.push(at.get(off).join("; "));
    }
  }
  const fill = String(o.fill || "none");
  const iterations = o.iterations === undefined ? 1 : Number(o.iterations);
  const id = __rwg_animate(el.nid, offsets, easings, decls,
    [Number(o.duration) || 0, Number(o.delay) || 0, iterations],
    [String(o.easing || "linear"), String(o.direction || "normal"), fill]);
  const a = new Animation(id, el, fill);
  if (id) __anims.set(id, a);
  return a;
}
function __rwg_animFinished(ids) {
  for (const id of ids) {
    const a = __anims.get(id);
    if (!a) continue;
    a._state = "finished";
    if (!a._live()) __anims.delete(id);
    a._resolve(a);
    if (typeof a.onfinish === "function") {
      try { a.onfinish({ type: "finish", target: a }); } catch (e) { console.error("onfinish: " + e); }
    }
  }
}

function __rwg_viewTransition(nid, update, opts) {
  if (update && typeof update === "object") { opts = update; update = update.update; }
  opts = opts || {};
  const started = __rwg_startViewTransition(
    nid, String(opts.effect || "blend"), Number(opts.duration ?? 250), String(opts.ease || "ease"));
  if (typeof update === "function") update();
  return started;
}

// CSSOM scans/serialization run in Rust without a parsed-state cache
// (ADR-0314). JS keeps coercion, Proxy identity and lazy bound methods.
function __rwgStyleSet(nid, name, value, priority, camel = false) {
  name = String(name);
  value = value == null ? "" : String(value).trim();
  __rwg_styleSet(nid, name, value, priority, camel);
}
const __rwgStyleMethods = {
  getPropertyValue(n) { return __rwg_styleGet(this[__rwgViewNode], String(n), false); },
  getPropertyPriority(n) { return __rwg_stylePriority(this[__rwgViewNode], String(n)) ? "important" : ""; },
  setProperty(n, v, p) { __rwgStyleSet(this[__rwgViewNode], n, v, p); },
  removeProperty(n) {
    return __rwg_styleRemove(this[__rwgViewNode], n);
  },
  item(i) {
    const k = String(i);
    return /^(0|[1-9]\d*)$/.test(k) ? __rwg_styleItem(this[__rwgViewNode], Number(k)) : "";
  },
};
// Each view gets the same accessor descriptors; a bound API method is
// allocated only when requested, not for ordinary .color/.fontSize reads.
const __rwgStyleDescriptors = {};
for (const name of Object.keys(__rwgStyleMethods)) {
  __rwgStyleDescriptors[name] = {
    get() {
      const fn = __rwgStyleMethods[name].bind(this);
      Object.defineProperty(this, name, {value: fn, writable: true, configurable: true, enumerable: true});
      return fn;
    },
    configurable: true, enumerable: true,
  };
}
const __rwgStyleHandler = {
  get(t, k) {
    if (k in t) return t[k];
    const nid = t[__rwgViewNode];
    if (k === "cssText") return __rwg_styleText(nid);
    if (k === "length") return __rwg_styleLength(nid);
    if (typeof k !== "string") return undefined;
    if (/^\d+$/.test(k)) return __rwg_styleItem(nid, Number(k));
    return __rwg_styleGet(nid, k, true);
  },
  set(t, k, v) {
    const nid = t[__rwgViewNode];
    if (k === "cssText") __rwg_styleTextSet(nid, v == null ? "" : String(v));
    else if (typeof k === "string") __rwgStyleSet(nid, k, v, undefined, true);
    return true;
  },
  getOwnPropertyDescriptor(t, k) {
    if (Object.hasOwn(__rwgStyleMethods, k)) void t[k];
    return Object.getOwnPropertyDescriptor(t, k);
  },
};
function __rwgStyle(nid) {
  const target = Object.defineProperties({[__rwgViewNode]: nid}, __rwgStyleDescriptors);
  return new Proxy(target, __rwgStyleHandler);
}

// `getComputedStyle(el)` (ADR-0163): read live, as of the last frame;
// `getPropertyValue("font-size")` or a camelCase property (`.fontSize`)
globalThis.getComputedStyle = function (el) {
  const nid = el && el.nid;
  const read = name => nid ? __rwg_computedStyle(nid, String(name)) : "";
  return new Proxy({ getPropertyValue: read }, {
    get: (t, k) => k in t ? t[k] : (typeof k === "string" ? read(__rwg_kebab(k)) : undefined),
  });
};
globalThis.queueMicrotask = fn => { Promise.resolve().then(fn); };

// `MutationObserver` (ADR-0179). The engine records a change only under a
// node some observer watches (`__rwg_watchMutations`, the union) and
// names the watched nodes it reached, taken when it happened; after the
// turn each observer gets the records its own options select.
const __mutObservers = new Set();
const __rwgNid = t => t === document ? __rwg_documentNode() : (t && t.nid) || 0;
function __rwgSyncMutationWatch() {
  const flat = [];
  for (const o of __mutObservers) {
    for (const [nid, opts] of o._targets) flat.push(nid, opts.subtree ? 1 : 0);
  }
  __rwg_watchMutations(flat);
}
class MutationObserver {
  constructor(callback) {
    if (typeof callback !== "function") throw new TypeError("MutationObserver: callback is not a function");
    this._cb = callback;
    this._targets = new Map(); // nid -> options
    this._queue = [];
  }
  observe(target, options) {
    const nid = __rwgNid(target);
    if (!nid) throw new TypeError("MutationObserver.observe: target is not a node");
    const o = Object.assign({}, options || {});
    if (o.attributes === undefined && (o.attributeOldValue !== undefined || o.attributeFilter !== undefined)) o.attributes = true;
    if (o.characterData === undefined && o.characterDataOldValue !== undefined) o.characterData = true;
    if (!o.childList && !o.attributes && !o.characterData) {
      throw new TypeError("MutationObserver.observe: one of childList, attributes, characterData must be true");
    }
    if (o.attributeFilter) o.attributeFilter = Array.from(o.attributeFilter, String);
    this._targets.set(nid, o);
    __mutObservers.add(this);
    __rwgSyncMutationWatch();
  }
  disconnect() {
    this._targets.clear();
    this._queue = [];
    __mutObservers.delete(this);
    __rwgSyncMutationWatch();
  }
  takeRecords() {
    __rwgQueueMutations(JSON.parse(__rwg_takeMutations()));
    const q = this._queue;
    this._queue = [];
    return q;
  }
}
globalThis.MutationObserver = MutationObserver;
// each raw record: [kind, target, watched nodes reached, name, old value,
// added, removed, previous sibling, next sibling]
// Into the queue of each observer whose options select it.
function __rwgQueueMutations(raw) {
  const types = ["attributes", "childList", "characterData"];
  const el = nid => nid ? __rwg_makeElement(nid) : null;
  for (const [k, t, hits, name, old, added, removed, prev, next] of raw) {
    const type = types[k];
    for (const o of __mutObservers) {
      let opts = null;
      for (const h of hits) {
        const x = o._targets.get(h);
        if (x && (h === t || x.subtree) && x[type] &&
            !(type === "attributes" && x.attributeFilter && !x.attributeFilter.includes(name))) {
          opts = x;
          break;
        }
      }
      if (!opts) continue;
      const keepOld = type === "attributes" ? opts.attributeOldValue
        : type === "characterData" ? opts.characterDataOldValue : false;
      o._queue.push({
        type, target: el(t),
        attributeName: type === "attributes" ? name : null,
        attributeNamespace: null,
        oldValue: keepOld ? old : null,
        addedNodes: added.map(el), removedNodes: removed.map(el),
        previousSibling: el(prev), nextSibling: el(next),
      });
    }
  }
}
// What a callback changes is recorded by the engine and comes in the
// next round.
globalThis.__rwgDeliverMutations = function (raw) {
  __rwgQueueMutations(raw);
  for (const o of Array.from(__mutObservers)) {
    const q = o._queue;
    if (!q.length) continue;
    o._queue = [];
    try { o._cb(q, o); } catch (e) { console.error("MutationObserver: " + e); }
  }
};

// `ResizeObserver` (ADR-0179). After a pump the engine reports the boxes
// of the watched elements that changed since it last did (and the one
// just observed); each observation keeps what it last saw, so the first
// `observe` reports once and an unchanged box never.
const __resizeObservers = new Set();
function __rwgSyncResizeWatch(fresh) {
  const nids = new Set();
  for (const o of __resizeObservers) for (const nid of o._seen.keys()) nids.add(nid);
  __rwg_watchResize(Array.from(nids), fresh || 0);
}
class ResizeObserver {
  constructor(callback) {
    if (typeof callback !== "function") throw new TypeError("ResizeObserver: callback is not a function");
    this._cb = callback;
    this._seen = new Map(); // nid -> the sizes last reported to it, or null
  }
  observe(target) {
    const nid = target && target.nid;
    if (!nid) throw new TypeError("ResizeObserver.observe: target is not an element");
    if (this._seen.has(nid)) return;
    this._seen.set(nid, null);
    __resizeObservers.add(this);
    __rwgSyncResizeWatch(nid);
  }
  unobserve(target) {
    if (this._seen.delete(target && target.nid) && !this._seen.size) __resizeObservers.delete(this);
    __rwgSyncResizeWatch(0);
  }
  disconnect() {
    this._seen.clear();
    __resizeObservers.delete(this);
    __rwgSyncResizeWatch(0);
  }
}
globalThis.ResizeObserver = ResizeObserver;
// each raw entry: [nid, content x, y, width, height, border width, height]
globalThis.__rwgDeliverResizes = function (raw) {
  for (const o of Array.from(__resizeObservers)) {
    const entries = [];
    for (const [nid, x, y, w, h, bw, bh] of raw) {
      if (!o._seen.has(nid)) continue;
      const key = [w, h, bw, bh].join();
      if (o._seen.get(nid) === key) continue;
      o._seen.set(nid, key);
      const contentRect = { x, y, width: w, height: h, top: y, left: x, right: x + w, bottom: y + h };
      entries.push({
        target: __rwg_makeElement(nid), contentRect,
        contentBoxSize: [{ inlineSize: w, blockSize: h }],
        borderBoxSize: [{ inlineSize: bw, blockSize: bh }],
      });
    }
    if (!entries.length) continue;
    try { o._cb(entries, o); } catch (e) { console.error("ResizeObserver: " + e); }
  }
};
// A Rust function exposed as `path` (ADR-0167): the objects on the way are
// created; the function decodes the host's "=json" / "!msg" answer.
globalThis.__rwgExpose = function (path, id) {
  const parts = path.split(".");
  let o = globalThis;
  for (const p of parts.slice(0, -1)) {
    if (o[p] == null) o[p] = {};
    o = o[p];
  }
  const name = parts[parts.length - 1];
  o[name] = function (...args) {
    const r = __rwg_callHost(id, ...args);
    if (r[0] === "!") throw new Error(r.slice(1));
    return r.length > 1 ? JSON.parse(r.slice(1)) : undefined;
  };
};
// a key event's `getModifierState(name)` (ADR-0165)
globalThis.__rwgModifierState = function (name) {
  switch (String(name)) {
    case "Shift": return !!this.shiftKey;
    case "Control": return !!this.ctrlKey;
    case "Alt": return !!this.altKey;
    case "Meta": return !!this.metaKey;
    case "AltGraph": return !!this.altGraphKey;
    default: return false;
  }
};

const document = {
  get readyState() { return __rwg_documentReady(); },
  get baseURI() { return __rwg_sourceURL(0); },
  elementFromPoint(x, y) { return __rwg_makeElement(__rwg_elementFromPoint(Number(x), Number(y))); },
  startViewTransition(update, opts) { return __rwg_viewTransition(0, update, opts); },
  get documentElement() { return __rwg_makeElement(__rwg_documentElement()); },
  // what the window shows (ADR-0216)
  get title()           { return __rwg_documentTitle(); },
  set title(v)          { __rwg_setDocumentTitle(String(v)); },
  get body()            { return __rwg_makeElement(__rwg_body()); },
  // the focused element, else `<body>` (ADR-0185)
  get activeElement()   { return __rwg_makeElement(__rwg_activeElement()); },
  querySelector(sel)    { sel = String(sel); return __rwg_makeElement(__rwgSel(__rwg_query(0, sel), sel)); },
  querySelectorAll(sel) { sel = String(sel); return __rwgSel(__rwg_queryAll(0, sel), sel).map(__rwg_makeElement).filter(Boolean); },
  getElementById(id)    { return __rwg_makeElement(__rwg_getElementById(String(id))); },
  createElement(tag)    { return __rwg_makeElement(__rwg_create(String(tag))); },
  $(sel)                { return this.querySelector(sel); },
  $$(sel)               { return this.querySelectorAll(sel); },
  // listeners on the document node itself, between the window and
  // `<html>` (ADR-0161); the same bookkeeping as an element's
  get nid()             { return __rwg_documentNode(); },
  addEventListener(type, fn, opts)    { return Element.prototype.addEventListener.call(this, type, fn, opts); },
  removeEventListener(type, fn, opts) { return Element.prototype.removeEventListener.call(this, type, fn, opts); },
  on(type, selector, handler, opts) { return Element.prototype.on.call(this, type, selector, handler, opts); },
  once(type, fn)        { return this.addEventListener(type, fn, { once: true }); },
  off(lid)              { return Element.prototype.off.call(this, lid); },
};
globalThis.document = document;
// the same on the global (ADR-0104): assigned, not declared, so a page's
// own `const $ = ...` shadows them instead of failing
globalThis.$ = sel => document.querySelector(sel);
globalThis.$$ = sel => document.querySelectorAll(sel);

const window = globalThis;
window.window = window;
Object.defineProperties(window, {
  innerWidth:  { configurable: true, get: () => Math.round(__rwg_metric(0, "innerWidth")) },
  innerHeight: { configurable: true, get: () => Math.round(__rwg_metric(0, "innerHeight")) },
  scrollX: { configurable: true, get: () => __rwg_scrollPos(0)[0] },
  scrollY: { configurable: true, get: () => __rwg_scrollPos(0)[1] },
});

// window-level events (ADR-0034): the outermost propagation stop, one step
// above the document node. Same __regs identity bookkeeping as Element, keyed
// by the reserved __RWG_WINDOW_KEY.
const __rwgWindowTarget = { nid: __RWG_WINDOW_KEY };
window.addEventListener = function (type, fn, opts) {
  return Element.prototype.addEventListener.call(__rwgWindowTarget, type, fn, opts);
};
window.removeEventListener = function (type, fn, opts) {
  return Element.prototype.removeEventListener.call(__rwgWindowTarget, type, fn, opts);
};
// `window.showModal(content, options)` (ADR-0189): a `<dialog>` made for
// `content` - markup, or an element moved in and put back after - opened
// modal (`options`: `window`, `title` as `dialog.showModal`'s; `value` its
// fields' first values; `id`, `class` its own), removed once it closes.
// A promise of the result: the fields with `$action` when submitted,
// `null` when cancelled, `close(v)`'s `v`; `promise.dialog` is the element.
window.showModal = function (content, options) {
  const opts = options || {};
  const d = document.createElement("dialog");
  if (opts.id != null) d.setAttribute("id", String(opts.id));
  if (opts.class != null) d.setAttribute("class", String(opts.class));
  let home = null;
  if (content && typeof content === "object" && "nid" in content) {
    const parent = content.parentElement;
    if (parent) home = { parent, at: Array.prototype.indexOf.call(parent.children, content) };
    d.appendChild(content);
  } else {
    d.innerHTML = content == null ? "" : String(content);
  }
  document.body.appendChild(d);
  let settle;
  const result = new Promise((r) => { settle = r; });
  d.on("close", () => {
    const why = d.closeReason;
    let out = d.returnValue;
    if (why === "cancel") out = null;
    else if (why === "default") { try { out = JSON.parse(out); } catch (_) {} }
    // out of the `close` dispatch: the element goes, the content home
    Promise.resolve().then(() => {
      if (home) home.parent.insertBefore(content, home.parent.children[home.at] || null);
      d.remove();
      settle(out);
    });
  });
  // the dialog opens once its behavior attaches, this frame
  __rwg_requestModal(d.nid, {
    window: !!opts.window,
    title: opts.title == null ? undefined : String(opts.title),
    value: opts.value,
  });
  result.dialog = d;
  return result;
};

window.on = function (type, fn, opts) { return window.addEventListener(type, fn, opts); };
window.once = function (type, fn) { return window.addEventListener(type, fn, { once: true }); };
window.off = Element.prototype.off;
window.dispatchEvent = function (ev) {
  const detail = ev && (ev.detail !== undefined ? ev.detail : ev.data);
  let json = "null";
  try { json = JSON.stringify(detail ?? null); } catch (_) {}
  __rwg_dispatch(__RWG_WINDOW_KEY, String(ev && ev.type),
                 ev ? ev.bubbles !== false : true,
                 ev ? ev.cancelable !== false : true, json);
  return true;
};

globalThis.Element = Element;

// -- Reactor: JSX virtual nodes (ADR-0035) ----------------------------------
// The vendored QuickJS parses `<tag a="1">kid</tag>` in expression position and
// compiles it to a call
//     __rwg_jsx(tagRef, { a: "1" }, [ kid ])
// where `tagRef` is the string "tag" for lowercase / hyphenated names and the
// *identifier value* for a Capitalised name (`<Foo/>` passes the `Foo` binding).
// `__rwg_jsx` turns that into a plain virtual node - `{ tag, props, kids }` -
// that `Element.prototype.patch` later reconciles against real DOM.
const __VNODE = Symbol("rwg.vnode");

// The `controlTarget` elements the running `patch` met (ADR-0134); null
// outside one. `__rwgHasTarget` marks an element a `patch` linked.
let __rwgTargets = null;
const __rwgHasTarget = Symbol("rwg.hasTarget");

// Append one child value to `out`, flattening arrays (`{list.map(...)}`),
// dropping the render-nothing values (null / undefined / booleans), coercing
// non-vnodes to text, and coalescing adjacent text into one string so
// `<h1>Hi, {name}</h1>` is a single text node.
function __rwg_pushKid(out, k) {
  if (k === null || k === undefined || k === false || k === true) return;
  if (Array.isArray(k)) { for (const x of k) __rwg_pushKid(out, x); return; }
  if (typeof k === "object" && k[__VNODE]) { out.push(k); return; }
  const s = String(k);
  if (out.length && typeof out[out.length - 1] === "string") out[out.length - 1] += s;
  else out.push(s);
}

// `"button.do"` / `"input|text"` / `"div#main.card"` -> the resolved base
// tag, with `class`/`type`/`id` folded into `props` (JSX tag shorthands). A
// bare `".foo"` defaults the tag to `div`. The actual sigil parsing lives in
// `rwg_value::shorthand` (native Rust, shared with rwg-dom's own HTML
// tokenizer so the two can't drift the way they used to -- this used to be
// a hand-rolled regex here, `(name)`/`^key` support only ever landed on the
// HTML side); `__rwg_splitTagShorthand` is the native binding for it. This
// function just applies the result to `props` with JSX's own precedence: an
// *explicit* prop always wins over its shorthand form (unlike rwg-dom's
// HTML parser, which uses first-occurrence-wins in source order instead --
// a JS props object has no such ordering to fall back on).
function __rwg_splitTag(tag, props) {
  if (!/[.#|(^]/.test(tag)) return tag;
  const rows = __rwg_splitTagShorthand(tag);
  const base = rows[0][0];
  for (let i = 1; i < rows.length; i++) {
    const [key, value] = rows[i];
    if (key === "class") {
      props.class = [props.class, props.className, value].filter(Boolean).join(" ").trim();
    } else if (props[key] === undefined) {
      props[key] = value;
    }
  }
  return base;
}

globalThis.__rwg_jsx = function (tag, props, kids) {
  props = props || {};
  const flat = [];
  if (kids) for (const k of kids) __rwg_pushKid(flat, k);

  if (typeof tag === "function") {
    // A subclass of Element is a *mountable* component: keep it as a node and
    // let `patch` do `new tag(nid)` on a real element. A plain function is a
    // content generator ("function component") - call it now and
    // splice its returned node in.
    if (tag.prototype instanceof Element) {
      return { [__VNODE]: true, tag, props, kids: flat };
    }
    const out = tag(props, flat);
    return out == null ? null : out;
  }
  return { [__VNODE]: true, tag: __rwg_splitTag(String(tag), props), props, kids: flat };
};

// -- Reactor: patch / reconcile (ADR-0035 step B) ---------------------------
// A non-keyed reconciler over the native `__rwg_*` element ops. Children are
// matched to vnodes by position: same tag -> patch in place, else replace at
// that index; trailing extras are created / removed. Fully keyed children
// match by key and constructor/tag. Text uses real text-node handles.

function __rwg_isVNode(v) { return v !== null && typeof v === "object" && v[__VNODE]; }

// Set the attributes in `props` on `nid`; if `prevNames` is given, also drop
// any attribute in it that `props` no longer carries. `className` maps to
// `class`; `true` -> bare attribute; `false` / null / undefined -> absent. `key`
// is written through as an attribute so the keyed reconciler can recover a
// mounted child's identity (step C).
function __rwg_applyProps(nid, props, prevNames, component = false, inputNames = null) {
  props = props || {};
  const keys = Object.keys(props);
  if (!keys.length && (!prevNames || prevNames.length === 0)) return __rwgEmptyNames;
  // A small ordinary element can keep the key array as its authored-name
  // list. Aliases, markers and typed inputs need normalization.
  const simple = !component && keys.length <= 8 &&
    (keys.length === 1 ? keys[0] !== "className" && keys[0] !== "controlTarget" :
      !keys.includes("className") && !keys.includes("controlTarget"));
  const seen = simple ? null : new Set();
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    // a marker for the running `patch`, not an attribute (ADR-0134)
    if (k === "controlTarget") {
      if (props[k] && __rwgTargets) __rwgTargets.push(nid);
      continue;
    }
    const name = k === "className" ? "class" : k;
    if (inputNames) inputNames.push(name);
    const val = props[k];
    // Typed component inputs stay in JS. Only scalar inputs are reflected
    // as attributes; a function input is not an implicit event subscription.
    if (component && (typeof val === "object" && val !== null || typeof val === "function")) continue;
    if (seen) seen.add(name);
    if (val === false || val === null || val === undefined) __rwg_removeAttr(nid, name);
    else __rwg_setAttr(nid, name, val === true ? "" : String(val));
  }
  if (simple && keys.length === 1 && prevNames && prevNames.length === 1 &&
      keys[0] === prevNames[0]) return prevNames;
  if (prevNames) {
    for (const name of prevNames) {
      if (!(seen ? seen.has(name) : keys.includes(name))) __rwg_removeAttr(nid, name);
    }
  }
  return seen || keys;
}

// Build a fresh, detached element for `v` (an element vnode) and return its id.
function __rwg_buildVNode(v) {
  const component = typeof v.tag === "function";
  const nid = component ? __rwg_createJsxHost(v.tag.name || "jsx-component") : __rwg_create(String(v.tag));
  try {
    if (component) {
      const props = { ...v.props };
      const kids = (v.kids || []).slice();
      const names = [];
      __rwgJsxComponents.set(nid, { C: v.tag, props, kids, names });
      __rwg_applyProps(nid, props, null, true, names);
      __rwg_bindJsxComponent(nid);
      return nid;
    }
    __rwgDomProps.set(nid, __rwg_applyProps(nid, v.props, null));
    __rwg_reconcileKids(nid, v.kids || []);
    return nid;
  } catch (error) {
    // Ownership has not reached the caller/parent yet. Reap this partial
    // subtree, including JSX bindings already created for its children.
    __rwg_remove(nid);
    throw error;
  }
}

// Reconcile the existing element `nid` toward the element vnode `v`.
function __rwg_patchInto(nid, v) {
  const binding = __rwgJsxComponents.get(nid);
  if (binding) {
    const props = { ...v.props };
    const kids = (v.kids || []).slice();
    const names = [];
    __rwg_applyProps(nid, props, binding.names, true, names);
    binding.names = names;
    const inst = __els.get(nid);
    if (inst && inst[__rwgComponentAttached] === true) {
      if (typeof inst["this"] === "function") inst["this"](props, kids);
      if (typeof inst.render === "function") inst.patch(inst.render());
    } else {
      // Multiple patches before the first pump mount with the latest inputs.
      binding.props = props;
      binding.kids = kids;
    }
    return;
  }
  // First adoption of markup uses its attributes as the previous input.
  // Subsequent patches remove only attributes the previous vnode authored.
  const prevNames = __rwgDomProps.get(nid) || __rwg_attrNames(nid);
  __rwgDomProps.set(nid, __rwg_applyProps(nid, v.props, prevNames));
  __rwg_reconcileKids(nid, v.kids || []);
}

function __rwg_isText(nid) {
  const t = __rwg_tag(nid);
  return t === null || t === undefined;
}

// Realise one normalized kid (a string -> text node, a vnode -> element subtree)
// as a fresh detached node id.
function __rwg_buildKid(k) {
  return typeof k === "string" ? __rwg_createText(k) : __rwg_buildVNode(k);
}

// Reconcile `parent`'s child nodes against a normalized kid list - strings
// (text nodes) and element vnodes, in order. Matched by position: a
// text/text pair updates in place, an element/element pair with the same tag
// is patched, anything else is replaced; trailing extras are created /
// removed. When every kid is a keyed element vnode, the keyed reconciler runs
// instead (reuse / reorder by `key`).
function __rwg_reconcileKids(parent, kids) {
  // Check the live DOM in one call. A previous render's shape may be stale.
  if ((kids.length === 0 || (kids.length === 1 && typeof kids[0] === "string")) &&
      __rwg_patchLeaf(parent, kids.length ? kids[0] : null)) return;

  if (
    kids.length > 0 &&
    kids.every(k => __rwg_isVNode(k) && k.props && k.props.key !== undefined && k.props.key !== null)
  ) {
    __rwg_reconcileKeyed(parent, kids);
    return;
  }

  const old = __rwg_childNodes(parent); // text + elements, snapshot, stable ids
  let oi = 0;
  for (const k of kids) {
    const o = old[oi];
    const kText = typeof k === "string";
    if (o === undefined) {
      __rwg_append(parent, __rwg_buildKid(k));
    } else if (kText && __rwg_isText(o)) {
      if (__rwg_text(o) !== k) __rwg_setNodeText(o, k);
      oi++;
    } else if (!kText && __rwg_sameTag(o, k)) {
      __rwg_patchInto(o, k);
      oi++;
    } else {
      __rwg_insertBefore(parent, __rwg_buildKid(k), o);
      __rwg_remove(o);
      oi++;
    }
  }
  for (; oi < old.length; oi++) __rwg_remove(old[oi]);
}

// Keyed reconcile: reuse existing children by `key` (patching them in place),
// build the ones that are new, drop the ones that vanished, then fix sibling
// order only if the live sequence actually differs from the desired one.
function __rwg_reconcileKeyed(parent, vnodes) {
  // The previous render may have used positional matching with text kids.
  // They cannot match a keyed vnode and must be removed with unused hosts.
  const old = __rwg_keyedChildren(parent);
  const byKey = new Map();
  for (let i = 0; i < old.length; i += 2) {
    const k = old[i + 1];
    if (k !== null && k !== undefined) byKey.set(k, old[i]);
  }
  const used = new Set();
  let created, desired;
  try {
    desired = vnodes.map(v => {
      const k = String(v.props.key);
      let nid = byKey.get(k);
      if (nid !== undefined && __rwg_sameTag(nid, v)) {
        used.add(nid);
        __rwg_patchInto(nid, v);
      } else {
        nid = __rwg_buildVNode(v);
        (created || (created = [])).push(nid);
      }
      return nid;
    });
  } catch (error) {
    // Completed new hosts are still detached until the ordering step. A
    // later sibling's input/render hook must not strand them in the arena.
    if (created) for (const nid of created) __rwg_remove(nid);
    throw error;
  }
  for (let i = 0; i < old.length; i += 2) if (!used.has(old[i])) __rwg_remove(old[i]);

  // Fresh snapshot from this patch, not cached vnode state. Matching order
  // needs neither another collection nor an ID-array roundtrip to Rust.
  let ordered = old.length === desired.length * 2;
  for (let i = 0; ordered && i < desired.length; i++) ordered = old[i * 2] === desired[i];
  if (!ordered) __rwg_reorderChildren(parent, desired);
}

function __rwg_sameTag(nid, v) {
  const binding = __rwgJsxComponents.get(nid);
  if (binding || typeof v.tag === "function") return !!binding && binding.C === v.tag;
  const t = __rwg_tag(nid);
  return !!t && t.toLowerCase() === String(v.tag).toLowerCase();
}

// -- Script components: lifecycle (ADR-0032, called from Rust) --------------
// These live here rather than as `format!`-built strings on the Rust side -
// one place, lintable, parsed once. Rust calls them by name with plain args
// and reads a short status string back.

// Check the complete namespace before publishing any component from this root.
globalThis.__rwgRegisterModuleComponents = function (exports) {
  const pending = [];
  for (const name of Object.keys(exports)) {
    if (name === "default") continue;
    const C = exports[name];
    if (typeof C !== "function" || !(C.prototype instanceof Element)) continue;
    if (name in globalThis) {
      if (globalThis[name] === C) continue;
      throw new TypeError("component export conflicts with global " + name);
    }
    pending.push([name, C]);
  }
  for (const [name, C] of pending) globalThis[name] = C;
};

// Resolve an unknown tag to a `class extends Element` and register it.
// `nsp` = the `ns=` segments (verbatim), `cands` = tag-name candidates
// (`PascalCase`, then verbatim). Direct `eval` here reaches the global
// lexical scope where a document `<script>`'s top-level `class` lives.
// Returns "ok" | "not-element" | "missing".
globalThis.__rwgResolveComponent = function (nsp, cands, key) {
  let v;
  try {
    if (nsp.length === 0) {
      for (const c of cands) {
        try { const r = eval(c); if (r !== undefined) { v = r; break; } } catch (e) {}
      }
    } else {
      let cur;
      try { cur = eval(nsp[0]); } catch (e) { return "missing"; }
      for (let i = 1; i < nsp.length; i++) cur = (cur == null) ? undefined : cur[nsp[i]];
      if (cur == null) return "missing";
      for (const c of cands) { if (cur[c] !== undefined) { v = cur[c]; break; } }
    }
  } catch (e) { return "missing"; }
  if (v === undefined) return "missing";
  if (typeof v === "function" && v.prototype instanceof Element) {
    (globalThis.__rwg_components || (globalThis.__rwg_components = new Map())).set(key, v);
    return "ok";
  }
  return "not-element";
};

// Mount lifecycle for `node`: new C(node) -> this(props, kids) -> attached() ->
// patch(render()). Only this() receives inputs; render() always reads instance
// state without arguments (ADR-0316). Returns "ok" or which step failed.
globalThis.__rwgMountComponent = function (node, key) {
  const binding = __rwgJsxComponents.get(node);
  const C = binding ? binding.C : globalThis.__rwg_components && globalThis.__rwg_components.get(key);
  if (typeof C !== "function") return "no-class";

  let inst;
  try { inst = new C(node); }
  catch (e) { console.log("rwg: component " + key + " constructor threw:", e); return "ctor-threw"; }
  inst[__rwgComponentAttached] = true;
  __els.set(node, inst); // identity: querySelector / e.target now return `inst`
  __rwgApplyNative(inst, node);
  if (C.disabledScope === true) __rwg_setDisabledScope(node, true); // ADR-0134

  const props = binding ? binding.props : Object.fromEntries(__rwg_attrs(node));
  const kids = binding ? binding.kids : __rwg_children(node).map(__rwg_makeElement);
  if (binding) {
    delete binding.props;
    delete binding.kids;
  }
  try {
    if (typeof inst["this"] === "function") inst["this"](props, kids);
  } catch (e) { console.log("rwg: component " + key + " this() threw:", e); return "this-threw"; }

  try { if (typeof inst.attached === "function") inst.attached(); }
  catch (e) { console.log("rwg: component " + key + " attached() threw:", e); return "attached-threw"; }

  try { __rwgWireHandlers(inst); }
  catch (e) { console.log("rwg: component " + key + " handler wiring threw:", e); }

  try { if (typeof inst.render === "function") inst.patch(inst.render()); }
  catch (e) { console.log("rwg: component " + key + " render() threw:", e); return "render-threw"; }

  return "ok";
};

// Declarative handlers: a method named `"on <event>"` or
// `"on <event> at <selector>"` is auto-subscribed on `inst`. The handler gets
// `(evt, node)` - `node` is `inst` when there's no selector, else the nearest
// ancestor of `evt.target` matching `<selector>` that is inside `inst`
// (event delegation). Walks the prototype chain, most-derived first.
function __rwgDelegatedTarget(scope, event, selector) {
  const target = event.target;
  const matched = target && typeof target.closest === "function" ? target.closest(selector) : null;
  return matched && Element.prototype.contains.call(scope, matched) ? matched : null;
}

function __rwgWireHandlers(inst) {
  const seen = new Set();
  // Only component classes declare handlers. Enumerating the built-in
  // DOM surface for every mount makes its cost grow with each new API.
  for (let p = inst; p && p !== Element.prototype && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
    for (const name of Object.getOwnPropertyNames(p)) {
      // Keep the full whitespace grammar below; most DOM/instance names
      // cannot be declarative handlers and need no regex or seen entry.
      if (!name.startsWith("on")) continue;
      if (seen.has(name)) continue;
      seen.add(name);
      const m = /^on\s+(\S+?)(?:\s+at\s+(.+?))?\s*$/.exec(name);
      if (!m) continue;
      const method = inst[name];
      if (typeof method !== "function") continue;
      const type = m[1], sel = m[2];
      inst.on(type, (evt) => {
        let node = inst;
        if (sel) {
          const matched = __rwgDelegatedTarget(inst, evt, sel);
          if (!matched) return;
          node = matched;
        }
        method.call(inst, evt, node);
      });
    }
  }
}

// `inst.detached?.()` then drop the identity.
globalThis.__rwgDetachComponent = function (node) {
  const inst = __els.get(node);
  if (!inst || __rwgDetachingComponents.has(inst)) return;
  inst[__rwgComponentAttached] = false;
  __rwgDetachingComponents.add(inst);
  try { if (typeof inst.detached === "function") inst.detached(); }
  catch (e) { console.warn("rwg: component detached() threw:", e); }
  finally {
    __rwgDetachingComponents.delete(inst);
    // The hook can request a view after reaping already cleared the node.
    __rwgViews.drop(node, inst);
    if (__els.get(node) === inst) __els.delete(node);
  }
};

globalThis.__rwgDetachPageComponents = function () {
  let components;
  for (const [node, inst] of __els) {
    // Check before retiring ordinary wrappers: they are not components.
    if (__rwgComponentAttached in inst) (components || (components = [])).push(node);
    inst[__rwgComponentAttached] = false;
  }
  // Hooks may remove siblings; use a fixed snapshot and the shared guard.
  if (components) for (const node of components) __rwgDetachComponent(node);
};

// `inst.attributeChanged?.(name, old, new)` - `old`/`new` are `null` on
// add/remove (Rust passes a missing value as `undefined`; normalise here).
globalThis.__rwgAttrChanged = function (node, name, oldValue, newValue) {
  const inst = __els.get(node);
  if (!inst || typeof inst.attributeChanged !== "function") return;
  try { inst.attributeChanged(name, oldValue ?? null, newValue ?? null); }
  catch (e) { console.log("rwg: component attributeChanged threw:", e); }
};
