//! User settings: a small TOML file, validated on load and written atomically.

use crate::{session::Activation, text::Replacement, text::SerbianScript, text::TextOptions};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, time::Duration};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Typing {
    /// Everything at once: the most precise.
    #[default]
    WhenDone,
    /// Word by word. Typed words are never corrected afterwards.
    AsISpeak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Screen edge at which the indicator appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    #[default]
    Bottom,
    Top,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Such as `Ctrl+Alt+D`. Empty means: pick a free one at startup.
    pub shortcut: String,
    pub activation: Activation,
    pub typing: Typing,
    /// Device name; empty follows the system default.
    pub microphone: String,
    /// Model id from the manifest.
    pub model: String,
    /// Whisper language code, or `auto`.
    pub language: String,
    pub serbian_script: SerbianScript,
    pub punctuation: bool,
    pub capitalize: bool,
    pub trailing_space: bool,
    pub max_recording_seconds: u32,
    /// After a tap, finish once the speaker has been quiet for this long.
    /// 0 waits for a second tap.
    pub stop_after_silence_ms: u32,
    /// How long an unused model stays in memory. 0 unloads after each session.
    pub keep_model_seconds: u32,
    /// 0 chooses automatically.
    pub threads: u32,
    /// Use a dedicated graphics card if there is one.
    pub graphics_card: bool,
    /// Type even when the focused field cannot be checked for being a password.
    pub type_into_unverified_fields: bool,
    /// Play a sound when listening starts and stops.
    pub sounds: bool,
    pub theme: Theme,
    pub position: Position,
    /// Last, because TOML writes tables after plain values.
    pub replacements: Vec<Replacement>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            shortcut: String::new(),
            activation: Activation::default(),
            typing: Typing::default(),
            microphone: String::new(),
            model: "balanced".into(),
            language: "auto".into(),
            serbian_script: SerbianScript::default(),
            punctuation: true,
            capitalize: true,
            trailing_space: true,
            max_recording_seconds: 600,
            stop_after_silence_ms: 1500,
            keep_model_seconds: 120,
            threads: 0,
            graphics_card: true,
            type_into_unverified_fields: false,
            sounds: true,
            theme: Theme::default(),
            position: Position::default(),
            replacements: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    Invalid(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "could not read settings: {e}"),
            Self::Invalid(e) => write!(f, "settings file is not valid: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl Settings {
    /// A missing file yields the defaults. A broken one is an error, so that the
    /// caller can say so and leave the user's file alone.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        let source = match fs::read_to_string(path) {
            Ok(source) => source,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(LoadError::Io(e)),
        };
        let settings: Self =
            toml::from_str(&source).map_err(|e| LoadError::Invalid(e.to_string()))?;
        if settings.version > SCHEMA_VERSION {
            return Err(LoadError::Invalid(format!(
                "written by a newer Voxrilo (version {})",
                settings.version
            )));
        }
        Ok(settings.clamped())
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let source = toml::to_string_pretty(self).map_err(io::Error::other)?;
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let staged = path.with_extension("toml.part");
        fs::write(&staged, source)?;
        fs::rename(&staged, path)
    }

    pub fn text_options(&self) -> TextOptions {
        TextOptions {
            punctuation: self.punctuation,
            capitalize: self.capitalize,
            trailing_space: self.trailing_space,
            serbian_script: self.serbian_script,
        }
    }

    pub fn max_recording(&self) -> Duration {
        Duration::from_secs(self.max_recording_seconds.into())
    }

    pub fn stop_after_silence(&self) -> Option<Duration> {
        let pause = Duration::from_millis(self.stop_after_silence_ms.into());
        (!pause.is_zero()).then_some(pause)
    }

    pub fn keep_model(&self) -> Duration {
        Duration::from_secs(self.keep_model_seconds.into())
    }

    fn clamped(mut self) -> Self {
        self.max_recording_seconds = self.max_recording_seconds.clamp(5, 1800);
        if self.stop_after_silence_ms != 0 {
            self.stop_after_silence_ms = self.stop_after_silence_ms.clamp(500, 10_000);
        }
        self.keep_model_seconds = self.keep_model_seconds.min(86_400);
        self.threads = self.threads.min(64);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempFile(PathBuf);
    impl TempFile {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("voxrilo-{}-{name}", std::process::id()));
            Self(folder.join("config.toml"))
        }
        fn with(name: &str, source: &str) -> Self {
            let file = Self::new(name);
            fs::create_dir_all(file.0.parent().unwrap()).unwrap();
            fs::write(&file.0, source).unwrap();
            file
        }
    }
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        assert_eq!(
            Settings::load(&TempFile::new("missing").0).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn saved_settings_load_back() {
        let file = TempFile::new("roundtrip");
        let settings = Settings {
            shortcut: "Ctrl+Alt+D".into(),
            language: "sr".into(),
            ..Default::default()
        };
        settings.save(&file.0).unwrap();
        settings.save(&file.0).unwrap();
        assert_eq!(Settings::load(&file.0).unwrap(), settings);
    }

    #[test]
    fn unknown_and_absent_keys_are_tolerated() {
        let file = TempFile::with("partial", "language = \"sr\"\nfuture_option = 3\n");
        let settings = Settings::load(&file.0).unwrap();
        assert_eq!(
            (settings.language.as_str(), settings.punctuation),
            ("sr", true)
        );
    }

    #[test]
    fn broken_or_newer_files_are_reported() {
        for (name, source) in [("broken", "language = "), ("newer", "version = 99")] {
            let file = TempFile::with(name, source);
            assert!(
                matches!(Settings::load(&file.0), Err(LoadError::Invalid(_))),
                "{name}"
            );
        }
    }

    #[test]
    fn extreme_values_are_clamped() {
        let file = TempFile::with("extreme", "max_recording_seconds = 0\nthreads = 9999");
        let settings = Settings::load(&file.0).unwrap();
        assert_eq!((settings.max_recording_seconds, settings.threads), (5, 64));
    }
}
