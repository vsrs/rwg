//! Notes in windows of their own (ADR-0214), the logic: what the pages'
//! scripts call (`rwg::expose`) and the windows it opens. `main.rs` opens
//! the first one and runs the loop; `tests/smoke.rs` drives the same logic
//! with no platform (the windows' documents work before any native window
//! exists); `xtask gui-smoke` drives the real windows.
//!
//! - **Notes** (the main window): the saved notes, *New note*, *Settings...*.
//! - **A note**: its own top-level window. It's unsaved until *Save*, and
//!   an unsaved note refuses to close - closing the main window asks it
//!   too, so the application stays. *Save* adds or updates its main-window entry
//!   (`Window::post` from one window to another) and names its window.
//! - **Settings**: a modal window over the main one; its theme reaches
//!   every window, and every one opened later.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use rwg::{Value, Window};

pub const MAIN: &str = include_str!("main.html");
pub const NOTE: &str = include_str!("note.html");
pub const SETTINGS: &str = include_str!("settings.html");

/// Every window's look; a dark theme on `<html data-theme=dark>`.
const THEME: &str = include_str!("theme.css");

thread_local! {
    static NEXT_NOTE: Cell<u32> = const { Cell::new(1) };
    static UNSAVED: RefCell<HashSet<Window>> = RefCell::new(HashSet::new());
    static DARK: Cell<bool> = const { Cell::new(false) };
}

/// What happened, on stdout, for `xtask gui-smoke`.
pub fn say(what: &str) {
    println!("WINDOWS {what}");
}

fn caller(call: &rwg::Call) -> Result<Window, String> {
    call.window()
        .ok_or_else(|| "not called from a window".to_string())
}

/// The theme every window shows.
fn apply_theme(doc: &mut rwg::Document) {
    if let Some(html) = doc.query("html") {
        let theme = if DARK.get() { "dark" } else { "light" };
        doc.set_attribute(html, "data-theme", theme);
    }
}

fn save_note(id: u32, call: &rwg::Call, args: &[Value]) -> Result<Value, String> {
    let note = caller(call)?;
    let text = args.first().map(|v| v.to_string()).unwrap_or_default();
    UNSAVED.with(|u| u.borrow_mut().remove(&note));
    let name = text.lines().next().unwrap_or("").trim().to_string();
    let name = if name.is_empty() {
        "(empty)".to_string()
    } else {
        name
    };
    note.set_title(format!("Note - {name}"));
    // Into the main window's list: another window's document.
    if let Some(main) = rwg::main_window() {
        let item = name.clone();
        main.post(move |doc| {
            if let Err(e) = doc.call(
                "addNote",
                &[Value::Int64(i64::from(id)), Value::string(item)],
            ) {
                eprintln!("addNote: {e:?}");
            }
        });
    }
    say(&format!("saved {name}"));
    Ok(Value::Undefined)
}

/// What the pages' scripts may call, for every window.
pub fn install() {
    rwg::add_css(THEME);
    rwg::expose("app.newNote", |_, _| {
        open_note();
        Ok(Value::Undefined)
    })
    .unwrap();
    rwg::expose("app.edited", |call, _| {
        let note = caller(call)?;
        UNSAVED.with(|u| u.borrow_mut().insert(note));
        Ok(Value::Undefined)
    })
    .unwrap();
    rwg::expose("app.settings", |call, _| {
        open_settings(caller(call)?);
        Ok(Value::Undefined)
    })
    .unwrap();
    rwg::expose("app.theme", |_, args| {
        DARK.set(args.first().is_some_and(|v| v.as_bool() == Some(true)));
        for w in rwg::windows() {
            w.post(apply_theme);
        }
        say(if DARK.get() {
            "theme dark"
        } else {
            "theme light"
        });
        Ok(Value::Undefined)
    })
    .unwrap();
    rwg::expose("app.close", |call, _| {
        caller(call)?.close();
        Ok(Value::Undefined)
    })
    .unwrap();
}

/// The main window: the notes saved so far.
pub fn open_main() -> Window {
    Window::builder()
        .size(560.0, 420.0)
        .html(MAIN)
        .on_ready(|_, doc| {
            apply_theme(doc);
            say("ready");
        })
        .open()
}

/// A new note in a window of its own, unsaved until *Save*.
pub fn open_note() -> Window {
    let n = NEXT_NOTE.get();
    NEXT_NOTE.set(n + 1);
    let note = Window::builder()
        // The existing number identifies this note even when its title changes.
        .expose("app.save", move |call, args| save_note(n, call, args))
        .title(format!("Note {n}"))
        .size(420.0, 320.0)
        .html(NOTE)
        .on_ready(|_, doc| apply_theme(doc))
        // an unsaved note keeps its window - and, asked as the main window
        // closes, the application
        .on_close_requested(|w, doc| {
            let unsaved = UNSAVED.with(|u| u.borrow().contains(&w));
            if unsaved {
                if let Some(status) = doc.query("#status") {
                    doc.set_text(status, "Save it first.");
                }
                say("close refused");
            }
            !unsaved
        })
        .on_closed(|w| {
            UNSAVED.with(|u| u.borrow_mut().remove(&w));
        })
        .open();
    UNSAVED.with(|u| u.borrow_mut().insert(note));
    say(&format!("note opened {n}"));
    note
}

/// The settings, modal over `owner`.
pub fn open_settings(owner: Window) -> Window {
    let w = Window::builder()
        .html(SETTINGS)
        .owner(owner)
        .modal()
        .on_ready(|_, doc| {
            apply_theme(doc);
            if DARK.get()
                && let Some(c) = doc.query("#dark")
            {
                doc.set_checked(c, true);
            }
        })
        .on_closed(|_| say("settings closed"))
        .open();
    say("settings opened");
    w
}
