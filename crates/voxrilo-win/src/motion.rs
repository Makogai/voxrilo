//! Lets the overlay rise and fade in, and sink and fade out. Only its place and
//! opacity change, so each step is cheap. Nothing runs once it has arrived.

use std::{
    cell::{Cell, RefCell},
    time::Instant,
};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT},
    Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
    UI::WindowsAndMessaging::{
        HWND_TOPMOST, KillTimer, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowPos,
        ShowWindow, SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow,
    },
};

const TIMER: usize = 1;
const SECONDS: f32 = 0.14;
/// Pixels to travel, at 100% scale.
const TRAVEL: f32 = 10.0;

#[derive(Clone, Copy)]
struct Motion {
    /// 0 is hidden, 1 is in place.
    from: f32,
    showing: bool,
    started: Instant,
}

/// A window of the overlay. There is one on each monitor.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub window: HWND,
    /// Where it rests.
    pub rest: POINT,
    /// Signed distance to the place it comes from.
    pub travel: f32,
}

impl Place {
    /// Where it is on its way, and how opaque.
    pub fn at(&self, progress: f32) -> (POINT, u8) {
        let y = self.rest.y + (self.travel * (1.0 - progress)) as i32;
        (
            POINT { x: self.rest.x, y },
            (progress * 255.0).round() as u8,
        )
    }
}

/// How far it moves, for `Place`.
pub(crate) fn travel(at_top: bool, scale: f32) -> f32 {
    let distance = if at_top { -TRAVEL } else { TRAVEL };
    distance * scale
}

impl Motion {
    fn progress(&self) -> f32 {
        let time = (self.started.elapsed().as_secs_f32() / SECONDS).min(1.0);
        let left = (1.0 - time).powi(3);
        let to = if self.showing { 1.0 } else { 0.0 };
        to + (self.from - to) * left
    }

    fn is_over(&self) -> bool {
        self.started.elapsed().as_secs_f32() >= SECONDS
    }
}

thread_local! {
    /// There is one overlay per program.
    static MOTION: Cell<Option<Motion>> = const { Cell::new(None) };
    static PLACES: RefCell<Vec<Place>> = const { RefCell::new(Vec::new()) };
}

/// How far the overlay has come, for `Place`. Sets out if it was hidden.
pub(crate) fn appear() -> f32 {
    let old = MOTION.get();
    let motion = match old {
        Some(motion) if motion.showing => motion,
        // Turns around if it was on its way out.
        _ => Motion {
            from: match old {
                _ if !wanted() => 1.0,
                Some(motion) => motion.progress(),
                None => 0.0,
            },
            showing: true,
            started: Instant::now(),
        },
    };
    MOTION.set(Some(motion));
    motion.progress()
}

/// The windows in use. Any other one disappears.
pub(crate) fn set_places(places: Vec<Place>) {
    for old in PLACES.replace(places) {
        if !is_used(old.window) {
            hide_window(old.window);
        }
    }
}

fn is_used(window: HWND) -> bool {
    PLACES.with_borrow(|places| places.iter().any(|p| p.window == window))
}

fn hide_window(window: HWND) {
    // SAFETY: our own window, or one that is already gone.
    let _ = unsafe { ShowWindow(window, SW_HIDE) };
}

/// Shows the places. `window` keeps the time.
pub(crate) fn show(window: HWND) {
    for place in PLACES.with_borrow(Clone::clone) {
        // Above the other topmost windows as well.
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: our own window.
        let _ = unsafe { SetWindowPos(place.window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
    }
    run(window);
}

pub(crate) fn hide(window: HWND) {
    let Some(motion) = MOTION.get().filter(|m| m.showing) else {
        return;
    };
    if wanted() {
        MOTION.set(Some(Motion {
            from: motion.progress(),
            showing: false,
            started: Instant::now(),
        }));
        run(window);
    } else {
        end();
    }
}

fn run(window: HWND) {
    if MOTION.get().is_some_and(|m| !m.is_over()) {
        // SAFETY: our own window; the callback runs on this thread.
        unsafe { SetTimer(Some(window), TIMER, 10, Some(step)) };
    }
}

fn end() {
    MOTION.set(None);
    set_places(Vec::new());
}

extern "system" fn step(window: HWND, _: u32, _: usize, _: u32) {
    let motion = MOTION.get();
    let progress = motion.map_or(0.0, |m| m.progress());
    for place in PLACES.with_borrow(Clone::clone) {
        let (at, opacity) = place.at(progress);
        let blend = blend(opacity);
        // SAFETY: without a source the window keeps its picture.
        let _ = unsafe {
            UpdateLayeredWindow(
                place.window,
                None,
                Some(&at),
                None,
                None,
                None,
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
    }
    if motion.is_none_or(|m| m.is_over()) {
        // SAFETY: our own timer.
        let _ = unsafe { KillTimer(Some(window), TIMER) };
        if motion.is_some_and(|m| !m.showing) {
            end();
        }
    }
}

pub(crate) fn blend(opacity: u8) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    }
}

/// Whether the user wants animations: Windows Settings, Accessibility.
fn wanted() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: writes one BOOL, as this query does. The default stays if it fails.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn motion(showing: bool, from: f32, age: f32) -> Motion {
        Motion {
            from,
            showing,
            started: Instant::now() - Duration::from_secs_f32(age),
        }
    }

    const PLACE: Place = Place {
        window: HWND(std::ptr::null_mut()),
        rest: POINT { x: 5, y: 100 },
        travel: 10.0,
    };

    #[test]
    fn it_arrives_in_place_and_leaves_completely() {
        let (at, opacity) = PLACE.at(motion(true, 0.0, 1.0).progress());
        assert_eq!((at.x, at.y, opacity), (5, 100, 255));
        let (at, opacity) = PLACE.at(motion(false, 1.0, 1.0).progress());
        assert_eq!((at.y, opacity), (110, 0));
    }

    #[test]
    fn turning_around_continues_from_where_it_was() {
        let (_, opacity) = PLACE.at(motion(true, 0.5, 0.0).progress());
        assert!((126..=140).contains(&opacity), "{opacity}");
    }
}
