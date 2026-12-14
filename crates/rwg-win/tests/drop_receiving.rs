#![cfg(all(windows, feature = "system-drag-drop"))]
//! Real COM data objects with headless documents: no fabricated DOM events.
use rwg_engine::drag_drop::{DataObject, DroppedFileKind, NativeDropSession};
use rwg_engine::{
    CrudeText, DropError, DropHandler, DropOutcome, EventKind, FileDropHandler, Window,
};
use rwg_geom::{Point, Size};
use rwg_value::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{E_NOTIMPL, E_UNEXPECTED};
use windows::Win32::System::Com::{
    FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA,
    STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::SHCreateStdEnumFmtEtc;
use windows::core::{BOOL, HRESULT, Ref, Result, implement};

#[derive(Default)]
struct Counts {
    gets: Cell<usize>,
    fail: Cell<bool>,
    released: Cell<bool>,
}
#[implement(IDataObject)]
struct Files {
    block: Vec<u8>,
    counts: Rc<Counts>,
}
impl Drop for Files {
    fn drop(&mut self) {
        self.counts.released.set(true);
    }
}
impl IDataObject_Impl for Files_Impl {
    fn GetData(&self, _: *const FORMATETC) -> Result<STGMEDIUM> {
        self.counts.gets.set(self.counts.gets.get() + 1);
        if self.counts.fail.get() {
            return Err(E_UNEXPECTED.into());
        }
        // SAFETY: allocate, lock and initialize a complete DROPFILES block;
        // ownership passes to the medium, released by the receiving wrapper.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, self.block.len())?;
            let ptr = GlobalLock(handle);
            assert!(!ptr.is_null());
            std::ptr::copy_nonoverlapping(self.block.as_ptr(), ptr.cast(), self.block.len());
            let _ = GlobalUnlock(handle);
            Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: handle },
                ..Default::default()
            })
        }
    }
    fn QueryGetData(&self, fmt: *const FORMATETC) -> HRESULT {
        // SAFETY: IDataObject's caller supplies a valid FORMATETC pointer.
        if unsafe { (*fmt).cfFormat } == CF_HDROP.0 {
            HRESULT(0)
        } else {
            E_NOTIMPL
        }
    }
    fn EnumFormatEtc(&self, _: u32) -> Result<IEnumFORMATETC> {
        // Include an unfamiliar indexed stream format unchanged.
        let formats = [
            FORMATETC {
                cfFormat: CF_HDROP.0,
                dwAspect: 1,
                lindex: -1,
                tymed: 1,
                ..Default::default()
            },
            FORMATETC {
                cfFormat: 0xc123,
                dwAspect: 1,
                lindex: 3,
                tymed: 5,
                ..Default::default()
            },
        ];
        // SAFETY: Shell copies the descriptors into its own enumerator.
        unsafe { SHCreateStdEnumFmtEtc(&formats) }
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
        E_NOTIMPL
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<'_, IAdviseSink>) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(E_NOTIMPL.into())
    }
}
fn source(paths: &[&str]) -> (DataObject, Rc<Counts>) {
    let mut block = vec![0; 20];
    block[..4].copy_from_slice(&20u32.to_le_bytes());
    block[16] = 1;
    for path in paths {
        for c in path.encode_utf16().chain([0]) {
            block.extend_from_slice(&c.to_le_bytes());
        }
    }
    block.extend_from_slice(&[0, 0]);
    let counts = Rc::new(Counts::default());
    let native: IDataObject = Files {
        block,
        counts: counts.clone(),
    }
    .into();
    (DataObject::new(native), counts)
}
const PAGE: &str = r#"<style>*{box-sizing:border-box}body{margin:0}#zone{width:240px;height:180px;padding:20px}#child{height:60px}</style>
<div id="zone"><div id="child">child</div></div><div id="outside">outside</div>
<script>
globalThis.events=[]; globalThis.transfer=null; globalThis.reads=[];
const zone=document.getElementById('zone');
for(const type of ['dragenter','dragover','dragleave','drop']) zone.on(type,e=>{
 events.push([type,e.target.id,e.relatedTarget ? e.relatedTarget.id : null]);
 if (!transfer) transfer=e.dataTransfer;
 if(transfer!==e.dataTransfer) throw Error('transfer identity');
 if(type==='dragover') { if(e.dataTransfer.data!==undefined) throw Error('eager read'); e.preventDefault(); }
 if(type==='drop') { reads.push(e.dataTransfer.data); e.preventDefault(); }
});
</script>"#;
fn pump(w: Window) {
    w.with_document(|d| {
        d.set_viewport(Size::new(400.0, 300.0));
        d.pump(&mut CrudeText);
    })
    .unwrap();
}
fn eval(w: Window, js: &str) -> String {
    w.with_document(|d| d.eval_script(js).unwrap()).unwrap()
}

#[test]
fn file_kinds_use_metadata_and_refresh_at_drop_without_changing_preview() {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = Fixture(std::env::temp_dir().join(format!(
        "rwg-drop-kinds-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir(&root.0).unwrap();
    let file = root.0.join("extensionless \u{6587}\u{4ef6}");
    let folder = root.0.join("directory.txt");
    let missing = root.0.join("missing");
    std::fs::write(&file, b"unchanged").unwrap();
    std::fs::create_dir(&folder).unwrap();
    let paths = [&file, &folder, &missing].map(|p| p.to_str().unwrap());
    let (data, counts) = source(&paths);
    let files = data.files().unwrap();
    assert_eq!(
        files.iter().map(|f| f.kind).collect::<Vec<_>>(),
        [
            DroppedFileKind::File,
            DroppedFileKind::Folder,
            DroppedFileKind::Unknown
        ]
    );
    assert_eq!(files[0].path, file);
    assert_eq!(files[1].name, "directory.txt");
    assert_eq!(
        files.iter().map(|f| f.kind.as_str()).collect::<Vec<_>>(),
        ["file", "folder", "unknown"]
    );
    let w = Window::builder().html(PAGE).open();
    pump(w);
    let mut session = NativeDropSession::prepare(w, data).unwrap();
    for _ in 0..8 {
        assert!(session.over(Point::new(30.0, 30.0), Default::default()));
    }
    assert_eq!(
        eval(w, "transfer.preview.map(f=>f.kind).join('|')"),
        "\"file|folder|unknown\""
    );
    assert_eq!(counts.gets.get(), 2); // Explicit read plus preparation only.
    std::fs::remove_dir(&folder).unwrap();
    std::fs::write(&folder, b"now a file").unwrap();
    std::fs::create_dir(&missing).unwrap();
    assert!(session.over(Point::new(30.0, 30.0), Default::default()));
    assert_eq!(counts.gets.get(), 2);
    assert!(session.drop_at(source(&paths).0, Point::new(30.0, 30.0), Default::default()));
    assert_eq!(
        eval(w, "reads[0].map(f=>f.kind).join('|')"),
        "\"file|file|folder\""
    );
    assert_eq!(
        eval(w, "transfer.preview.map(f=>f.kind).join('|')"),
        "\"file|folder|unknown\""
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
    w.close();
}

#[test]
fn formats_are_metadata_and_long_unicode_file_lists_are_owned() {
    let long = format!("C:\\{}\\file.txt", "long".repeat(100));
    let (data, counts) = source(&["C:\\folder", "C:\\test\\\u{6587}\u{4ef6}.txt", &long]);
    assert!(data.has_files());
    let formats = data.formats().unwrap();
    assert_eq!(formats.len(), 2);
    assert_eq!(formats[1].native().lindex, 3);
    assert_eq!(formats[1].native().tymed, 5);
    assert_eq!(counts.gets.get(), 0);
    let files = data.files().unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[0].name, "folder");
    assert_eq!(files[1].name, "\u{6587}\u{4ef6}.txt");
    assert_eq!(files[2].path.to_string_lossy(), long);
    drop(data);
    assert_eq!(files[2].name, "file.txt");
}

#[test]
fn default_files_share_preview_and_read_the_actual_drop_object() {
    let w = Window::builder().html(PAGE).open();
    pump(w);
    let (enter, counts) = source(&["C:\\before.txt"]);
    let mut session = NativeDropSession::prepare(w, enter).unwrap();
    for _ in 0..8 {
        assert!(session.over(Point::new(30.0, 30.0), Default::default()));
    }
    assert_eq!(counts.gets.get(), 1);
    assert_eq!(eval(w, "transfer.preview[0].name"), "\"before.txt\"");
    assert!(session.over(Point::new(10.0, 10.0), Default::default()));
    assert_eq!(
        eval(w, "events.filter(e=>e[0]==='dragleave')[0][2]"),
        "\"zone\""
    );
    let (actual, actual_counts) = source(&["C:\\after.txt", "C:\\folder"]);
    assert!(session.drop_at(actual, Point::new(30.0, 30.0), Default::default()));
    assert_eq!(actual_counts.gets.get(), 1);
    assert!(counts.released.get());
    assert!(actual_counts.released.get());
    assert_eq!(
        eval(w, "reads[0].map(f=>f.name).join('|')"),
        "\"after.txt|folder\""
    );
    assert_eq!(eval(w, "transfer.preview[0].name"), "\"before.txt\"");
    w.close();
}

struct Hooks {
    trace: Rc<RefCell<Vec<String>>>,
    fail: bool,
    reject: bool,
}
// This payload deliberately has no Clone implementation.
struct Payload(usize);
impl DropHandler for Hooks {
    type Payload = Payload;
    fn prepare(&mut self, _: &DataObject) -> std::result::Result<Payload, DropError> {
        self.trace.borrow_mut().push("prepare".into());
        if self.reject {
            Err(DropError::Rejected)
        } else {
            Ok(Payload(41))
        }
    }
    fn preview(&self, p: &Payload) -> Value {
        self.trace.borrow_mut().push("preview".into());
        Value::from(p.0 as i32)
    }
    fn read(&mut self, _: &DataObject, p: &mut Payload) -> std::result::Result<Value, DropError> {
        self.trace.borrow_mut().push("read".into());
        p.0 += 1;
        if self.fail {
            Err(DropError::Data("test unavailable".into()))
        } else {
            Ok(Value::bytes(vec![0, 42, 255]))
        }
    }
    fn finish(&mut self, s: &DataObject, p: Payload, o: DropOutcome) {
        assert!(s.has_files());
        self.trace
            .borrow_mut()
            .push(format!("finish {} {o:?}", p.0));
    }
}
fn hooks(fail: bool, reject: bool) -> (Window, Rc<RefCell<Vec<String>>>) {
    let trace = Rc::new(RefCell::new(Vec::new()));
    let w = Window::builder()
        .html(PAGE)
        .drop_handler(Hooks {
            trace: trace.clone(),
            fail,
            reject,
        })
        .open();
    pump(w);
    (w, trace)
}

#[test]
fn typed_payload_lazy_bytes_and_finish_are_exactly_once() {
    let (w, trace) = hooks(false, false);
    w.with_document(|d| {
        let zone = d.query("#zone").unwrap();
        d.on(zone, EventKind::Drop, |_, e| {
            assert_eq!(e.drop_payload::<Payload>().unwrap().0, 42)
        });
    })
    .unwrap();
    let (s, _) = source(&["C:\\file"]);
    let mut session = NativeDropSession::prepare(w, s).unwrap();
    assert!(session.over(Point::new(30.0, 30.0), Default::default()));
    assert_eq!(&*trace.borrow(), &["prepare", "preview"]);
    let (s, _) = source(&["C:\\file"]);
    assert!(session.drop_at(s, Point::new(30.0, 30.0), Default::default()));
    assert_eq!(
        eval(w, "Array.from(new Uint8Array(reads[0])).join(',')"),
        "\"0,42,255\""
    );
    assert_eq!(
        &*trace.borrow(),
        &[
            "prepare",
            "preview",
            "read",
            "finish 42 Dropped { accepted: true }"
        ]
    );
    w.close();
}

#[test]
fn rejection_failure_cancellation_and_window_close_release_one_payload() {
    let (w, trace) = hooks(false, true);
    assert!(matches!(
        NativeDropSession::prepare(w, source(&["C:\\file"]).0),
        Err(DropError::Rejected)
    ));
    assert_eq!(&*trace.borrow(), &["prepare"]);
    w.close();
    let (w, trace) = hooks(true, false);
    let session = NativeDropSession::prepare(w, source(&["C:\\file"]).0).unwrap();
    assert!(!session.drop_at(
        source(&["C:\\file"]).0,
        Point::new(30.0, 30.0),
        Default::default()
    ));
    assert_eq!(eval(w, "reads.length"), "0");
    assert_eq!(
        trace
            .borrow()
            .iter()
            .filter(|s| s.starts_with("finish"))
            .count(),
        1
    );
    assert!(trace.borrow().last().unwrap().contains("Failed(Data("));
    // The same handler is reusable after failure.
    trace.borrow_mut().clear();
    drop(NativeDropSession::prepare(w, source(&["C:\\file"]).0).unwrap());
    assert_eq!(trace.borrow().last().unwrap(), "finish 41 Aborted");
    trace.borrow_mut().clear();
    let session = NativeDropSession::prepare(w, source(&["C:\\file"]).0).unwrap();
    w.close();
    drop(session);
    assert_eq!(trace.borrow().last().unwrap(), "finish 41 WindowClosed");
}

#[test]
fn nonaccepting_target_does_not_materialize_data() {
    let w = Window::builder()
        .html("<div style='width:100px;height:100px'>No receiver</div>")
        .open();
    pump(w);
    let (s, counts) = source(&["C:\\file"]);
    let session = NativeDropSession::prepare(w, s).unwrap();
    assert!(!session.drop_at(
        source(&["C:\\file"]).0,
        Point::new(5.0, 5.0),
        Default::default()
    ));
    assert_eq!(counts.gets.get(), 1);
    w.close();
}

#[test]
fn default_handler_reports_disappearing_data_without_a_drop() {
    let (s, counts) = source(&["C:\\file"]);
    let mut handler = FileDropHandler;
    let mut files = handler.prepare(&s).unwrap();
    counts.fail.set(true);
    assert!(matches!(
        handler.read(&s, &mut files),
        Err(DropError::Data(_))
    ));
}

#[test]
fn native_read_can_reenter_the_document_and_close_without_stranding_payload() {
    struct Reenter {
        window: Rc<Cell<Option<Window>>>,
        finishes: Rc<Cell<usize>>,
    }
    impl DropHandler for Reenter {
        type Payload = ();
        fn prepare(&mut self, _: &DataObject) -> std::result::Result<(), DropError> {
            Ok(())
        }
        fn preview(&self, _: &()) -> Value {
            Value::Null
        }
        fn read(&mut self, _: &DataObject, _: &mut ()) -> std::result::Result<Value, DropError> {
            let w = self.window.get().unwrap();
            // This would return Busy if native reading held the document.
            w.with_document(|d| assert!(d.query("#zone").is_some()))
                .unwrap();
            w.close();
            Ok(Value::Null)
        }
        fn finish(&mut self, source: &DataObject, _: (), outcome: DropOutcome) {
            assert_eq!(outcome, DropOutcome::WindowClosed);
            assert!(source.has_files());
            self.finishes.set(self.finishes.get() + 1);
        }
    }
    let window = Rc::new(Cell::new(None));
    let finishes = Rc::new(Cell::new(0));
    let w = Window::builder()
        .html(PAGE)
        .drop_handler(Reenter {
            window: window.clone(),
            finishes: finishes.clone(),
        })
        .open();
    window.set(Some(w));
    pump(w);
    let session = NativeDropSession::prepare(w, source(&["C:\\file"]).0).unwrap();
    let (data, counts) = source(&["C:\\file"]);
    assert!(!session.drop_at(data, Point::new(30.0, 30.0), Default::default()));
    assert_eq!(finishes.get(), 1);
    assert!(counts.released.get());
}

#[test]
fn unwinding_hooks_restore_the_handler_and_finish_once_after_preparation() {
    struct Panics {
        phase: u8,
        finishes: Rc<Cell<usize>>,
    }
    impl DropHandler for Panics {
        type Payload = ();
        fn prepare(&mut self, _: &DataObject) -> std::result::Result<(), DropError> {
            assert_ne!(self.phase, 0, "prepare panic");
            Ok(())
        }
        fn preview(&self, _: &()) -> Value {
            assert_ne!(self.phase, 1, "preview panic");
            Value::Null
        }
        fn read(&mut self, _: &DataObject, _: &mut ()) -> std::result::Result<Value, DropError> {
            assert_ne!(self.phase, 2, "read panic");
            Ok(Value::Null)
        }
        fn finish(&mut self, _: &DataObject, _: (), _: DropOutcome) {
            self.finishes.set(self.finishes.get() + 1);
            assert_ne!(self.phase, 3, "finish panic");
        }
    }
    for phase in 0..4 {
        let finishes = Rc::new(Cell::new(0));
        let w = Window::builder()
            .html(PAGE)
            .drop_handler(Panics {
                phase,
                finishes: finishes.clone(),
            })
            .open();
        pump(w);
        for repetition in 1..=2 {
            match NativeDropSession::prepare(w, source(&["C:\\file"]).0) {
                Ok(session) => {
                    session.drop_at(
                        source(&["C:\\file"]).0,
                        Point::new(30.0, 30.0),
                        Default::default(),
                    );
                }
                Err(error) => assert_eq!(error, DropError::HandlerPanicked),
            }
            assert_eq!(finishes.get(), if phase == 0 { 0 } else { repetition });
        }
        w.close();
    }
}
