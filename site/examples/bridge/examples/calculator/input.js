const display = $("#display");
let entry = "0", left = 0, pending = "", replace = true;

function clear() {
  entry = "0";
  left = 0;
  pending = "";
  replace = true;
  $("#last").textContent = "";
}

function apply(op, a, b) {
  const value = calculate(op, a, b);
  entry = Number.isFinite(value) ? String(+value.toPrecision(12)) : "Error";
  replace = true;
}

function press(key) {
  if (key === "C") {
    clear();
  } else if (/^[0-9.]$/.test(key)) {
    if (entry === "Error") clear();
    if (replace) entry = "0";
    replace = false;
    if (key === "." && !entry.includes(".")) entry += ".";
    if (key !== "." && entry.length < 12) {
      entry = entry === "0" ? key : entry + key;
    }
  } else if (entry !== "Error") {
    if (["+", "-", "*", "/", "^", "="].includes(key)) {
      if (pending && !replace) apply(pending, left, Number(entry));
      pending = key === "=" ? "" : key;
      left = Number(entry);
      replace = true;
    } else {
      apply(key, Number(entry), 0);
      if (pending) replace = false;
    }
  }
  display.textContent = entry;
}

$("#calculator").on("click", "button", function () {
  press(this.textContent);
});
