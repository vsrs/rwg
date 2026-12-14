use rwg::{Document, Size};

pub const PAGE: &str = r##"
<script>
  globalThis.lifecycleTrace = ["first-script"];
  globalThis.sawLaterMarkup = document.querySelector("#later") !== null;
  Promise.resolve().then(() => lifecycleTrace.push("microtask"));
  const trace = (name) => () => lifecycleTrace.push(name);
  window.addEventListener("activate", trace("activate"));
  window.addEventListener("deactivate", trace("deactivate"));
</script>
<style>#later { width: 120px; height: 40px; }</style>
<div id="later">Parsed before scripts run</div>
<script>lifecycleTrace.push("last-script");</script>
"##;

/// Parsing and synchronous scripts, without building the first frame yet.
pub fn load() -> Document {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    document.load_html(PAGE);
    document
}

/// A headless host's next step. A real host supplies its own text measurer
/// and replays the resulting display list through its renderer.
pub fn build_frame(document: &mut Document) -> bool {
    document.pump(&mut rwg::CrudeText)
}
