//! Lets the overlay rise and fade in, and sink and fade out. Only its place and
//! opacity change, so each step is cheap. Nothing runs once it has arrived.

use std::{cell::Cell, time::Instant};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT},
    Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
    UI::WindowsAndMessaging::{
        KillTimer, SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_SHOWNOACTIVATE,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, ShowWindow, SystemParametersInfoW,
        ULW_ALPHA, UpdateLayeredWindow,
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
    rest: POINT,
    /// Signed distance to the place it comes from.
    travel: f32,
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

    fn place(&self) -> (POINT, u8) {
        let progress = self.progress();
        let y = self.rest.y + (self.travel * (1.0 - progress)) as i32;
        (
            POINT { x: self.rest.x, y },
            (progress * 255.0).round() as u8,
        )
    }
}

thread_local! {
    /// There is one overlay per program.
    static MOTION: Cell<Option<Motion>> = const { Cell::new(None) };
}

/// Where to draw now, given where the overlay rests, and how opaque.
pub(crate) fn place(rest: POINT, at_top: bool, scale: f32) -> (POINT, u8) {
    let old = MOTION.get();
    let travel = if at_top { -TRAVEL } else { TRAVEL } * scale;
    let motion = match old {
        Some(motion) if motion.showing => Motion {
            rest,
            travel,
            ..motion
        },
        // Turns around if it was on its way out.
        _ => Motion {
            from: match old {
                _ if !wanted() => 1.0,
                Some(motion) => motion.progress(),
                None => 0.0,
            },
            showing: true,
            started: Instant::now(),
            rest,
            travel,
        },
    };
    MOTION.set(Some(motion));
    motion.place()
}

pub(crate) fn show(window: HWND) {
    // SAFETY: our own window.
    let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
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
            ..motion
        }));
        run(window);
    } else {
        end(window);
    }
}

fn run(window: HWND) {
    if MOTION.get().is_some_and(|m| !m.is_over()) {
        // SAFETY: our own window; the callback runs on this thread.
        unsafe { SetTimer(Some(window), TIMER, 10, Some(step)) };
    }
}

fn end(window: HWND) {
    MOTION.set(None);
    // SAFETY: our own window.
    let _ = unsafe { ShowWindow(window, SW_HIDE) };
}

extern "system" fn step(window: HWND, _: u32, _: usize, _: u32) {
    let motion = MOTION.get();
    if let Some((at, opacity)) = motion.map(|m| m.place()) {
        let blend = blend(opacity);
        // SAFETY: without a source the window keeps its picture.
        let _ = unsafe {
            UpdateLayeredWindow(
                window,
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
            end(window);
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
            rest: POINT { x: 5, y: 100 },
            travel: 10.0,
        }
    }

    #[test]
    fn it_arrives_in_place_and_leaves_completely() {
        let (at, opacity) = motion(true, 0.0, 1.0).place();
        assert_eq!((at.x, at.y, opacity), (5, 100, 255));
        let (at, opacity) = motion(false, 1.0, 1.0).place();
        assert_eq!((at.y, opacity), (110, 0));
    }

    #[test]
    fn turning_around_continues_from_where_it_was() {
        let (_, opacity) = motion(true, 0.5, 0.0).place();
        assert!((126..=140).contains(&opacity), "{opacity}");
    }
}
