//! DOM event names are independent of optional native receiving.
use crate::EventKind;
#[cfg(feature = "script")]
use crate::{CrudeText, Document};

#[test]
fn drag_event_names_remain_available_without_native_receiving() {
    for (name, kind) in [
        ("dragenter", EventKind::DragEnter),
        ("dragover", EventKind::DragOver),
        ("dragleave", EventKind::DragLeave),
        ("drop", EventKind::Drop),
    ] {
        assert_eq!(EventKind::parse(name), Some(kind));
        assert_eq!(kind.as_str(), name);
    }
}

#[cfg(feature = "script")]
#[test]
fn script_events_do_not_fabricate_native_transfer_data() {
    let mut doc = Document::new();
    doc.load_html("<div id='zone'></div><script>globalThis.offers=[]; const zone=document.getElementById('zone'); for(const type of ['dragenter','dragover','dragleave','drop']) { zone.on(type,e=>offers.push([e.type,e.dataTransfer===undefined])); zone.dispatchEvent(new Event(type)); }</script>");
    doc.pump(&mut CrudeText);
    assert_eq!(
        doc.eval_script("offers.map(e=>e[0]+':'+e[1]).join('|')")
            .unwrap(),
        "\"dragenter:true|dragover:true|dragleave:true|drop:true\""
    );
}
