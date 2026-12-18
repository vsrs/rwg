use rwg::{Document, Window};
use std::fmt::Write as _;
use std::io::Write as _;

pub const WIDTH: f32 = 960.;
pub const HEIGHT: f32 = 640.;

pub fn page() -> String {
    let mut yards = String::new();
    let mut rows = String::new();
    for i in 1..=10 {
        write!(yards, r#"<button id="y{i}" aria-pressed="false"><span>yard-{i:02}</span><small>10 projects</small></button>"#).unwrap();
    }
    for i in 1..=100 {
        write!(rows, r#"<button id="p{i}" aria-pressed="{}"><span>project-{i:03}</span><small>NOT_CREATED</small></button>"#,i == 1).unwrap();
    }
    include_str!("page.html")
        .replace("YARDS", &yards)
        .replace("PROJECTS", &rows)
}

// Read the rendered document for both implementations. Count a row
// clipped at the top and ignore rows hidden by a filter or yard.
pub fn state(doc: &Document) -> String {
    let input = doc.query("#filter").unwrap();
    let list = doc
        .viewport_rect_of(doc.query("#projects").unwrap())
        .unwrap();
    let dom = doc.dom();
    let len = dom
        .get_attribute(input, "value")
        .unwrap_or_default()
        .chars()
        .count();
    let mut first = None;
    let mut matches = 0;
    for (i, row) in doc.query_all("#projects button").into_iter().enumerate() {
        if dom.get_attribute(row, "hidden").is_some() {
            continue;
        }
        matches += 1;
        if first.is_none()
            && doc
                .viewport_rect_of(row)
                .is_some_and(|r| r.bottom() > list.y && r.y < list.bottom())
        {
            first = Some(i + 1);
        }
    }
    let visible =
        first.map_or_else(|| "none".into(), |i| format!("project-{i:03}"));
    let selected = dom.text_content(doc.query("#name").unwrap());
    let snapshot = dom.text_content(doc.query("#count").unwrap());
    let focused = u8::from(doc.focused() == Some(input));
    format!(
        "COMPARISON_STATE filter_len={len} matches={matches} selected={selected} snapshot={snapshot} editor_focused={focused} first_visible={visible}"
    )
}

#[cfg(windows)]
fn geometry() -> Option<String> {
    use windows_sys::Win32::UI::{
        HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::GetActiveWindow,
        WindowsAndMessaging::GetClientRect,
    };
    // SAFETY: this UI thread owns one window. The handle is used only
    // during these calls and the output rectangle is writable.
    unsafe {
        let hwnd = GetActiveWindow();
        let mut r = std::mem::zeroed();
        if hwnd.is_null() || GetClientRect(hwnd, &mut r) == 0 {
            return None;
        }
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return None;
        }
        let scale = f64::from(dpi) / 96.;
        let (w, h) = (r.right, r.bottom);
        Some(format!(
            "COMPARISON_WINDOW logical={}x{} scale={scale} physical={w}x{h}",
            f64::from(w) / scale,
            f64::from(h) / scale
        ))
    }
}

pub fn run(title: &'static str, bind: fn(&mut Document)) {
    Window::builder()
        .title(title)
        .size(WIDTH, HEIGHT)
        .html(page())
        .on_ready(move |win, doc| {
            bind(doc);
            if std::env::var("COMPARISON_STATE_LOG").as_deref() != Ok("1") {
                return;
            }
            let last = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
            #[cfg(windows)]
            let mut size = None;
            doc.on_frame_rendered(move |_| {
                #[cfg(windows)]
                if let Some(line) = geometry()
                    && size.as_ref() != Some(&line)
                {
                    println!("{line}");
                    size = Some(line);
                    std::io::stdout().flush().unwrap();
                }
                let last = last.clone();
                win.post(move |d| {
                    let current = state(d);
                    if *last.borrow() != current {
                        println!("{current}");
                        std::io::stdout().flush().unwrap();
                        last.replace(current);
                    }
                });
            });
        })
        .open();
    rwg::run().unwrap();
}
