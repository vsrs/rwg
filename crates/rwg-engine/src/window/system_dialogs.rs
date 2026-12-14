//! Optional owned native file/folder selection (ADR-0285, ADR-0303). No file contents are read
//! or written. Async callbacks run at the next host queue drain, not inline.
use super::{Op, Platform, Slot, Window, queue, with};
#[cfg(feature = "script")]
use rwg_value::names::ident;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

/// The native picker variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDialogKind {
    Open,
    Save,
    Folder,
}

/// One named native filter, for example `Text` with `*.txt` and `*.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub patterns: Vec<String>,
}

impl FileFilter {
    pub fn new(
        name: impl Into<String>,
        patterns: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            patterns: patterns.into_iter().map(Into::into).collect(),
        }
    }
}

/// Options shared by native open/save. `path` is an absolute initial folder
/// or filename; `name` optionally overrides its filename. Multiple selection
/// is valid for open only. No extension or title is forced by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDialogOptions {
    pub caption: Option<String>,
    pub path: Option<PathBuf>,
    pub name: Option<String>,
    pub extension: Option<String>,
    pub filters: Vec<FileFilter>,
    pub multiple: bool,
}

/// Existing folder selection. `path` is an absolute initial directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderDialogOptions {
    pub caption: Option<String>,
    pub path: Option<PathBuf>,
    pub multiple: bool,
}

impl From<FolderDialogOptions> for FileDialogOptions {
    fn from(options: FolderDialogOptions) -> Self {
        Self {
            caption: options.caption,
            path: options.path,
            multiple: options.multiple,
            ..Default::default()
        }
    }
}

/// User cancellation is `Ok(None)`, never an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemDialogError {
    Unsupported,
    NotReady,
    Closed,
    Busy,
    Aborted,
    InvalidOptions(String),
    Native { code: i32, message: String },
}

impl std::fmt::Display for SystemDialogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("system file dialogs are unsupported by this host"),
            Self::NotReady => f.write_str("the owner has no native window yet"),
            Self::Closed => f.write_str("the owner window is closed"),
            Self::Busy => f.write_str("a file dialog is already pending or active"),
            Self::Aborted => {
                f.write_str("the file dialog was aborted by owner closure or page replacement")
            }
            Self::InvalidOptions(message) => write!(f, "invalid file dialog options: {message}"),
            Self::Native { code, message } => write!(
                f,
                "native file dialog error 0x{:08X}: {message}",
                *code as u32
            ),
        }
    }
}
impl std::error::Error for SystemDialogError {}

/// Native host selection; save and single open must contain exactly one path.
pub type FileDialogResult = Result<Option<Vec<PathBuf>>, SystemDialogError>;
/// Invoked once by a backend on the owning UI thread; not a Send callback.
pub type FileDialogCompletion = Box<dyn FnOnce(FileDialogResult)>;

impl FileDialogOptions {
    pub fn validate(&self, kind: FileDialogKind) -> Result<(), SystemDialogError> {
        let bad = |s: &str| SystemDialogError::InvalidOptions(s.into());
        if kind == FileDialogKind::Save && self.multiple {
            return Err(bad("save does not support multiple selection"));
        }
        if kind == FileDialogKind::Folder
            && (self.name.is_some() || self.extension.is_some() || !self.filters.is_empty())
        {
            return Err(bad(
                "folder selection does not accept name, extension or filters",
            ));
        }
        if self.caption.as_ref().is_some_and(|s| s.contains('\0')) {
            return Err(bad("caption contains NUL"));
        }
        if self
            .name
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.contains(['\0', '/', '\\']))
        {
            return Err(bad("name must be a filename"));
        }
        if self.extension.as_ref().is_some_and(|s| {
            s.is_empty() || s.starts_with('.') || s.contains(['\0', '/', '\\', ';', '|'])
        }) {
            return Err(bad("extension must be a suffix without a leading dot"));
        }
        if self
            .path
            .as_ref()
            .is_some_and(|p| !p.is_absolute() || p.as_os_str().as_encoded_bytes().contains(&0))
        {
            return Err(bad("path must be absolute and contain no NUL"));
        }
        for filter in &self.filters {
            if filter.name.is_empty()
                || filter.name.contains('\0')
                || filter.patterns.is_empty()
                || filter
                    .patterns
                    .iter()
                    .any(|p| p.is_empty() || p.contains(['\0', ';', '|']))
            {
                return Err(bad(
                    "each filter needs a name and nonempty individual wildcard patterns",
                ));
            }
        }
        Ok(())
    }
}

struct Request {
    token: u64,
    kind: FileDialogKind,
    options: FileDialogOptions,
    started: Cell<bool>,
    aborted: Cell<bool>,
    callback: RefCell<Option<FileDialogCompletion>>,
}

thread_local! {
    static REQUESTS: RefCell<HashMap<Window, Rc<Request>>> = RefCell::default();
    static READY: RefCell<VecDeque<Box<dyn FnOnce()>>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn defer(f: impl FnOnce() + 'static) {
    READY.with(|ready| ready.borrow_mut().push_back(Box::new(f)));
    crate::host::wake();
}

/// Snapshot one callback batch before running operations. An immediate fake
/// backend completion cannot make an async API call invoke its callback inline.
pub(super) fn run_completions() {
    let allowed = with(|w| {
        if w.running || w.depth != 0 {
            return false;
        }
        w.running = true;
        true
    });
    if !allowed {
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            with(|w| w.running = false);
        }
    }
    let _reset = Reset;
    let batch = READY.with(|r| std::mem::take(&mut *r.borrow_mut()));
    for callback in batch {
        callback();
    }
}

fn owner_platform(owner: Window) -> Result<Rc<dyn Platform>, SystemDialogError> {
    with(|w| {
        let entry = w.entry(owner).ok_or(SystemDialogError::Closed)?;
        if !matches!(entry.slot, Slot::Open) {
            return Err(SystemDialogError::NotReady);
        }
        w.platform.clone().ok_or(SystemDialogError::NotReady)
    })
}

fn reserve(
    owner: Window,
    kind: FileDialogKind,
    options: FileDialogOptions,
    callback: Option<FileDialogCompletion>,
) -> Result<Rc<Request>, SystemDialogError> {
    REQUESTS.with(|requests| {
        let mut requests = requests.borrow_mut();
        if requests.contains_key(&owner) {
            return Err(SystemDialogError::Busy);
        }
        let token = NEXT.with(|n| {
            let v = n.get().checked_add(1).expect("dialog token exhausted");
            n.set(v);
            v
        });
        let request = Rc::new(Request {
            token,
            kind,
            options,
            started: Cell::new(false),
            aborted: Cell::new(false),
            callback: RefCell::new(callback),
        });
        requests.insert(owner, request.clone());
        Ok(request)
    })
}

fn release(owner: Window, token: u64) {
    REQUESTS.with(|r| {
        let mut r = r.borrow_mut();
        if r.get(&owner).is_some_and(|r| r.token == token) {
            r.remove(&owner);
        }
    });
}

fn checked(result: FileDialogResult, kind: FileDialogKind, multiple: bool) -> FileDialogResult {
    if let Ok(Some(paths)) = &result
        && (paths.is_empty()
            || (kind == FileDialogKind::Save || !multiple) && paths.len() != 1
            || paths.iter().any(|p| !p.is_absolute()))
    {
        return Err(SystemDialogError::Native {
            code: 0,
            message: "backend returned invalid selection".into(),
        });
    }
    result
}

pub(crate) fn sync(
    owner: Window,
    kind: FileDialogKind,
    options: FileDialogOptions,
) -> FileDialogResult {
    options.validate(kind)?;
    let platform = owner_platform(owner)?;
    let request = reserve(owner, kind, options, None)?;
    struct Release(Window, u64);
    impl Drop for Release {
        fn drop(&mut self) {
            release(self.0, self.1);
        }
    }
    let _release = Release(owner, request.token);
    let result = platform.file_dialog(owner, kind, &request.options);
    if request.aborted.get() {
        return Err(SystemDialogError::Aborted);
    }
    checked(result, kind, request.options.multiple)
}

pub(crate) fn asynchronous(
    owner: Window,
    kind: FileDialogKind,
    options: FileDialogOptions,
    completion: FileDialogCompletion,
) {
    let valid = options
        .validate(kind)
        .and_then(|_| with(|w| w.entry(owner).map(|_| ()).ok_or(SystemDialogError::Closed)));
    if let Err(error) = valid {
        defer(move || completion(Err(error)));
        return;
    }
    // Retain the completion until reservation succeeds, so Busy is asynchronous too.
    let callback = Rc::new(RefCell::new(Some(completion)));
    let copy = callback.clone();
    let forward: FileDialogCompletion = Box::new(move |result| {
        let done = copy.borrow_mut().take();
        if let Some(done) = done {
            done(result);
        }
    });
    match reserve(owner, kind, options, Some(forward)) {
        Ok(request) => queue(Op::FileDialog(owner, request.token)),
        Err(error) => defer(move || {
            let done = callback.borrow_mut().take();
            if let Some(done) = done {
                done(Err(error));
            }
        }),
    }
}

pub(super) fn start_async(owner: Window, token: u64, platform: Option<&Rc<dyn Platform>>) {
    let request = REQUESTS.with(|r| r.borrow().get(&owner).filter(|r| r.token == token).cloned());
    let Some(request) = request else { return };
    if request.started.replace(true) {
        return;
    }
    let finish = move |result| {
        release(owner, token);
        let done = request.callback.borrow_mut().take();
        if let Some(done) = done {
            let result = if request.aborted.get() {
                Err(SystemDialogError::Aborted)
            } else {
                checked(result, request.kind, request.options.multiple)
            };
            defer(move || done(result));
        }
    };
    let ready = owner_platform(owner);
    match (ready, platform) {
        (Ok(_), Some(platform)) => {
            let request = REQUESTS.with(|r| r.borrow().get(&owner).cloned()).unwrap();
            platform.file_dialog_async(
                owner,
                request.kind,
                request.options.clone(),
                Box::new(finish),
            );
        }
        (Err(error), _) => finish(Err(error)),
        _ => finish(Err(SystemDialogError::NotReady)),
    }
}

/// Invalidate requests before old page state is released. Completion is deferred.
pub(crate) fn cancel_owner(owner: Window) {
    let request = REQUESTS.with(|r| r.borrow_mut().remove(&owner));
    if let Some(request) = request {
        request.aborted.set(true);
        if let Some(done) = request.callback.borrow_mut().take() {
            defer(move || done(Err(SystemDialogError::Aborted)));
        }
        if let Ok(platform) = owner_platform(owner) {
            platform.cancel_file_dialog(owner);
        }
    }
}

pub(crate) fn cancel_document(doc: crate::host::DocId) {
    if let Some(owner) = super::window_of(doc) {
        cancel_owner(owner);
    }
}

impl Window {
    /// Select existing folders synchronously. Native user cancel is None.
    pub fn open_folder(self, options: FolderDialogOptions) -> FileDialogResult {
        sync(self, FileDialogKind::Folder, options.into())
    }
    /// Select folders on a later host turn. Completion never runs inline.
    pub fn open_folder_async(
        self,
        options: FolderDialogOptions,
        completion: impl FnOnce(FileDialogResult) + 'static,
    ) {
        asynchronous(
            self,
            FileDialogKind::Folder,
            options.into(),
            Box::new(completion),
        );
    }
    /// Select one or more existing paths synchronously. Native user cancel is None.
    pub fn open_file(self, options: FileDialogOptions) -> FileDialogResult {
        sync(self, FileDialogKind::Open, options)
    }
    /// Select a destination synchronously; this does not write a file.
    pub fn save_file(
        self,
        options: FileDialogOptions,
    ) -> Result<Option<PathBuf>, SystemDialogError> {
        sync(self, FileDialogKind::Save, options).map(|paths| paths.map(|mut p| p.remove(0)))
    }
    /// Select paths on a later host turn. Completion never runs in this call.
    pub fn open_file_async(
        self,
        options: FileDialogOptions,
        completion: impl FnOnce(FileDialogResult) + 'static,
    ) {
        asynchronous(self, FileDialogKind::Open, options, Box::new(completion));
    }
    /// Select a destination on a later host turn, without writing it.
    pub fn save_file_async(
        self,
        options: FileDialogOptions,
        completion: impl FnOnce(Result<Option<PathBuf>, SystemDialogError>) + 'static,
    ) {
        asynchronous(
            self,
            FileDialogKind::Save,
            options,
            Box::new(move |r| completion(r.map(|p| p.map(|mut p| p.remove(0))))),
        );
    }
}

#[cfg(feature = "script")]
impl FileDialogOptions {
    pub(crate) fn from_script(
        value: &rwg_value::Value,
        kind: FileDialogKind,
    ) -> Result<Self, SystemDialogError> {
        use rwg_value::Value;
        let bad = |s: &str| SystemDialogError::InvalidOptions(s.into());
        if !matches!(value, Value::Map(_)) {
            return Err(bad("expected an options object"));
        }
        let string = |key: &str| -> Result<Option<String>, SystemDialogError> {
            match value.get(key) {
                None | Some(Value::Undefined) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.to_string())),
                _ => Err(bad(&format!("{key} must be a string"))),
            }
        };
        let path = string(ident::PATH)?
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.starts_with("file:") {
                    // Match rwg-resources: wasm32-unknown-unknown has no
                    // filesystem path model for file URLs.
                    #[cfg(any(unix, windows, target_os = "wasi"))]
                    {
                        crate::Url::parse(&s)
                            .ok()
                            .and_then(|u| u.to_file_path().ok())
                            .ok_or_else(|| bad("invalid file URL"))
                    }
                    #[cfg(not(any(unix, windows, target_os = "wasi")))]
                    {
                        Err(SystemDialogError::Unsupported)
                    }
                } else if s.contains("://") {
                    Err(bad("path must be a filesystem path or file URL"))
                } else {
                    Ok(PathBuf::from(s))
                }
            })
            .transpose()?;
        let multiple = match value.get(ident::MULTIPLE) {
            None | Some(Value::Undefined) => false,
            Some(Value::Bool(v)) => *v,
            _ => return Err(bad("multiple must be boolean")),
        };
        let mut filters = Vec::new();
        if let Some(filter) = string("filter")? {
            let parts: Vec<_> = filter.split('|').collect();
            if parts.len() % 2 != 0 || parts.is_empty() {
                return Err(bad("filter requires label|pattern pairs"));
            }
            for pair in parts.as_chunks::<2>().0 {
                filters.push(FileFilter::new(pair[0], pair[1].split(';').map(str::trim)));
            }
        }
        let options = Self {
            caption: string(ident::CAPTION)?,
            path,
            name: string(ident::NAME)?,
            extension: string("extension")?,
            filters,
            multiple,
        };
        options.validate(kind)?;
        Ok(options)
    }
}

#[cfg(feature = "script")]
pub(crate) fn to_script(
    result: FileDialogResult,
    multiple: bool,
    kind: FileDialogKind,
) -> Result<rwg_value::Value, SystemDialogError> {
    use rwg_value::Value;
    let Some(paths) = result? else {
        return Ok(Value::Null);
    };
    #[cfg(not(any(unix, windows, target_os = "wasi")))]
    {
        let _ = (paths, multiple, kind);
        Err(SystemDialogError::Unsupported)
    }
    #[cfg(any(unix, windows, target_os = "wasi"))]
    {
        let urls = paths
            .into_iter()
            .map(|p| {
                let url = if kind == FileDialogKind::Folder {
                    crate::Url::from_directory_path(p)
                } else {
                    crate::Url::from_file_path(p)
                };
                url.map(|u| Value::string(u.as_str()))
                    .map_err(|_| SystemDialogError::Native {
                        code: 0,
                        message: "selected path cannot be represented as a file URL".into(),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if multiple {
            Ok(Value::Array(urls))
        } else {
            urls.into_iter().next().ok_or(SystemDialogError::Native {
                code: 0,
                message: "empty selection".into(),
            })
        }
    }
}
