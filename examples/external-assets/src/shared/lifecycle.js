document.on("document-ready", () => {
  document.querySelector("#rust-veto").on("change", event => host.rustVeto(event.currentTarget.checked));
  document.querySelector("#status").textContent = "Ready: " + document.readyState;
  console.log("LIFECYCLE js ready " + document.readyState);
});
document.on("document-complete", () => console.log("LIFECYCLE js complete " + document.readyState));
document.on("document-unload-request", event => {
  const veto = document.querySelector("#js-veto").checked;
  console.log("LIFECYCLE js request veto=" + veto + " reason=" + event.reason);
  if (veto) {
    event.preventDefault();
    document.querySelector("#status").textContent = "Close vetoed by JavaScript";
  }
});
document.on("document-unload", () => console.log("LIFECYCLE js unload"));
