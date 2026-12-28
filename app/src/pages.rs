//! What the settings and setup windows show. Layout only: nothing here changes
//! any state, and sizes are design pixels.

use crate::choices::{
    ACTIVATION, CAPITALIZE, CHOICES, KEEP, LONGEST, PAUSE, POSITION, PUNCTUATION, RUN_ON, SCRIPT,
    SOUNDS, SPACE, THEME, THREADS, TYPING, UNVERIFIED, switch,
};
use platform::{
    Rect,
    panel::{Ink, Kind, Look, Widget},
    words,
};
use voxrilo_asr::model::{MODELS, Model};
use voxrilo_core::{language, settings::Settings};

pub mod id {
    pub const PAGE: u32 = 10;
    pub const CHOICE: u32 = 30;
    pub const SWITCH: u32 = 50;
    pub const MODEL: u32 = 60;
    pub const REMOVE_MODEL: u32 = 70;
    pub const AUTOSTART: u32 = 80;
    pub const INSTALL: u32 = 81;
    pub const SHORTCUT: u32 = 82;
    pub const DEFAULT_SHORTCUT: u32 = 83;
    pub const MICROPHONE: u32 = 84;
    pub const TEST: u32 = 85;
    pub const LANGUAGE: u32 = 86;
    pub const REPLACEMENTS: u32 = 87;
    pub const DATA_FOLDER: u32 = 88;
    pub const SETTINGS_FILE: u32 = 89;
    pub const RESET: u32 = 90;
    pub const SETUP: u32 = 91;
    pub const CANCEL_DOWNLOAD: u32 = 92;
    pub const WEBSITE: u32 = 93;
    pub const ALLOW_TYPING: u32 = 94;
    pub const NEXT: u32 = 95;
    pub const BACK: u32 = 96;
    pub const TRY: u32 = 97;
}

pub const SETTINGS_SIZE: (f32, f32) = (920.0, 660.0);
pub const SETUP_SIZE: (f32, f32) = (640.0, 600.0);
pub const SETUP_STEPS: usize = 3;

pub const PAGES: [&str; 9] = [
    "General",
    "Shortcut",
    "Microphone",
    "Recognition",
    "Text",
    "Appearance",
    "Privacy",
    "Advanced",
    "About",
];

/// Everything the pages show.
pub struct Facts<'a> {
    pub settings: &'a Settings,
    pub model: &'a Model,
    /// Index of the model to recommend.
    pub suggested: usize,
    pub installed_models: [bool; MODELS.len()],
    /// Model and percent.
    pub download: Option<(&'a Model, u8)>,
    pub shortcut: String,
    pub reading_keys: bool,
    pub testing: bool,
    /// The test heard something.
    pub heard: bool,
    pub autostart: bool,
    pub installed: bool,
    /// Whether the system lets Voxrilo type into other apps.
    pub typing_allowed: bool,
    pub message: &'a str,
}

const LEFT: f32 = 208.0;
const MARGIN: f32 = 40.0;

struct Page {
    widgets: Vec<Widget>,
    x: f32,
    w: f32,
    y: f32,
}

impl Page {
    fn add(&mut self, id: u32, rect: Rect, kind: Kind) {
        self.widgets.push(Widget { id, rect, kind });
    }

    fn label(&mut self, rect: Rect, text: &str, size: f32, bold: bool, ink: Ink) {
        self.add(
            0,
            rect,
            Kind::Label {
                text: text.into(),
                size,
                bold,
                ink,
            },
        );
    }

    fn button(&mut self, id: u32, rect: Rect, label: &str, name: &str, look: Look) {
        self.add(
            id,
            rect,
            Kind::Button {
                label: label.into(),
                name: name.into(),
                look,
            },
        );
    }

    fn heading(&mut self, title: &str, lead: &str) {
        let (x, y, w) = (self.x, self.y, self.w);
        self.label(Rect { x, y, w, h: 40.0 }, title, 28.0, true, Ink::Normal);
        self.label(
            Rect {
                x,
                y: y + 42.0,
                w,
                h: 24.0,
            },
            lead,
            15.0,
            false,
            Ink::Dim,
        );
    }

    /// A line with a name on the left and one control on the right.
    fn row(&mut self, id: u32, name: &str, note: &str, value: &str, width: f32, look: Look) {
        const HEIGHT: f32 = 66.0;
        let (x, y, w) = (self.x, self.y, self.w);
        let text_w = w - width - 20.0;
        let name_y = if note.is_empty() { y + 22.0 } else { y + 12.0 };
        self.label(
            Rect {
                x,
                y: name_y,
                w: text_w,
                h: 22.0,
            },
            name,
            15.0,
            false,
            Ink::Normal,
        );
        self.label(
            Rect {
                x,
                y: y + 34.0,
                w: text_w,
                h: 20.0,
            },
            note,
            13.5,
            false,
            Ink::Dim,
        );
        let spoken = match &look {
            Look::Switch { on: true } => format!("{name}: on"),
            Look::Switch { on: false } => format!("{name}: off"),
            _ => format!("{name}: {value}"),
        };
        let control = Rect {
            x: x + w - width,
            y: y + 11.0,
            w: width,
            h: 44.0,
        };
        self.button(id, control, value, &spoken, look);
        self.add(
            0,
            Rect {
                x,
                y: y + HEIGHT - 1.0,
                w,
                h: 1.0,
            },
            Kind::Line,
        );
        self.y += HEIGHT;
    }

    fn choice(&mut self, facts: &Facts, index: usize, name: &str, note: &str) {
        let value = CHOICES[index].current(facts.settings);
        self.row(
            id::CHOICE + index as u32,
            name,
            note,
            value,
            220.0,
            Look::Choice,
        );
    }

    fn switch(&mut self, facts: &Facts, index: usize, name: &str, note: &str) {
        let on = switch(&mut facts.settings.clone(), index).is_some_and(|on| *on);
        self.row(
            id::SWITCH + index as u32,
            name,
            note,
            "",
            60.0,
            Look::Switch { on },
        );
    }

    fn action(&mut self, id: u32, name: &str, note: &str, label: &str) {
        self.row(id, name, note, label, 150.0, Look::Plain);
    }

    fn models(&mut self, facts: &Facts, removable: bool) {
        const NOTES: [&str; MODELS.len()] = [
            "Quickest, but makes the most mistakes",
            "Good for most computers",
            "Fewest mistakes, slow without a graphics card",
        ];
        for (i, model) in MODELS.iter().enumerate() {
            let installed = facts.installed_models[i];
            let selected = std::ptr::eq(model, facts.model);
            let busy = facts.download.filter(|(m, _)| std::ptr::eq(*m, model));
            let size = format!("{} MB", model.size.div_ceil(1_000_000));
            let side = match busy {
                Some((_, percent)) => format!("{percent}%"),
                None if selected && installed => "In use".into(),
                None if installed => "Downloaded".into(),
                None => format!("Download, {size}"),
            };
            let extra = match busy {
                Some(_) => Some((id::CANCEL_DOWNLOAD, "Cancel")),
                None if removable && installed && !selected => {
                    Some((id::REMOVE_MODEL + i as u32, "Remove"))
                }
                None => None,
            };
            let (x, y) = (self.x, self.y);
            let w = if extra.is_some() {
                self.w - 104.0
            } else {
                self.w
            };
            let note = if i == facts.suggested {
                "Suggested for this computer"
            } else {
                NOTES[i]
            };
            let name = format!("{} model. {note}. {side}", model.name);
            let look = Look::Tile {
                note: note.into(),
                side,
                selected,
            };
            let tile = Rect { x, y, w, h: 66.0 };
            self.button(id::MODEL + i as u32, tile, model.name, &name, look);
            if let Some((id, label)) = extra {
                let at = Rect {
                    x: x + w + 8.0,
                    y: y + 11.0,
                    w: 96.0,
                    h: 44.0,
                };
                self.button(
                    id,
                    at,
                    label,
                    &format!("{label}: {}", model.name),
                    Look::Plain,
                );
            }
            if let Some((_, percent)) = busy {
                let bar = Rect {
                    x,
                    y: y + 69.0,
                    w,
                    h: 3.0,
                };
                self.add(0, bar, Kind::Progress(percent));
            }
            self.y += 76.0;
        }
    }

    fn meter(&mut self, facts: &Facts, height: f32, bars: usize) {
        let area = Rect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: height,
        };
        self.add(0, area, Kind::Surface { radius: 12.0 });
        let inner = Rect {
            x: area.x + 24.0,
            y: area.y + 16.0,
            w: area.w - 48.0 - 180.0,
            h: height - 32.0,
        };
        let levels = vec![0.0; bars];
        self.add(
            0,
            inner,
            Kind::Meter {
                levels,
                live: facts.testing,
            },
        );
        let label = if facts.testing {
            "Stop test"
        } else {
            "Test microphone"
        };
        let button = Rect {
            x: area.x + area.w - 180.0,
            y: area.y + (height - 44.0) / 2.0,
            w: 156.0,
            h: 44.0,
        };
        self.button(id::TEST, button, label, label, Look::Plain);
        self.y += height + 8.0;
    }

    fn microphone(&mut self, facts: &Facts) {
        let current = match facts.settings.microphone.as_str() {
            "" => "System default",
            name => name,
        };
        self.row(
            id::MICROPHONE,
            "Input device",
            "",
            current,
            330.0,
            Look::Choice,
        );
    }

    /// Shown only while something is missing.
    fn permission(&mut self, facts: &Facts) {
        if !facts.typing_allowed {
            let note = "Turn on Voxrilo in the list that opens.";
            self.action(id::ALLOW_TYPING, "Type into other apps", note, "Allow");
        }
    }

    fn language(&mut self, facts: &Facts) {
        let name = language::name(&facts.settings.language);
        let note = "Choosing one is more reliable than detecting it.";
        self.row(id::LANGUAGE, "I speak", note, name, 220.0, Look::Choice);
    }
}

pub fn settings_page(current: usize, facts: &Facts) -> Vec<Widget> {
    let (width, height) = SETTINGS_SIZE;
    let mut p = Page {
        widgets: Vec::new(),
        x: LEFT + MARGIN,
        w: width - LEFT - 2.0 * MARGIN,
        y: 28.0,
    };
    p.add(
        0,
        Rect {
            x: 0.0,
            y: 0.0,
            w: LEFT,
            h: height,
        },
        Kind::Surface { radius: 0.0 },
    );
    p.label(
        Rect {
            x: 26.0,
            y: 24.0,
            w: 160.0,
            h: 24.0,
        },
        "Voxrilo",
        16.0,
        true,
        Ink::Normal,
    );
    for (i, name) in PAGES.iter().enumerate() {
        let at = Rect {
            x: 12.0,
            y: 64.0 + 44.0 * i as f32,
            w: LEFT - 24.0,
            h: 42.0,
        };
        let look = Look::Page {
            current: i == current,
        };
        p.button(id::PAGE + i as u32, at, name, name, look);
    }
    let lead = match current {
        0 => "How Voxrilo starts and behaves.",
        1 => "Works in every app. Click it, then press the new keys.",
        2 => "The microphone is off unless you are dictating or testing it here.",
        3 => "Models run on this computer. They work offline once downloaded.",
        4 => "What happens to your words before they are typed.",
        5 => "The small indicator you see while dictating.",
        6 => "Your voice and text stay on this computer. Nothing is recorded to disk.",
        7 => "Trade memory for speed, or start over.",
        _ => "Your voice. Anywhere.",
    };
    p.heading(PAGES[current], lead);
    p.y = 108.0;
    match current {
        0 => general(&mut p, facts),
        1 => {
            let value = if facts.reading_keys {
                "Press keys"
            } else {
                &facts.shortcut
            };
            let look = Look::Keys {
                active: facts.reading_keys,
            };
            p.row(id::SHORTCUT, "Dictate", "", value, 200.0, look);
            p.choice(
                facts,
                ACTIVATION,
                "How it works",
                "A quick tap, or hold it down while you talk.",
            );
            p.action(id::DEFAULT_SHORTCUT, "Default shortcut", "", "Restore");
        }
        2 => {
            p.meter(facts, 88.0, 16);
            p.microphone(facts);
        }
        3 => {
            p.models(facts, true);
            p.language(facts);
            p.choice(facts, SCRIPT, "Serbian script", "");
            p.choice(
                facts,
                RUN_ON,
                "Run on",
                if cfg!(target_os = "macos") {
                    "Automatic uses the graphics chip of your Mac."
                } else {
                    "Automatic uses a dedicated graphics card if there is one."
                },
            );
        }
        4 => text(&mut p, facts),
        5 => {
            p.choice(facts, THEME, "Theme", "");
            p.choice(
                facts,
                POSITION,
                "Indicator",
                "It opens on the screen you are working on.",
            );
        }
        6 => {
            p.permission(facts);
            let note = "Password fields are always refused.";
            p.choice(facts, UNVERIFIED, "When a field can't be checked", note);
            let note = "Settings and speech models. No audio, no text.";
            p.action(id::DATA_FOLDER, "Data folder", note, "Open");
        }
        7 => {
            let note = "Longer responds faster and uses more memory.";
            p.choice(facts, KEEP, "Keep the model loaded", note);
            p.choice(facts, THREADS, "Processor threads", "");
            p.action(
                id::SETTINGS_FILE,
                "Settings file",
                "For editing by hand.",
                "Open",
            );
            p.action(
                id::SETUP,
                "Setup",
                "Go through the first steps again.",
                "Start",
            );
            p.action(id::RESET, "All settings", "Models are kept.", "Reset");
        }
        _ => about(&mut p),
    }
    let foot = Rect {
        x: p.x,
        y: height - 42.0,
        w: p.w,
        h: 22.0,
    };
    p.label(foot, facts.message, 14.0, false, Ink::Dim);
    p.widgets
}

fn general(p: &mut Page, facts: &Facts) {
    p.choice(
        facts,
        PAUSE,
        "Stop listening",
        "When you have been quiet for this long.",
    );
    p.choice(
        facts,
        TYPING,
        "Type my words",
        "When I finish is the most precise.",
    );
    p.choice(facts, LONGEST, "Longest recording", "");
    p.switch(
        facts,
        SOUNDS,
        "Sounds",
        "A soft sound when listening starts and stops.",
    );
    let note = words::AUTOSTART_NOTE;
    let on = facts.autostart;
    p.row(
        id::AUTOSTART,
        "Start when I sign in",
        note,
        "",
        60.0,
        Look::Switch { on },
    );
    if facts.installed {
        let note = words::REMOVE_NOTE;
        p.label_row("Installed for this account", note);
    } else {
        let note = words::INSTALL_NOTE;
        p.action(id::INSTALL, "Install Voxrilo", note, "Install");
    }
}

impl Page {
    fn label_row(&mut self, name: &str, note: &str) {
        let (x, y, w) = (self.x, self.y, self.w);
        self.label(
            Rect {
                x,
                y: y + 12.0,
                w,
                h: 22.0,
            },
            name,
            15.0,
            false,
            Ink::Normal,
        );
        self.label(
            Rect {
                x,
                y: y + 34.0,
                w,
                h: 20.0,
            },
            note,
            13.5,
            false,
            Ink::Dim,
        );
        self.y += 66.0;
    }
}

fn text(p: &mut Page, facts: &Facts) {
    p.switch(facts, PUNCTUATION, "Punctuation", "");
    p.switch(facts, CAPITALIZE, "Start with a capital letter", "");
    p.switch(
        facts,
        SPACE,
        "Space after the text",
        "So the next dictation does not stick to it.",
    );
    let (x, w) = (p.x, p.w);
    p.label(
        Rect {
            x,
            y: p.y + 16.0,
            w,
            h: 22.0,
        },
        "Replacements",
        15.0,
        true,
        Ink::Normal,
    );
    let note = "One per line: what you say = what is typed. For example: get hub = GitHub";
    p.label(
        Rect {
            x,
            y: p.y + 40.0,
            w,
            h: 20.0,
        },
        note,
        13.5,
        false,
        Ink::Dim,
    );
    let lines = facts
        .settings
        .replacements
        .iter()
        .map(|r| format!("{} = {}\n", r.say, r.write));
    let area = Rect {
        x,
        y: p.y + 68.0,
        w,
        h: 216.0,
    };
    p.add(
        id::REPLACEMENTS,
        area,
        Kind::TextBox {
            text: lines.collect(),
        },
    );
}

fn about(p: &mut Page) {
    p.label_row(
        "Version",
        concat!(env!("CARGO_PKG_VERSION"), ", early version"),
    );
    p.label_row(
        "Speech recognition",
        "whisper.cpp and OpenAI Whisper models, MIT licence",
    );
    p.label_row(
        "Network",
        "Used only to download a speech model, when you ask for one.",
    );
    p.action(
        id::WEBSITE,
        "Website",
        "Help, source code and new versions.",
        "Open",
    );
}

pub fn setup_page(step: usize, facts: &Facts) -> Vec<Widget> {
    let (width, height) = SETUP_SIZE;
    let mut p = Page {
        widgets: Vec::new(),
        x: 48.0,
        w: width - 96.0,
        y: 36.0,
    };
    let ready = facts.installed_models[index_of(facts.model)];
    let next = match step {
        0 => {
            p.heading(
                "Say something",
                "Voxrilo listens only while you dictate, and nothing you say leaves this computer.",
            );
            p.y = 140.0;
            p.meter(facts, 180.0, 10);
            p.microphone(facts);
            p.permission(facts);
            let status = match (facts.testing, facts.heard) {
                (_, true) => "Your microphone works.",
                (true, false) => "Listening. Say something.",
                (false, false) => facts.message,
            };
            let at = Rect {
                x: p.x,
                y: p.y + 16.0,
                w: p.w,
                h: 44.0,
            };
            p.label(at, status, 15.0, facts.heard, Ink::Normal);
            "Continue"
        }
        1 => {
            p.heading(
                "Pick a speech model",
                "Downloaded once, then it works offline.",
            );
            p.y = 128.0;
            p.models(facts, false);
            p.y += 4.0;
            p.language(facts);
            let at = Rect {
                x: p.x,
                y: p.y + 10.0,
                w: p.w,
                h: 40.0,
            };
            p.label(at, facts.message, 14.0, false, Ink::Dim);
            match (facts.download.is_some(), ready) {
                (true, _) => "Downloading",
                (false, true) => "Continue",
                (false, false) => "Download",
            }
        }
        _ => {
            p.heading(
                "Try it here",
                "Tap the shortcut and talk. When you stop, your words appear below.",
            );
            let keys: Vec<_> = facts.shortcut.split('+').collect();
            let mut x = p.x;
            for key in keys {
                let w = 28.0 + 10.0 * key.len() as f32;
                let at = Rect {
                    x,
                    y: 136.0,
                    w,
                    h: 44.0,
                };
                p.add(0, at, Kind::Surface { radius: 8.0 });
                let text = Rect {
                    x: x + 14.0,
                    y: 147.0,
                    w: w - 16.0,
                    h: 22.0,
                };
                p.label(text, key, 15.0, true, Ink::Normal);
                x += w + 8.0;
            }
            let area = Rect {
                x: p.x,
                y: 204.0,
                w: p.w,
                h: 190.0,
            };
            p.add(
                id::TRY,
                area,
                Kind::TextBox {
                    text: String::new(),
                },
            );
            let at = Rect {
                x: p.x,
                y: 410.0,
                w: p.w,
                h: 66.0,
            };
            let note = words::TRAY_HINT;
            p.label(at, note, 14.0, false, Ink::Dim);
            "Finish"
        }
    };
    for i in 0..SETUP_STEPS {
        let current = i == step;
        let done = if i <= step { 100 } else { 0 };
        let x = 48.0 + 28.0 * i as f32;
        let at = Rect {
            x,
            y: height - 57.0,
            w: if current { 20.0 } else { 16.0 },
            h: 6.0,
        };
        p.add(0, at, Kind::Progress(done));
    }
    let y = height - 76.0;
    if step > 0 {
        let at = Rect {
            x: width - 48.0 - 150.0 - 98.0,
            y,
            w: 90.0,
            h: 44.0,
        };
        p.button(id::BACK, at, "Back", "Back", Look::Quiet);
    }
    let at = Rect {
        x: width - 48.0 - 150.0,
        y,
        w: 150.0,
        h: 44.0,
    };
    p.button(id::NEXT, at, next, next, Look::Primary);
    p.widgets
}

fn index_of(model: &Model) -> usize {
    MODELS
        .iter()
        .position(|m| std::ptr::eq(m, model))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(size: (f32, f32), widgets: &[Widget], what: &str) {
        let solid: Vec<_> = widgets
            .iter()
            .filter(|w| !matches!(w.kind, Kind::Surface { .. } | Kind::Line))
            .filter(|w| !matches!(&w.kind, Kind::Label { text, .. } if text.is_empty()))
            .collect();
        for (i, a) in solid.iter().enumerate() {
            let r = a.rect;
            assert!(r.x >= 0.0 && r.y >= 0.0, "{what}: {a:?}");
            assert!(r.x + r.w <= size.0 && r.y + r.h <= size.1, "{what}: {a:?}");
            for b in &solid[i + 1..] {
                let s = b.rect;
                let apart =
                    r.x + r.w <= s.x || s.x + s.w <= r.x || r.y + r.h <= s.y || s.y + s.h <= r.y;
                assert!(apart, "{what}: {a:?} overlaps {b:?}");
                assert!(a.id == 0 || a.id != b.id, "{what}: id {} twice", a.id);
            }
        }
    }

    #[test]
    fn nothing_overlaps_or_leaves_the_window() {
        let settings = Settings::default();
        for (installed, busy) in [([true; 3], false), ([false; 3], true), ([false; 3], false)] {
            let facts = Facts {
                settings: &settings,
                model: &MODELS[1],
                suggested: 2,
                installed_models: installed,
                download: busy.then_some((&MODELS[1], 40)),
                shortcut: "Ctrl+Alt+Shift+Space".into(),
                reading_keys: busy,
                testing: busy,
                heard: false,
                autostart: true,
                installed: busy,
                typing_allowed: !busy,
                message: "A message",
            };
            for (page, name) in PAGES.iter().enumerate() {
                check(SETTINGS_SIZE, &settings_page(page, &facts), name);
            }
            for step in 0..SETUP_STEPS {
                check(
                    SETUP_SIZE,
                    &setup_page(step, &facts),
                    &format!("step {step}"),
                );
            }
        }
    }
}
