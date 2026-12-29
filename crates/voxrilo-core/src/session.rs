//! The dictation session state machine.
//!
//! The controller is the only authority on session state. It performs no I/O:
//! each event returns the actions the application must carry out. Results from
//! other threads carry the session id they belong to, so late ones are ignored
//! and text is inserted at most once.

use std::time::{Duration, Instant};

pub type SessionId = u64;

/// Holding the shortcut at least this long makes it push-to-talk.
pub const HOLD_THRESHOLD: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting,
    Listening,
    Finalizing,
    Inserting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Activation {
    /// A quick tap toggles; a longer press records until release.
    #[default]
    TapOrHold,
    Hold,
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ShortcutPressed,
    ShortcutReleased,
    /// Start or stop from the tray menu, where no key is held.
    ToggleRequested,
    CancelRequested,
    AudioReady(SessionId),
    AudioFailed(SessionId, String),
    /// Capture finished; `had_speech` is false for silence.
    AudioFinished {
        id: SessionId,
        had_speech: bool,
    },
    DurationLimitReached(SessionId),
    /// The speaker went quiet. Ignored while the shortcut is held.
    SpeechEnded(SessionId),
    TextReady(SessionId, String),
    RecognitionFailed(SessionId, String),
    InsertFinished(SessionId, InsertOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOutcome {
    Inserted,
    TargetChanged,
    /// The focus is on something that takes no text, such as the desktop.
    NoTextField,
    SecureField,
    /// The target runs with higher privileges than Voxrilo.
    Elevated,
    /// The field could not be checked, so nothing was typed.
    Unverified,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    CaptureTarget(SessionId),
    StartAudio(SessionId),
    /// Stop capturing and hand the audio over for recognition.
    StopAudio(SessionId),
    /// Stop capturing and discard the audio.
    DiscardAudio(SessionId),
    Recognize(SessionId),
    AbortRecognition(SessionId),
    Insert(SessionId, String),
    Show(Indicator),
    Hide,
    /// Nothing was typed; offer the text for copying or manual insertion.
    OfferText {
        text: String,
        reason: InsertOutcome,
    },
    ReportError(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indicator {
    Starting,
    Listening,
    Finalizing,
}

pub struct Controller {
    activation: Activation,
    state: State,
    id: SessionId,
    pressed_at: Option<Instant>,
    pending_text: String,
}

impl Controller {
    pub fn new(activation: Activation) -> Self {
        Self {
            activation,
            state: State::Idle,
            id: 0,
            pressed_at: None,
            pending_text: String::new(),
        }
    }

    /// Applies to the next session.
    pub fn set_activation(&mut self, activation: Activation) {
        self.activation = activation;
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn session(&self) -> SessionId {
        self.id
    }

    pub fn handle(&mut self, event: Event, now: Instant) -> Vec<Action> {
        match event {
            Event::ShortcutPressed => self.pressed(now),
            Event::ShortcutReleased => self.released(now),
            Event::ToggleRequested if self.state == State::Idle => self.start(None),
            Event::ToggleRequested => self.stop(),
            Event::CancelRequested => self.cancel(),
            Event::AudioReady(id) if self.is(id, State::Starting) => {
                self.state = State::Listening;
                vec![Action::Show(Indicator::Listening)]
            }
            Event::AudioFailed(id, message)
                if self.is(id, State::Starting)
                    || self.is(id, State::Listening)
                    || self.is(id, State::Finalizing) =>
            {
                self.reset();
                vec![
                    Action::DiscardAudio(id),
                    Action::Hide,
                    Action::ReportError(message),
                ]
            }
            Event::DurationLimitReached(id) if self.is(id, State::Listening) => self.stop(),
            Event::SpeechEnded(id)
                if self.is(id, State::Listening) && self.pressed_at.is_none() =>
            {
                self.stop()
            }
            Event::AudioFinished { id, had_speech } if self.is(id, State::Finalizing) => {
                if had_speech {
                    return vec![Action::Recognize(id)];
                }
                self.reset();
                vec![Action::Hide]
            }
            Event::TextReady(id, text) if self.is(id, State::Finalizing) => {
                if text.is_empty() {
                    self.reset();
                    return vec![Action::Hide];
                }
                self.state = State::Inserting;
                self.pending_text.clone_from(&text);
                vec![Action::Insert(id, text)]
            }
            Event::RecognitionFailed(id, message) if self.is(id, State::Finalizing) => {
                self.reset();
                vec![Action::Hide, Action::ReportError(message)]
            }
            Event::InsertFinished(id, outcome) if self.is(id, State::Inserting) => {
                let text = std::mem::take(&mut self.pending_text);
                self.reset();
                if outcome == InsertOutcome::Inserted {
                    vec![Action::Hide]
                } else {
                    vec![
                        Action::Hide,
                        Action::OfferText {
                            text,
                            reason: outcome,
                        },
                    ]
                }
            }
            // Everything left is a stale or out-of-order event.
            _ => Vec::new(),
        }
    }

    fn is(&self, id: SessionId, state: State) -> bool {
        self.id == id && self.state == state
    }

    fn pressed(&mut self, now: Instant) -> Vec<Action> {
        match self.state {
            State::Idle => self.start(Some(now)),
            State::Starting | State::Listening if self.activation != Activation::Hold => {
                self.pressed_at = None;
                self.stop()
            }
            _ => Vec::new(),
        }
    }

    fn released(&mut self, now: Instant) -> Vec<Action> {
        let Some(pressed_at) = self.pressed_at.take() else {
            return Vec::new();
        };
        let ends_session = match self.activation {
            Activation::Hold => true,
            Activation::Toggle => false,
            Activation::TapOrHold => now.duration_since(pressed_at) >= HOLD_THRESHOLD,
        };
        if ends_session {
            self.stop()
        } else {
            Vec::new()
        }
    }

    fn start(&mut self, pressed_at: Option<Instant>) -> Vec<Action> {
        self.id += 1;
        self.state = State::Starting;
        self.pressed_at = pressed_at;
        vec![
            Action::CaptureTarget(self.id),
            Action::Show(Indicator::Starting),
            Action::StartAudio(self.id),
        ]
    }

    fn stop(&mut self) -> Vec<Action> {
        match self.state {
            // The microphone never delivered anything, so there is nothing to keep.
            State::Starting => self.cancel(),
            State::Listening => {
                self.state = State::Finalizing;
                vec![
                    Action::StopAudio(self.id),
                    Action::Show(Indicator::Finalizing),
                ]
            }
            _ => Vec::new(),
        }
    }

    fn cancel(&mut self) -> Vec<Action> {
        let id = self.id;
        let actions = match self.state {
            State::Starting | State::Listening => vec![Action::DiscardAudio(id), Action::Hide],
            State::Finalizing => {
                vec![
                    Action::DiscardAudio(id),
                    Action::AbortRecognition(id),
                    Action::Hide,
                ]
            }
            // Insertion is already under way and cannot be taken back.
            State::Inserting | State::Idle => return Vec::new(),
        };
        self.reset();
        actions
    }

    fn reset(&mut self) {
        self.state = State::Idle;
        self.pressed_at = None;
        self.pending_text.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        c: Controller,
        now: Instant,
    }

    impl Harness {
        fn new(activation: Activation) -> Self {
            Self {
                c: Controller::new(activation),
                now: Instant::now(),
            }
        }
        fn send(&mut self, event: Event) -> Vec<Action> {
            self.c.handle(event, self.now)
        }
        fn wait(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
        }
        fn listening() -> Self {
            let mut h = Self::new(Activation::TapOrHold);
            h.send(Event::ShortcutPressed);
            h.send(Event::AudioReady(1));
            h
        }
        fn finalizing() -> Self {
            let mut h = Self::listening();
            h.send(Event::ToggleRequested);
            h
        }
    }

    #[test]
    fn full_session_inserts_text_once() {
        let mut h = Harness::finalizing();
        assert_eq!(
            h.send(Event::AudioFinished {
                id: 1,
                had_speech: true
            }),
            [Action::Recognize(1)]
        );
        assert_eq!(
            h.send(Event::TextReady(1, "Hi".into())),
            [Action::Insert(1, "Hi".into())]
        );
        assert_eq!(h.send(Event::TextReady(1, "Hi".into())), []);
        assert_eq!(
            h.send(Event::InsertFinished(1, InsertOutcome::Inserted)),
            [Action::Hide]
        );
        assert_eq!(
            h.send(Event::InsertFinished(1, InsertOutcome::Inserted)),
            []
        );
        assert_eq!(h.c.state(), State::Idle);
    }

    #[test]
    fn quick_tap_keeps_listening_until_next_press() {
        let mut h = Harness::new(Activation::TapOrHold);
        h.send(Event::ShortcutPressed);
        h.wait(80);
        assert_eq!(h.send(Event::ShortcutReleased), []);
        h.send(Event::AudioReady(1));
        h.wait(3000);
        assert_eq!(h.send(Event::ShortcutPressed)[0], Action::StopAudio(1));
        h.wait(900);
        assert_eq!(h.send(Event::ShortcutReleased), []);
    }

    #[test]
    fn long_press_stops_on_release() {
        let mut h = Harness::listening();
        h.wait(1500);
        assert_eq!(h.send(Event::ShortcutReleased)[0], Action::StopAudio(1));
    }

    #[test]
    fn hold_mode_ignores_repeated_press() {
        let mut h = Harness::new(Activation::Hold);
        h.send(Event::ShortcutPressed);
        h.send(Event::AudioReady(1));
        assert_eq!(h.send(Event::ShortcutPressed), []);
        assert_eq!(h.send(Event::ShortcutReleased)[0], Action::StopAudio(1));
    }

    #[test]
    fn release_before_microphone_is_ready_discards_session() {
        let mut h = Harness::new(Activation::Hold);
        h.send(Event::ShortcutPressed);
        assert_eq!(
            h.send(Event::ShortcutReleased),
            [Action::DiscardAudio(1), Action::Hide]
        );
        assert_eq!(h.send(Event::AudioReady(1)), []);
        assert_eq!(h.c.state(), State::Idle);
    }

    #[test]
    fn results_of_a_cancelled_session_never_reach_the_next_one() {
        let mut h = Harness::finalizing();
        assert!(
            h.send(Event::CancelRequested)
                .contains(&Action::AbortRecognition(1))
        );
        h.send(Event::ShortcutPressed);
        h.send(Event::AudioReady(2));
        h.send(Event::ToggleRequested);
        assert_eq!(h.send(Event::TextReady(1, "old".into())), []);
        assert_eq!(h.send(Event::AudioFailed(1, "old".into())), []);
        assert_eq!(h.c.state(), State::Finalizing);
    }

    #[test]
    fn silence_ends_without_recognition() {
        let mut h = Harness::finalizing();
        assert_eq!(
            h.send(Event::AudioFinished {
                id: 1,
                had_speech: false
            }),
            [Action::Hide]
        );
    }

    #[test]
    fn empty_text_is_not_inserted() {
        let mut h = Harness::finalizing();
        assert_eq!(h.send(Event::TextReady(1, String::new())), [Action::Hide]);
    }

    #[test]
    fn changed_target_offers_the_text_instead() {
        let mut h = Harness::finalizing();
        h.send(Event::TextReady(1, "Hi".into()));
        assert_eq!(
            h.send(Event::InsertFinished(1, InsertOutcome::TargetChanged)),
            [
                Action::Hide,
                Action::OfferText {
                    text: "Hi".into(),
                    reason: InsertOutcome::TargetChanged
                }
            ]
        );
    }

    #[test]
    fn device_loss_releases_audio_and_reports() {
        let mut h = Harness::listening();
        assert_eq!(
            h.send(Event::AudioFailed(1, "gone".into())),
            [
                Action::DiscardAudio(1),
                Action::Hide,
                Action::ReportError("gone".into())
            ]
        );
        assert_eq!(h.c.state(), State::Idle);
    }

    #[test]
    fn going_quiet_after_a_tap_finishes_without_a_second_press() {
        let mut h = Harness::listening();
        h.wait(80);
        h.send(Event::ShortcutReleased);
        assert_eq!(h.send(Event::SpeechEnded(1))[0], Action::StopAudio(1));
        assert_eq!(h.send(Event::SpeechEnded(1)), []);
    }

    #[test]
    fn going_quiet_while_holding_the_shortcut_keeps_listening() {
        let mut h = Harness::listening();
        h.wait(5000);
        assert_eq!(h.send(Event::SpeechEnded(1)), []);
        assert_eq!(h.c.state(), State::Listening);
    }

    #[test]
    fn duration_limit_keeps_what_was_said() {
        let mut h = Harness::listening();
        assert_eq!(
            h.send(Event::DurationLimitReached(1))[0],
            Action::StopAudio(1)
        );
    }

    #[test]
    fn every_started_microphone_is_released_under_random_events() {
        // Deterministic pseudo-random walk over all events and stale ids.
        let mut seed = 0x2545_F491_u32;
        let mut next = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        for activation in [Activation::TapOrHold, Activation::Hold, Activation::Toggle] {
            let mut h = Harness::new(activation);
            let mut open: Option<SessionId> = None;
            let mut inserted = std::collections::HashSet::new();
            for _ in 0..20_000 {
                h.wait(u64::from(next(500)));
                let id = h.c.session().saturating_sub(u64::from(next(2)));
                let event = match next(12) {
                    0 | 1 => Event::ShortcutPressed,
                    2 => Event::ShortcutReleased,
                    3 => Event::CancelRequested,
                    4 | 5 => Event::AudioReady(id),
                    6 => Event::AudioFailed(id, String::new()),
                    7 => Event::AudioFinished {
                        id,
                        had_speech: true,
                    },
                    8 => Event::TextReady(id, "x".into()),
                    10 => Event::SpeechEnded(id),
                    9 => Event::InsertFinished(id, InsertOutcome::Inserted),
                    _ => Event::ToggleRequested,
                };
                for action in h.send(event) {
                    match action {
                        Action::StartAudio(id) => {
                            assert_eq!(open.replace(id), None, "two microphones open");
                        }
                        Action::StopAudio(_) | Action::DiscardAudio(_) => open = None,
                        Action::Insert(id, _) => assert!(inserted.insert(id), "inserted twice"),
                        _ => {}
                    }
                }
                let recording = matches!(h.c.state(), State::Starting | State::Listening);
                assert_eq!(open.is_some(), recording);
            }
            assert!(inserted.len() > 50);
        }
    }
}
