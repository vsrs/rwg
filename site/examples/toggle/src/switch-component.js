// A real rwg component. The inner button supplies focus and label semantics.
class Switch extends Element {
  attached() {
    if (!this.state("switch-initialized")) {
      this.state("checked", this.hasAttribute("checked"));
      this.state("switch-initialized", true);
    }
    this._deactivate = window.on("deactivate", () => this.cancelPress());
  }

  render() {
    return <button key="control" id={this.id + "-control"} type="button"
      class="switch js-switch-component" role="switch"
      disabled={this.hasAttribute("disabled")}
      aria-label={this.getAttribute("aria-label") || "Switch"}
      aria-checked={this.getChecked() ? "true" : "false"}>
      <span key="thumb" class="switch-thumb" />
    </button>;
  }

  ["on click at button"](event, button) {
    if (!this.isDisabled(button)) this.setChecked(!this.getChecked());
  }

  ["on keydown at button"](event, button) {
    if (this.isDisabled(button)) { this.cancelPress(); return; }
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === " " || event.key === "Spacebar") {
      event.preventDefault();
      if (!event.repeat) this.state("key-pressed", true);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      this.cancelPress();
      this.setChecked(event.key === "ArrowRight");
    } else if (event.key === "Escape") this.cancelPress();
  }

  ["on keyup at button"](event, button) {
    const modified = event.ctrlKey || event.altKey || event.metaKey;
    if (this.isDisabled(button) || modified) {
      this.cancelPress();
      return;
    }
    if (event.key === " " || event.key === "Spacebar") {
      event.preventDefault();
      const armed = this.state("key-pressed");
      this.cancelPress();
      if (armed) this.setChecked(!this.getChecked());
    }
  }

  // focusout bubbles from the inner button; blur does not.
  ["on focusout at button"]() { this.cancelPress(); }
  ["on mousedown at button"]() { this.cancelPress(); }

  getChecked() { return this.state("checked"); }

  setChecked(on, notify = true) {
    if (typeof on !== "boolean" || typeof notify !== "boolean") {
      throw new TypeError("setChecked expects booleans");
    }
    if (this.getChecked() === on) return false;
    this.state("checked", on);
    this.componentUpdate();
    if (notify) {
      this.dispatchEvent(new Event("input", { bubbles: true }));
      this.dispatchEvent(new Event("change", { bubbles: true }));
    }
    return true;
  }

  cancelPress() { this.state("key-pressed", false); }

  isDisabled(button = this.querySelector("button")) {
    // Host disabled takes effect before the deferred render updates the
    // button; button :disabled also includes an inherited disabled fieldset.
    if (this.hasAttribute("disabled")) return true;
    return button !== null && button.matches(":disabled");
  }

  setDisabled(on) {
    if (typeof on !== "boolean") {
      throw new TypeError("setDisabled expects a boolean");
    }
    this.cancelPress();
    if (on) this.setAttribute("disabled", "");
    else this.removeAttribute("disabled");
  }

  attributeChanged(name, oldValue, newValue) {
    if (name === "disabled") {
      this.cancelPress();
      this.componentUpdate();
    }
    if (name === "checked") this.setChecked(newValue !== null);
  }

  detached() {
    window.off(this._deactivate);
    this.cancelPress();
  }
}
