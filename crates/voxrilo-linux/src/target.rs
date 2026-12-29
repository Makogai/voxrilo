use crate::{accessibility, display::display, panel, shell::Waker};
use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};
use x11rb::protocol::xproto::Window;

/// The window that had the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// 0 for windows of Wayland apps, which are not visible to others.
    window: Window,
    process: u32,
}

impl Target {
    pub fn focused() -> Option<Self> {
        let display = display().ok()?;
        match display.active_window() {
            Some(window) => Some(Self {
                window,
                process: display.process_of(window),
            }),
            // Then the app is only known if it describes itself.
            None if crate::on_wayland() => Some(Self {
                window: 0,
                process: accessibility::active_process(),
            }),
            None => None,
        }
    }

    pub fn window(&self) -> Window {
        self.window
    }

    pub fn process(&self) -> u32 {
        self.process
    }

    pub fn shares_window(&self, other: &Self) -> bool {
        self == other
    }
}

/// X accepts input for every window, and Wayland desktops ask the user, so no
/// process is out of reach.
pub fn is_elevated_above_us(_process: u32) -> bool {
    false
}

/// What is known about the focused field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Identifies the element while it exists; empty if the app gives none.
    pub id: Vec<i32>,
    pub is_password: bool,
    /// False only if typed text would certainly vanish.
    pub takes_text: bool,
}

/// Asks the focused app about its field on another thread. The app may answer
/// slowly or never.
pub struct FieldWatcher {
    questions: Sender<(u64, Option<Target>)>,
    answers: Sender<(u64, Option<Field>)>,
    replies: Receiver<(u64, Option<Field>)>,
    waker: Waker,
}

impl FieldWatcher {
    /// `waker` is poked whenever a reply can be read.
    pub fn new(waker: Waker) -> std::io::Result<Self> {
        let (questions, incoming) = channel::<(u64, Option<Target>)>();
        let (answers, replies) = channel();
        let outgoing = answers.clone();
        accessibility::start();
        thread::Builder::new()
            .name("voxrilo-focus".into())
            .spawn(move || {
                let mut apps = accessibility::Apps::default();
                for (ticket, target) in incoming {
                    let process = target.map_or(0, |t| t.process);
                    let field = apps.focused_field(process);
                    if outgoing.send((ticket, field)).is_err() {
                        return;
                    }
                    waker.wake();
                }
            })?;
        Ok(Self {
            questions,
            answers,
            replies,
            waker,
        })
    }

    /// The reply carries the same ticket.
    pub fn ask(&self, ticket: u64) {
        // Our own text box needs no detour. Neither channel can be closed yet.
        if let Some(id) = panel::focused_text_box() {
            let field = Field {
                id: vec![std::process::id() as i32, id as i32],
                is_password: false,
                takes_text: true,
            };
            let _ = self.answers.send((ticket, Some(field)));
            self.waker.wake();
        } else {
            let _ = self.questions.send((ticket, Target::focused()));
        }
    }

    pub fn reply(&self) -> Option<(u64, Option<Field>)> {
        self.replies.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_within_reach() {
        assert!(!is_elevated_above_us(std::process::id()));
    }
}
