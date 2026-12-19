//! Native path selection (ADR-0285, ADR-0303). The engine owns request
//! tokens and callback delivery. Keep panels alive only while presented.
use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSModalResponse, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSWindow,
};
use objc2_foundation::{NSArray, NSString, NSURL};
use rwg_engine::Window;
use rwg_engine::system_dialogs::{
    FileDialogCompletion, FileDialogKind as Kind, FileDialogOptions as Options, FileDialogResult,
    SystemDialogError as Error,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    static ACTIVE: RefCell<HashMap<Window, Rc<Panel>>> = RefCell::default();
    static MODAL: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn modal() -> bool {
    MODAL.get()
}

// A synchronous JS call may hold the shared measurer and a document.
// AppKit's nested event loop must not pump even a different window.
struct Modal;
impl Drop for Modal {
    fn drop(&mut self) {
        MODAL.set(false);
        dispatch2::DispatchQueue::main().exec_async(crate::platform::wake);
    }
}

enum Panel {
    Open(Retained<NSOpenPanel>),
    Save(Retained<NSSavePanel>),
}

// AppKit has a single list of extensions. A catch-all leaves the list
// unrestricted, but a save panel can still suggest a default extension.
fn extensions(kind: Kind, options: &Options) -> Result<(Vec<&str>, bool), Error> {
    let mut types = Vec::new();
    let mut unrestricted = options.filters.is_empty();
    if kind == Kind::Save
        && let Some(ext) = options.extension.as_deref()
    {
        types.push(ext);
    }
    for pattern in options.filters.iter().flat_map(|f| &f.patterns) {
        if matches!(pattern.as_str(), "*" | "*.*") {
            unrestricted = true;
            continue;
        }
        let ext = pattern
            .strip_prefix("*.")
            .filter(|s| !s.is_empty() && !s.contains(['*', '?', '/', '\\']))
            .ok_or_else(|| {
                Error::InvalidOptions(format!(
                    "AppKit requires an extension filter, got {pattern}"
                ))
            })?;
        if !types.contains(&ext) {
            types.push(ext);
        }
    }
    if unrestricted {
        types.truncate(usize::from(
            kind == Kind::Save && options.extension.is_some(),
        ));
    }
    Ok((types, unrestricted))
}

impl Panel {
    fn native(&self) -> &NSSavePanel {
        match self {
            Self::Open(panel) => panel,
            Self::Save(panel) => panel,
        }
    }

    fn new(mtm: MainThreadMarker, kind: Kind, options: &Options) -> Result<Self, Error> {
        let (types, unrestricted) = extensions(kind, options)?;
        let panel = match kind {
            Kind::Save => Self::Save(NSSavePanel::savePanel(mtm)),
            Kind::Open | Kind::Folder => {
                let open = NSOpenPanel::openPanel(mtm);
                open.setCanChooseDirectories(kind == Kind::Folder);
                open.setCanChooseFiles(kind == Kind::Open);
                open.setAllowsMultipleSelection(options.multiple);
                Self::Open(open)
            }
        };
        let native = panel.native();
        if let Some(caption) = &options.caption {
            native.setMessage(Some(&NSString::from_str(caption)));
        }
        let mut name = options.name.as_deref();
        if let Some(path) = &options.path {
            let directory = if path.is_dir() {
                path.as_path()
            } else {
                if kind == Kind::Folder {
                    return Err(Error::InvalidOptions("expected an existing folder".into()));
                }
                if name.is_none() {
                    name = path.file_name().and_then(|n| n.to_str());
                }
                path.parent()
                    .filter(|p| p.is_dir())
                    .ok_or_else(|| Error::InvalidOptions("missing parent directory".into()))?
            };
            let url = NSURL::from_directory_path(directory)
                .ok_or_else(|| Error::InvalidOptions("invalid directory".into()))?;
            native.setDirectoryURL(Some(&url));
        }
        if let Some(name) = name {
            native.setNameFieldStringValue(&NSString::from_str(name));
        }
        if !types.is_empty() {
            let strings: Vec<_> = types.into_iter().map(NSString::from_str).collect();
            // The extension API also accepts suffixes without a registered UTI.
            #[allow(deprecated)]
            native.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&strings)));
            native.setAllowsOtherFileTypes(unrestricted);
        }
        Ok(panel)
    }

    fn result(&self, response: NSModalResponse) -> FileDialogResult {
        if response == NSModalResponseCancel {
            return Ok(None);
        }
        let error = || Error::Native {
            code: response as i32,
            message: "AppKit returned no local selection".into(),
        };
        if response != NSModalResponseOK {
            return Err(error());
        }
        let paths = match self {
            Self::Open(open) => open
                .URLs()
                .iter()
                .map(|u| u.to_file_path().ok_or_else(error))
                .collect::<Result<Vec<_>, _>>()?,
            Self::Save(save) => vec![
                save.URL()
                    .and_then(|u| u.to_file_path())
                    .ok_or_else(error)?,
            ],
        };
        Ok(Some(paths))
    }
}

fn prepare(
    mtm: MainThreadMarker,
    owner: Window,
    kind: Kind,
    options: &Options,
) -> Result<(Retained<NSWindow>, Rc<Panel>), Error> {
    let window = crate::platform::view_of(owner)
        .and_then(|v| v.window())
        .ok_or(Error::Closed)?;
    if window.attachedSheet().is_some() {
        return Err(Error::Busy);
    }
    let panel = Rc::new(Panel::new(mtm, kind, options)?);
    ACTIVE.with_borrow_mut(|map| map.insert(owner, panel.clone()));
    Ok((window, panel))
}

pub(crate) fn show(
    mtm: MainThreadMarker,
    owner: Window,
    kind: Kind,
    options: &Options,
) -> FileDialogResult {
    if MODAL.replace(true) {
        return Err(Error::Busy);
    }
    let _guard = Modal;
    let (_window, panel) = prepare(mtm, owner, kind, options)?;
    let response = panel.native().runModal();
    ACTIVE.with_borrow_mut(|map| map.remove(&owner));
    panel.result(response)
}

pub(crate) fn sheet(
    mtm: MainThreadMarker,
    owner: Window,
    kind: Kind,
    options: &Options,
    done: FileDialogCompletion,
) {
    let (window, panel) = match prepare(mtm, owner, kind, options) {
        Ok(pair) => pair,
        Err(error) => return done(Err(error)),
    };
    // AppKit retains the block. The map retains the panel until completion
    // or cancellation. A late response cannot consume a replacement sheet.
    let weak = Rc::downgrade(&panel);
    let callback = Cell::new(Some(done));
    let block = RcBlock::new(move |response: NSModalResponse| {
        if let Some(done) = callback.take() {
            let current = ACTIVE.with_borrow_mut(|map| {
                if map
                    .get(&owner)
                    .is_some_and(|p| weak.ptr_eq(&Rc::downgrade(p)))
                {
                    map.remove(&owner)
                } else {
                    None
                }
            });
            done(
                current
                    .ok_or(Error::Aborted)
                    .and_then(|p| p.result(response)),
            );
        }
    });
    panel
        .native()
        .beginSheetModalForWindow_completionHandler(&window, &block);
}

pub(crate) fn cancel(owner: Window) {
    if let Some(panel) = ACTIVE.with_borrow_mut(|map| map.remove(&owner)) {
        // SAFETY: active panel on the main thread, no action sender.
        unsafe { panel.native().cancel(None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::system_dialogs::FileFilter;

    #[test]
    fn combine_extensions_and_prefer_save_suffix() {
        let mut options = Options {
            filters: vec![
                FileFilter::new("Text", ["*.txt", "*.md"]),
                FileFilter::new("Markdown", ["*.md"]),
            ],
            extension: Some("md".into()),
            ..Default::default()
        };
        assert_eq!(
            extensions(Kind::Open, &options),
            Ok((vec!["txt", "md"], false))
        );
        assert_eq!(
            extensions(Kind::Save, &options),
            Ok((vec!["md", "txt"], false))
        );
        options.filters.push(FileFilter::new("All", ["*.*"]));
        assert_eq!(extensions(Kind::Open, &options), Ok((vec![], true)));
        assert_eq!(extensions(Kind::Save, &options), Ok((vec!["md"], true)));
    }

    #[test]
    fn reject_globs_appkit_cannot_represent() {
        let options = Options {
            filters: vec![FileFilter::new("Logs", ["log-*.txt"])],
            ..Default::default()
        };
        assert!(matches!(
            extensions(Kind::Open, &options),
            Err(Error::InvalidOptions(_))
        ));
    }
}
