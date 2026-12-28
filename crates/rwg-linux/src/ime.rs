//! Xlib may invoke preedit callbacks from XFilterEvent or a lookup. Queue
//! them until the call returns, never reenter a borrowed document from C.
use rwg_engine::{Composition, CompositionData, Document};
use std::{cell::UnsafeCell, ffi::c_void};
use x11_dl::xlib as x;
type Edit =
    extern "C" fn(*mut c_void, i32, i32, i32, i32, *const u8, usize, *const libc::c_ulong, usize);
pub fn init_locale() {
    // SAFETY: the C side checks for single-threaded startup before setlocale.
    unsafe { rwg_im_init_locale() }
}
unsafe extern "C" {
    fn rwg_im_init_locale();
    fn rwg_im_new(d: *mut x::Display, w: x::Window, edit: Edit, state: *mut c_void) -> *mut c_void;
    fn rwg_im_drop(i: *mut c_void);
    fn rwg_im_focus(i: *mut c_void, on: i32);
    fn rwg_im_position(i: *mut c_void, x: i16, y: i16);
    fn rwg_im_lookup(i: *mut c_void, key: *mut x::XKeyEvent, text: *mut u8, len: i32) -> i32;
}
#[derive(Default)]
struct State {
    events: Vec<Composition>,
    text: String,
    active: bool,
    highlighted: Vec<bool>,
}
fn offset(text: &str, index: i32) -> usize {
    text.char_indices()
        .nth(index.max(0) as usize)
        .map_or(text.len(), |(i, _)| i)
}
impl State {
    fn change(
        &mut self,
        kind: i32,
        first: i32,
        len: i32,
        caret: i32,
        insert: &str,
        feedback: &[libc::c_ulong],
    ) {
        match kind {
            0 => {
                self.text.clear();
                self.highlighted.clear();
                self.active = true;
                self.events.push(Composition::Start);
            }
            2 => {
                if self.active {
                    self.events.push(Composition::End);
                }
                self.active = false;
                self.text.clear();
                self.highlighted.clear();
            }
            _ => {
                if !self.active {
                    self.change(0, 0, 0, 0, "", &[]);
                }
                // XIM feedback is indexed by characters. CompositionData
                // uses byte offsets, including for non-BMP characters.
                let start = (first.max(0) as usize).min(self.highlighted.len());
                let marked = |i: usize| feedback.get(i).is_some_and(|f| f & 5 != 0); // XIMReverse | XIMHighlight
                if kind == 1 {
                    let end = start
                        .saturating_add(len.max(0) as usize)
                        .min(self.highlighted.len());
                    let range = offset(&self.text, start as i32)..offset(&self.text, end as i32);
                    self.text.replace_range(range, insert);
                    self.highlighted
                        .splice(start..end, (0..insert.chars().count()).map(marked));
                } else if kind == 4 {
                    for (i, flag) in self.highlighted[start..]
                        .iter_mut()
                        .take(feedback.len())
                        .enumerate()
                    {
                        *flag = marked(i);
                    }
                }
                let target = self.highlighted.iter().position(|v| *v).map(|a| {
                    let b = a + self.highlighted[a..].iter().take_while(|v| **v).count();
                    (offset(&self.text, a as i32), offset(&self.text, b as i32))
                });
                self.events.push(Composition::Update(CompositionData {
                    text: self.text.clone(),
                    caret: offset(&self.text, caret),
                    target,
                }));
            }
        }
    }
}
extern "C" fn edit(
    state: *mut c_void,
    kind: i32,
    first: i32,
    len: i32,
    caret: i32,
    ptr: *const u8,
    n: usize,
    flags: *const libc::c_ulong,
    count: usize,
) {
    // SAFETY: callbacks are synchronous on the X thread. The boxed state
    // lives through XDestroyIC and the supplied text is borrowed for this call.
    unsafe {
        let b = if ptr.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(ptr, n)
        };
        let feedback = if flags.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(flags, count)
        };
        (*state.cast::<State>()).change(
            kind,
            first,
            len,
            caret,
            &String::from_utf8_lossy(b),
            feedback,
        );
    }
}
pub struct Input {
    ic: *mut c_void,
    state: Box<UnsafeCell<State>>,
    enabled: bool,
    spot: Option<(i16, i16)>,
    buf: Vec<u8>,
}
impl Input {
    pub fn new(d: *mut x::Display, w: x::Window) -> Self {
        let state = Box::<UnsafeCell<State>>::default();
        // SAFETY: the XID and display outlive this input context.
        let ic = unsafe { rwg_im_new(d, w, edit, state.get().cast()) };
        Self {
            ic,
            state,
            enabled: false,
            spot: None,
            buf: vec![0; 64],
        }
    }
    pub fn sync(
        &mut self,
        doc: &mut Document,
        focused: bool,
        scale: f32,
        menus: &crate::menus::Menus,
    ) {
        if self.ic.is_null() {
            return;
        }
        let field = doc.text_input_state().filter(|s| focused && !s.password);
        if field.is_some() != self.enabled {
            self.enabled = field.is_some();
            // SAFETY: the IC remains live while owned by this view.
            unsafe { rwg_im_focus(self.ic, self.enabled.into()) }
            if !self.enabled {
                self.state.get_mut().change(2, 0, 0, 0, "", &[]);
                self.spot = None;
            }
        }
        if let Some(field) = field
            && let Some(rc) = field.caret
        {
            let (left, top) = menus.input_offset(doc, field.node);
            let xy = (
                (left as f32 + rc.x * scale).round() as i16,
                (top as f32 + rc.bottom() * scale).round() as i16,
            );
            if self.spot != Some(xy) {
                self.spot = Some(xy);
                // SAFETY: only called on a live IC.
                unsafe { rwg_im_position(self.ic, xy.0, xy.1) }
            }
        }
        self.flush(doc, None);
    }
    pub fn lookup(&mut self, key: &mut x::XKeyEvent) -> Option<usize> {
        if !self.enabled {
            return None;
        }
        // SAFETY: Xlib receives the real length of each writable buffer.
        unsafe {
            let mut n = rwg_im_lookup(self.ic, key, self.buf.as_mut_ptr(), self.buf.len() as i32);
            if (-1048576..0).contains(&n) {
                self.buf.resize((-n) as usize, 0);
                n = rwg_im_lookup(self.ic, key, self.buf.as_mut_ptr(), self.buf.len() as i32);
            }
            Some((n.max(0) as usize).min(self.buf.len()))
        }
    }
    pub fn flush(&mut self, doc: &mut Document, commit: Option<usize>) {
        let mut text = commit
            .and_then(|n| std::str::from_utf8(&self.buf[..n]).ok())
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control));
        for e in self.state.get_mut().events.drain(..) {
            if matches!(e, Composition::End)
                && let Some(s) = text.take()
            {
                doc.text_input(s);
            }
            doc.composition(e);
        }
        if let Some(s) = text {
            doc.text_input(s);
        }
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner and the view drops it before its surface.
        if !self.ic.is_null() {
            unsafe { rwg_im_drop(self.ic) }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preedit_offsets_are_characters() {
        let mut s = State::default();
        s.change(1, 0, 0, 2, "a\u{3042}z", &[]);
        s.change(1, 1, 1, 2, "\u{1f600}", &[1]);
        assert_eq!(s.text, "a\u{1f600}z");
        assert!(matches!(s.events.last(),Some(Composition::Update(data)) if data.caret==5));
        assert!(
            matches!(s.events.last(),Some(Composition::Update(data)) if data.target==Some((1,5)))
        );
        s.change(4, 1, 2, 3, "", &[2, 4]);
        assert_eq!(s.text, "a\u{1f600}z");
        assert!(
            matches!(s.events.last(),Some(Composition::Update(data)) if data.target==Some((5,6)))
        );
        s.change(2, 0, 0, 0, "", &[]);
        assert!(!s.active);
    }
}
