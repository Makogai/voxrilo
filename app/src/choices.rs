//! Settings that are picked from a short list or switched on and off. The tray
//! menu and the settings window both use these tables.

use voxrilo_core::{
    session::Activation,
    settings::{Position, Settings, Theme, Typing},
    text::SerbianScript,
};

pub struct Choice {
    pub options: &'static [&'static str],
    /// `None` if the settings file holds something that is not in the list.
    pub get: fn(&Settings) -> Option<usize>,
    pub set: fn(&mut Settings, usize),
}

macro_rules! choice {
    ($field:ident: $($value:expr => $label:literal),+ $(,)?) => {
        Choice {
            options: &[$($label),+],
            get: |s| [$($value),+].iter().position(|v| *v == s.$field),
            set: |s, i| if let Some(v) = [$($value),+].get(i) { s.$field = *v; },
        }
    };
}

pub const ACTIVATION: usize = 0;
pub const PAUSE: usize = 1;
pub const TYPING: usize = 2;
pub const LONGEST: usize = 3;
pub const SCRIPT: usize = 4;
pub const THEME: usize = 5;
pub const POSITION: usize = 6;
pub const UNVERIFIED: usize = 7;
pub const KEEP: usize = 8;
pub const THREADS: usize = 9;
pub const RUN_ON: usize = 10;

/// Indexed by the constants above.
pub const CHOICES: [Choice; 11] = [
    choice!(activation:
        Activation::TapOrHold => "Tap or hold",
        Activation::Toggle => "Tap to start and stop",
        Activation::Hold => "Hold to talk"),
    choice!(stop_after_silence_ms:
        1000 => "After 1 second",
        1500 => "After 1.5 seconds",
        3000 => "After 3 seconds",
        5000 => "After 5 seconds",
        0 => "Only when I press"),
    choice!(typing:
        Typing::WhenDone => "When I finish",
        Typing::AsISpeak => "As I speak"),
    choice!(max_recording_seconds:
        120 => "2 minutes",
        300 => "5 minutes",
        600 => "10 minutes",
        1800 => "30 minutes"),
    choice!(serbian_script:
        SerbianScript::Latin => "Latin",
        SerbianScript::AsRecognized => "As recognized"),
    choice!(theme:
        Theme::System => "Same as system",
        Theme::Light => "Light",
        Theme::Dark => "Dark"),
    choice!(position:
        Position::Bottom => "Bottom of the screen",
        Position::Top => "Top of the screen"),
    choice!(type_into_unverified_fields:
        false => "Offer to copy",
        true => "Type anyway"),
    choice!(keep_model_seconds:
        0 => "Only while dictating",
        120 => "2 minutes after use",
        1800 => "30 minutes after use",
        86_400 => "Always"),
    choice!(threads:
        0 => "Automatic",
        2 => "2",
        4 => "4",
        6 => "6",
        8 => "8"),
    choice!(graphics_card:
        true => "Automatic",
        false => "Processor"),
];

impl Choice {
    pub fn current(&self, settings: &Settings) -> &'static str {
        (self.get)(settings).map_or("Custom", |i| self.options[i])
    }
}

pub const PUNCTUATION: usize = 0;
pub const CAPITALIZE: usize = 1;
pub const SPACE: usize = 2;
pub const SOUNDS: usize = 3;
pub const SWITCHES: usize = 4;

pub fn switch(settings: &mut Settings, index: usize) -> Option<&mut bool> {
    match index {
        PUNCTUATION => Some(&mut settings.punctuation),
        CAPITALIZE => Some(&mut settings.capitalize),
        SPACE => Some(&mut settings.trailing_space),
        SOUNDS => Some(&mut settings.sounds),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_can_be_picked_and_is_shown_afterwards() {
        for choice in &CHOICES {
            let mut settings = Settings::default();
            assert!(
                (choice.get)(&settings).is_some(),
                "default missing: {:?}",
                choice.options
            );
            for i in 0..choice.options.len() {
                (choice.set)(&mut settings, i);
                assert_eq!((choice.get)(&settings), Some(i), "{:?}", choice.options);
            }
        }
    }

    #[test]
    fn unlisted_values_are_called_custom() {
        let settings = Settings {
            threads: 3,
            ..Settings::default()
        };
        assert_eq!(CHOICES[THREADS].current(&settings), "Custom");
    }
}
