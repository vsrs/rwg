document.on("keydown", event => {
  if (event.ctrlKey || event.altKey || event.metaKey) return;
  let key = event.key;
  if (key === "Enter") key = "=";
  if (key === "Escape") key = "C";
  if (!/^[0-9.+*\/=C-]$/.test(key) && key !== "^") return;
  event.preventDefault();
  press(key);
});
