//! The example's logic with no platform: the windows' documents work before
//! any native window exists (ADR-0214), so the pages' scripts, the posts
//! between windows and the close policy run headless.

use rwg::{Document, Size, Window};
use rwg_example_windows as app;

fn pump(w: Window) {
    w.with_document(|d| {
        d.set_viewport(Size::new(500.0, 400.0));
        d.pump(&mut rwg::CrudeText);
    })
    .unwrap();
}

fn eval(w: Window, src: &str) -> String {
    w.with_document(|d: &mut Document| d.eval_script(src).unwrap())
        .unwrap()
}

fn save(w: Window, text: &str) {
    w.with_document(|d| {
        let editor = d.query("#text").unwrap();
        d.set_focus(Some(editor), false);
        d.text_input(text);
    })
    .unwrap();
    pump(w);
    w.with_document(|d| {
        let button = d.query("#save").unwrap();
        let rect = d.box_of(button).unwrap();
        let point = rwg::Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        d.pointer_down(point, rwg::events::MouseButton::Left, Default::default());
        d.pointer_up(point, rwg::events::MouseButton::Left, Default::default());
    })
    .unwrap();
    pump(w);
}

#[test]
fn saving_again_updates_the_same_note_and_equal_titles_stay_separate() {
    app::install();
    let main = app::open_main();
    pump(main);
    // Observe errors from the real posted bridge call, which the example logs.
    eval(
        main,
        "globalThis.noteErrors = []; const originalAddNote = addNote; globalThis.addNote = (...args) => { try { return originalAddNote(...args); } catch (error) { noteErrors.push(String(error)); throw error; } };",
    );
    let first = app::open_note();
    pump(first);
    save(first, "Shared");
    pump(main);
    let first_row = main
        .with_document(|d| d.query("#notes li").unwrap())
        .unwrap();
    assert_eq!(
        eval(main, "document.querySelector('#empty') === null"),
        "true"
    );
    assert_eq!(eval(main, "JSON.stringify(noteErrors)"), "\"[]\"");

    // A second save, even with an unchanged title, must not append another row.
    save(first, "");
    pump(main);
    assert_eq!(eval(main, "JSON.stringify(noteErrors)"), "\"[]\"");
    assert_eq!(
        eval(main, "document.querySelectorAll('#notes li').length"),
        "1"
    );
    assert_eq!(
        main.with_document(|d| d.query("#notes li")).unwrap(),
        Some(first_row)
    );

    // Another note with the same title has its own identity.
    let second = app::open_note();
    pump(second);
    save(second, "Shared");
    pump(main);
    assert_eq!(
        eval(main, "document.querySelectorAll('#notes li').length"),
        "2"
    );
    let second_row = main
        .with_document(|d| d.query("#notes li:last-child").unwrap())
        .unwrap();
    assert_ne!(first_row, second_row);

    // Rename the first note through its actual editor and Save button.
    eval(first, "document.getElementById('text').value = ''");
    save(first, "Renamed\nchanged body");
    pump(main);
    assert_eq!(
        eval(
            main,
            "document.querySelectorAll('#notes li').map(li => li.textContent).join('|')"
        ),
        "\"Renamed|Shared\""
    );
    assert_eq!(eval(main, "JSON.stringify(noteErrors)"), "\"[]\"");
    assert_eq!(
        first.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Note - Renamed")
    );
    assert_eq!(eval(first, "status.textContent"), "\"Saved.\"");
    assert_eq!(rwg::windows().len(), 3);
    main.request_close();
    assert!(!main.is_open() && !first.is_open() && !second.is_open());
}

#[test]
fn an_unsaved_note_keeps_the_application_and_a_saved_one_is_listed() {
    app::install();
    let main = app::open_main();
    assert!(main.is_main());

    eval(main, "app.newNote()");
    let windows = rwg::windows();
    assert_eq!(windows.len(), 2);
    let note = windows[1];
    pump(note);
    assert_eq!(
        note.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Note 1")
    );

    // closing the main window asks the note, which isn't saved
    main.request_close();
    assert!(main.is_open() && note.is_open());
    pump(note);
    assert_eq!(eval(note, "status.textContent"), "\"Save it first.\"");

    // saved: listed in the main window, its window named by it
    eval(note, "app.save('Groceries\\nmilk, bread')");
    pump(main);
    pump(note);
    assert_eq!(
        eval(main, "document.querySelector('#notes li').textContent"),
        "\"Groceries\""
    );
    assert_eq!(
        note.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Note - Groceries")
    );

    // now the main window's close takes them all and ends the loop
    main.request_close();
    assert!(!main.is_open() && !note.is_open());
    assert!(rwg::host::quit_requested());
}

#[test]
fn the_settings_are_modal_and_their_theme_reaches_every_window() {
    app::install();
    let main = app::open_main();
    eval(main, "app.newNote()");
    eval(main, "app.settings()");
    let settings = *rwg::windows().last().unwrap();
    eval(settings, "app.theme(true)");
    for w in rwg::windows() {
        pump(w);
        assert_eq!(
            eval(w, "document.documentElement.getAttribute('data-theme')"),
            "\"dark\""
        );
    }
    // a window opened later takes it too
    eval(main, "app.newNote()");
    let later = *rwg::windows().last().unwrap();
    assert_eq!(
        eval(later, "document.documentElement.getAttribute('data-theme')"),
        "\"dark\""
    );
    eval(settings, "app.close()");
    assert!(!settings.is_open() && main.is_open());
}
