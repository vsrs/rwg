//! Per-document raster-animation playback over shared decoded frames
//! (ADR-0278), with retained image-slot updates (ADR-0281).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use rwg_geom::Rect;
use rwg_gfx::{DisplayList, DrawCmd, ImageHandle};

struct Slot {
    list: usize,
    command: usize,
    frame: usize,
    damage: Option<Rect>,
}

struct Playback {
    image: Arc<rwg_image::AnimatedImage>,
    origin: f64,
    slots: Vec<Slot>,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Playback>,
    drawn: Vec<(usize, usize, usize, Option<Rect>)>,
}

#[derive(Default)]
pub(crate) struct ImageAnimations {
    state: RefCell<State>,
    next: Cell<Option<f64>>,
    last: Cell<f64>,
}

fn identity(image: &ImageHandle) -> usize {
    Arc::as_ptr(&image.0) as usize
}

impl ImageAnimations {
    pub(crate) fn resolve(
        &self,
        doc: crate::host::DocId,
        url: &str,
        now: f64,
    ) -> Option<ImageHandle> {
        let first = crate::host::resolve_image(doc, url)?;
        let Some(image) = crate::host::image_animation(url) else {
            return Some(first);
        };
        let mut state = self.state.borrow_mut();
        if !state.entries.contains_key(url) {
            state.entries.insert(
                url.to_owned(),
                Playback {
                    image: Arc::clone(&image),
                    origin: now,
                    slots: Vec::new(),
                },
            );
        }
        let playback = state.entries.get_mut(url).expect("inserted playback");
        if !Arc::ptr_eq(&image, &playback.image) {
            *playback = Playback {
                image,
                origin: now,
                slots: Vec::new(),
            };
        }
        let (index, _) = playback.image.frame_at(now - playback.origin);
        Some(playback.image.frames[index].image.clone())
    }

    pub(crate) fn due(&self, now: f64) -> bool {
        self.next.get().is_some_and(|deadline| now >= deadline)
    }

    pub(crate) fn scheduled(&self) -> bool {
        self.next.get().is_some()
    }

    pub(crate) fn next_in(&self, now: f64) -> Option<f64> {
        self.next.get().map(|deadline| (deadline - now).max(0.0))
    }

    /// Advance deadlines even after a host skips an entire loop and lands
    /// on the same pixels. Repaint only if a displayed frame changes.
    pub(crate) fn tick(&self, now: f64) -> bool {
        if !self.due(now) && now >= self.last.get() {
            return false;
        }
        self.refresh(now)
    }

    fn refresh(&self, now: f64) -> bool {
        let state = self.state.borrow();
        let mut next: Option<f64> = None;
        let mut changed = false;
        for playback in state.entries.values() {
            if playback.slots.is_empty() {
                continue;
            }
            let (index, deadline) = playback.image.frame_at(now - playback.origin);
            changed |= playback.slots.iter().any(|slot| slot.frame != index);
            if let Some(deadline) = deadline {
                let deadline = deadline + playback.origin;
                next = Some(next.map_or(deadline, |old| old.min(deadline)));
            }
        }
        self.next.set(next);
        self.last.set(now);
        changed
    }

    /// Keep only animations present in the retained page or view lists.
    /// A removed/hidden/replaced image must stop requesting timer wakes.
    pub(crate) fn sync<'a>(&self, now: f64, lists: impl Iterator<Item = &'a DisplayList>) {
        let mut state = self.state.borrow_mut();
        if state.entries.is_empty() {
            return;
        }
        let State { entries, drawn } = &mut *state;
        drawn.clear();
        for (index, list) in lists.enumerate() {
            list.visit_images(|command, image, damage| {
                drawn.push((identity(image), index, command, damage));
            });
        }
        drawn.sort_unstable_by_key(|slot| slot.0);
        entries.retain(|_, playback| {
            playback.slots.clear();
            for (frame, decoded) in playback.image.frames.iter().enumerate() {
                let id = identity(&decoded.image);
                let start = drawn.partition_point(|slot| slot.0 < id);
                for &(_, list, command, damage) in drawn[start..].iter().take_while(|s| s.0 == id) {
                    playback.slots.push(Slot {
                        list,
                        command,
                        frame,
                        damage,
                    });
                }
            }
            !playback.slots.is_empty()
        });
        drop(state);
        self.refresh(now);
    }

    /// Lists and their slot cache stay structurally unchanged on an image-only
    /// frame. Ordinary paint/scroll work must call `sync` before this method.
    pub(crate) fn patch<'a>(
        &self,
        now: f64,
        lists: impl Iterator<Item = &'a mut DisplayList>,
    ) -> crate::PumpStats {
        let start = std::time::Instant::now();
        let mut stats = crate::PumpStats {
            damage: Some(Rect::ZERO),
            ..Default::default()
        };
        let mut state = self.state.borrow_mut();
        for (list_index, list) in lists.enumerate() {
            for playback in state.entries.values_mut() {
                let (frame, _) = playback.image.frame_at(now - playback.origin);
                for slot in &mut playback.slots {
                    if slot.list != list_index || slot.frame == frame {
                        continue;
                    }
                    let Some(
                        &(DrawCmd::Image {
                            dst, opacity, tile, ..
                        }
                        | DrawCmd::BackgroundImage {
                            dst, opacity, tile, ..
                        }),
                    ) = list.cmds().get(slot.command)
                    else {
                        debug_assert!(false, "image slots must be synced after list changes");
                        continue;
                    };
                    let background = list.cmds()[slot.command].is_background();
                    list.set_cmd(
                        slot.command,
                        if background {
                            DrawCmd::BackgroundImage {
                                dst,
                                opacity,
                                tile,
                                image: playback.image.frames[frame].image.clone(),
                            }
                        } else {
                            DrawCmd::Image {
                                dst,
                                opacity,
                                tile,
                                image: playback.image.frames[frame].image.clone(),
                            }
                        },
                    );
                    slot.frame = frame;
                    stats.changed = true;
                    if list_index == 0 {
                        stats.damage = stats.damage.zip(slot.damage).map(|(a, b)| a.union(b));
                    } else {
                        stats.views = true;
                    }
                }
            }
        }
        stats.paint = start.elapsed();
        stats
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state.borrow_mut();
        state.entries.clear();
        state.drawn.clear();
        self.next.set(None);
        self.last.set(0.0);
    }
}
