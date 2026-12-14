function createSwitch(element) {
  const subscriptions = [];
  const listen = (type, fn) => subscriptions.push(element.on(type, fn));
  const cancelPress = () => element.state("key-pressed", false);
  let disposed = false;

  function setChecked(on, notify = true) {
    if (typeof on !== "boolean" || typeof notify !== "boolean") {
      throw new TypeError("setChecked expects booleans");
    }
    if (disposed) throw new Error("Switch is disposed");
    const changed = element.state("checked") !== on;
    element.state("checked", on);
    element.setAttribute("aria-checked", on ? "true" : "false");
    if (changed && notify) {
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.dispatchEvent(new Event("change", { bubbles: true }));
    }
    return changed;
  }

  element.setAttribute("role", "switch");
  const initial = element.state("switch-initialized")
    ? element.state("checked")
    : element.hasAttribute("checked");
  setChecked(initial, false);
  element.state("switch-initialized", true);
  listen("click", () => {
    if (!element.matches(":disabled")) setChecked(!element.state("checked"));
  });
  listen("keydown", event => {
    if (element.matches(":disabled")) { cancelPress(); return; }
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === " " || event.key === "Spacebar") {
      event.preventDefault();
      if (!event.repeat) element.state("key-pressed", true);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      cancelPress();
      setChecked(event.key === "ArrowRight");
    } else if (event.key === "Escape") {
      cancelPress();
    }
  });
  listen("keyup", event => {
    const modified = event.ctrlKey || event.altKey || event.metaKey;
    if (element.matches(":disabled") || modified) {
      cancelPress();
      return;
    }
    if (event.key === " " || event.key === "Spacebar") {
      event.preventDefault();
      const armed = element.state("key-pressed");
      cancelPress();
      if (armed) setChecked(!element.state("checked"));
    }
  });
  listen("blur", cancelPress);
  listen("mousedown", cancelPress);
  const deactivate = window.on("deactivate", cancelPress);

  return {
    getChecked: () => element.state("checked"),
    setChecked,
    setDisabled(on) {
      if (typeof on !== "boolean") {
        throw new TypeError("setDisabled expects a boolean");
      }
      if (disposed) throw new Error("Switch is disposed");
      cancelPress();
      if (on) element.setAttribute("disabled", "");
      else element.removeAttribute("disabled");
    },
    dispose() {
      if (disposed) return;
      cancelPress();
      for (const id of subscriptions) element.off(id);
      window.off(deactivate);
      disposed = true;
    },
  };
}

// The native host calls this after installing its Rust behavior.
globalThis.onSwitchHostReady = function () {
  const jsControls = document.querySelectorAll(".js-switch").map(createSwitch);
  const native = document.querySelector("#native");
  const nativeApi = {
    getChecked: () => native.getChecked(),
    setChecked(on, notify = true) {
      if (typeof on !== "boolean" || typeof notify !== "boolean") {
        throw new TypeError("setChecked expects booleans");
      }
      return native.setChecked(on, notify);
    },
    setDisabled(on) {
      if (typeof on !== "boolean") {
        throw new TypeError("setDisabled expects a boolean");
      }
      native.state("key-pressed", false);
      if (on) native.setAttribute("disabled", "");
      else native.removeAttribute("disabled");
    },
  };
  globalThis.SwitchDemo = {
    native: nativeApi,
    javascript: jsControls[0],
    jsControls,
  };
  // Resolve after mounting: rwg replaces the initial Element wrapper with
  // Switch.
  Object.defineProperty(SwitchDemo, "component", {
    get: () => document.querySelector("#component"),
  });
  const controls = () => [nativeApi, jsControls[0], SwitchDemo.component];

  for (const element of document.querySelectorAll(".switch, switch")) {
    element.on("change", () => {
      const text = element.state("checked") ? "On" : "Off";
      const row = element.closest(".switch-row");
      row.querySelector(".state-label").textContent = text;
      document.querySelector("#status").textContent = element.id + ": " + text;
    });
  }
  document.querySelector("#set-on").on("click", () => {
    for (const control of controls()) control.setChecked(true);
  });
  document.querySelector("#set-off").on("click", () => {
    for (const control of controls()) control.setChecked(false);
  });
  document.querySelector("#disable").on("click", () => {
    const disable = !native.matches(":disabled");
    for (const control of controls()) control.setDisabled(disable);
  });
};
