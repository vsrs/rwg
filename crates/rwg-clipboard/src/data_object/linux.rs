//! Linux offers stay on the UI thread. The host owns the connection and
//! supplies delayed conversions. Local offers need no display.
use super::*;
use std::{cell::RefCell, rc::Rc};
use url::Url;

type Result<T> = std::result::Result<T, ClipboardError>;
type Provider = Box<dyn Fn() -> Result<DataObject>>;
type Reader = Box<dyn Fn(&DataFormat, usize) -> Result<SelectionData>>;
thread_local! {
    static CLIPBOARD: RefCell<Option<Provider>> = const { RefCell::new(None) };
}
#[doc(hidden)]
pub fn install_selection(provider: impl Fn() -> Result<DataObject> + 'static) {
    CLIPBOARD.replace(Some(Box::new(provider)));
}

#[derive(Clone, Debug)]
pub struct DataFormat {
    /// X11 atom, or zero for Wayland MIME types and local objects.
    pub atom: u32,
    pub target: String,
}
impl DataFormat {
    pub fn name(&self) -> Option<String> {
        Some(self.target.clone())
    }
    pub fn native(&self) -> u32 {
        self.atom
    }
}

/// Actual property type can differ from the requested target.
#[derive(Clone, Debug)]
pub struct SelectionData {
    pub ty: String,
    pub bits: u8,
    pub bytes: Rc<[u8]>,
}

#[derive(Default)]
struct Offer {
    formats: RefCell<Vec<DataFormat>>,
    values: RefCell<Vec<Result<SelectionData>>>,
    reader: Option<Reader>,
}
#[derive(Clone)]
pub struct DataObject(Rc<Offer>);
const URI: &str = "text/uri-list";
const LIMIT: usize = 64 * 1024 * 1024;

impl DataObject {
    pub fn from_clipboard() -> Result<Self> {
        CLIPBOARD.with_borrow(|p| {
            p.as_ref()
                .ok_or_else(|| ClipboardError("no Linux clipboard host".into()))?()
        })
    }
    pub fn empty() -> Result<Self> {
        Ok(Self(Rc::default()))
    }
    #[doc(hidden)]
    pub fn delayed(
        formats: Vec<DataFormat>,
        read: impl Fn(&DataFormat, usize) -> Result<SelectionData> + 'static,
    ) -> Self {
        Self(Rc::new(Offer {
            formats: formats.into(),
            reader: Some(Box::new(read)),
            ..Default::default()
        }))
    }
    /// Identity of this UI-thread offer, including its clones.
    pub fn native(&self) -> *const () {
        Rc::as_ptr(&self.0).cast()
    }
    pub fn formats(&self) -> Result<Vec<DataFormat>> {
        Ok(self.0.formats.borrow().clone())
    }
    pub fn read(&self, format: &DataFormat) -> Result<SelectionData> {
        self.read_bounded(format, LIMIT)
    }
    fn read_bounded(&self, format: &DataFormat, limit: usize) -> Result<SelectionData> {
        let formats = self.0.formats.borrow();
        let i = formats
            .iter()
            .position(|f| f.target == format.target && f.atom == format.atom)
            .ok_or_else(|| ClipboardError("unknown target".into()))?;
        let data = if let Some(read) = &self.0.reader {
            read(&formats[i], limit)?
        } else {
            self.0.values.borrow()[i].clone()?
        };
        if data.bytes.len() > limit {
            return Err(ClipboardError("selection exceeds read limit".into()));
        }
        Ok(data)
    }
    /// A drag source may stop serving immediately after Finished. Retain
    /// individual failures alongside successes, with one shared byte budget.
    pub fn snapshot(&self) -> Self {
        let formats = self.0.formats.borrow().clone();
        let mut left = LIMIT;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let values = formats
            .iter()
            .map(|f| {
                if left == 0 || std::time::Instant::now() >= deadline {
                    return Err(ClipboardError("drop snapshot limit reached".into()));
                }
                let data = self.read_bounded(f, left)?;
                left -= data.bytes.len();
                Ok(data)
            })
            .collect::<Vec<_>>();
        Self(Rc::new(Offer {
            formats: formats.into(),
            values: values.into(),
            reader: None,
        }))
    }
    pub fn set_bytes(&self, target: &str, bytes: &[u8]) -> Result<()> {
        if self.0.reader.is_some()
            || target.is_empty()
            || target.contains('\0')
            || target.len() > 1024
            || bytes.len() > LIMIT
        {
            return Err(ClipboardError("invalid or read-only selection".into()));
        }
        let mut formats = self.0.formats.borrow_mut();
        let mut values = self.0.values.borrow_mut();
        let data = Ok(SelectionData {
            ty: target.into(),
            bits: 8,
            bytes: bytes.into(),
        });
        if let Some(i) = formats.iter().position(|f| f.target == target) {
            values[i] = data
        } else {
            formats.push(DataFormat {
                atom: 0,
                target: target.into(),
            });
            values.push(data)
        }
        Ok(())
    }
    pub fn set_text(&self, text: &str) -> Result<()> {
        self.set_bytes("UTF8_STRING", text.as_bytes())?;
        self.set_bytes("text/plain;charset=utf-8", text.as_bytes())
    }
    pub fn set_html(&self, html: &str) -> Result<()> {
        self.set_bytes("text/html", html.as_bytes())
    }
    pub fn from_local_paths(paths: Vec<PathBuf>) -> Result<Self> {
        let object = Self::empty()?;
        object.set_files(&paths)?;
        Ok(object)
    }
    pub fn set_files(&self, paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() || paths.len() > 4096 {
            return Err(ClipboardError("invalid path count".into()));
        }
        let mut list = String::new();
        for path in paths {
            let url = Url::from_file_path(path)
                .ok()
                .filter(|_| !path.as_os_str().as_encoded_bytes().contains(&0))
                .ok_or_else(|| ClipboardError("expected absolute local paths".into()))?;
            list.push_str(url.as_str());
            list.push_str("\r\n");
        }
        self.set_bytes(URI, list.as_bytes())
    }
    pub fn has_files(&self) -> bool {
        self.0.formats.borrow().iter().any(|f| f.target == URI)
    }
    pub fn files(&self) -> Result<Vec<DroppedFile>> {
        let formats = self.0.formats.borrow();
        let f = formats
            .iter()
            .find(|f| f.target == URI)
            .ok_or_else(|| ClipboardError("no URI list".into()))?;
        let data = self.read_bounded(f, 4 * 1024 * 1024)?;
        let invalid = || ClipboardError("expected local file URLs".into());
        let list = std::str::from_utf8(&data.bytes).map_err(|_| invalid())?;
        let paths = list
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .take(4097)
            .map(|l| {
                let url = Url::parse(l).map_err(|_| invalid())?;
                if url.scheme() != "file"
                    || url.host().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err(invalid());
                }
                url.to_file_path()
                    .ok()
                    .filter(|p| !p.as_os_str().as_encoded_bytes().contains(&0))
                    .ok_or_else(invalid)
            })
            .collect::<Result<Vec<_>>>()?;
        if paths.is_empty() || paths.len() > 4096 {
            return Err(invalid());
        }
        Ok(paths.into_iter().map(DroppedFile::from_path).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_keeps_partial_results_and_never_requeries_the_owner() {
        let object = DataObject::delayed(
            vec![
                DataFormat {
                    atom: 1,
                    target: "a".into(),
                },
                DataFormat {
                    atom: 2,
                    target: "b".into(),
                },
            ],
            |f, left| {
                if f.atom == 1 {
                    assert_eq!(left, LIMIT);
                    Ok(SelectionData {
                        ty: "INTEGER".into(),
                        bits: 16,
                        bytes: Rc::from([1, 2]),
                    })
                } else {
                    assert_eq!(left, LIMIT - 2);
                    Err(ClipboardError("gone".into()))
                }
            },
        );
        let saved = object.snapshot();
        drop(object);
        let formats = saved.formats().unwrap();
        assert_eq!(&*saved.read(&formats[0]).unwrap().bytes, &[1, 2]);
        assert_eq!(saved.read(&formats[1]).unwrap_err().0, "gone");
    }
    #[test]
    fn writable_formats_replace_by_name_and_file_urls_round_trip() {
        let path = PathBuf::from("/tmp/a b#c");
        let obj = DataObject::from_local_paths(vec![path.clone()]).unwrap();
        assert_eq!(obj.files().unwrap()[0].path, path);
        obj.set_bytes("application/x-test", b"a").unwrap();
        obj.set_bytes("application/x-test", b"b").unwrap();
        let formats = obj.formats().unwrap();
        assert_eq!(formats.len(), 2);
        assert_eq!(&*obj.read(&formats[1]).unwrap().bytes, b"b");
        assert!(obj.set_files(&["relative".into()]).is_err());
    }
}
