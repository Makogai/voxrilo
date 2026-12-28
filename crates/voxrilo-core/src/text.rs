//! Deterministic cleanup between recognition and insertion.
//!
//! Nothing here may change the meaning of what was said.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SerbianScript {
    #[default]
    Latin,
    /// Leave the script exactly as the model wrote it.
    AsRecognized,
}

#[derive(Debug, Clone, Copy)]
pub struct TextOptions {
    pub punctuation: bool,
    pub capitalize: bool,
    pub trailing_space: bool,
    pub serbian_script: SerbianScript,
}

/// Turns raw model output into the text to insert. An empty result means that
/// nothing was said.
///
/// `language` is the detected language code, such as `sr`.
pub fn finish(raw: &str, language: &str, options: TextOptions) -> String {
    let spoken = drop_sound_labels(raw);
    // Line breaks become spaces: a typed Enter could send a message or run a command.
    let mut text = spoken
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !text.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    if options.serbian_script == SerbianScript::Latin && matches!(language, "sr" | "bs" | "hr") {
        text = serbian_to_latin(&text);
    }
    if !options.punctuation {
        text = strip_punctuation(&text);
    }
    if !options.capitalize {
        text = lowercase_first(&text);
    }
    if options.trailing_space {
        text.push(' ');
    }
    text
}

/// Joins separately recognized parts, each with its detected language.
pub fn join(parts: &[(&str, &str)], options: TextOptions) -> String {
    let plain = TextOptions {
        trailing_space: false,
        ..options
    };
    let finished: Vec<_> = parts
        .iter()
        .map(|(raw, language)| finish(raw, language, plain))
        .filter(|text| !text.is_empty())
        .collect();
    let spaced = parts
        .iter()
        .all(|(_, language)| crate::language::is_spaced(language));
    let mut text = finished.join(if spaced { " " } else { "" });
    if options.trailing_space && !text.is_empty() {
        text.push(' ');
    }
    text
}

/// Types `write` whenever `say` was heard.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Replacement {
    pub say: String,
    pub write: String,
}

/// Reads one replacement per line, as in `get hub = GitHub`. Other lines are
/// returned as mistakes.
pub fn read_replacements(text: &str) -> (Vec<Replacement>, Vec<&str>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once('=').map(|(a, b)| (a.trim(), b.trim())) {
            Some((say, write)) if !say.is_empty() && !write.is_empty() => {
                good.push(Replacement {
                    say: say.into(),
                    write: write.into(),
                });
            }
            _ => bad.push(line),
        }
    }
    (good, bad)
}

/// Replaces whole words, whatever their case. Replaced text is not looked at
/// again, so replacements cannot feed each other.
pub fn replace(text: &str, replacements: &[Replacement]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut after_word = false;
    while let Some(next) = rest.chars().next() {
        let hit = replacements.iter().filter(|_| !after_word).find_map(|r| {
            let len = prefix_ignoring_case(rest, &r.say)?;
            let ends = rest[len..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
            ends.then_some((len, &r.write))
        });
        if let Some((len, write)) = hit {
            out.push_str(write);
            rest = &rest[len..];
            after_word = true;
        } else {
            out.push(next);
            rest = &rest[next.len_utf8()..];
            after_word = next.is_alphanumeric();
        }
    }
    out
}

/// Length of the start of `text` that equals `wanted`.
fn prefix_ignoring_case(text: &str, wanted: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    for w in wanted.chars() {
        let (_, c) = chars.next()?;
        if !c.to_lowercase().eq(w.to_lowercase()) {
            return None;
        }
    }
    (!wanted.is_empty()).then(|| chars.next().map_or(text.len(), |(at, _)| at))
}

/// Removes labels such as `[BLANK_AUDIO]` and `(music)` that Whisper emits for
/// non-speech. Only known labels go: people do dictate brackets.
fn drop_sound_labels(raw: &str) -> String {
    const LABELS: [&str; 9] = [
        "blank_audio",
        "blank audio",
        "music",
        "silence",
        "applause",
        "laughter",
        "noise",
        "inaudible",
        "no speech",
    ];
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find(['[', '(']) {
        let close = if rest[start..].starts_with('[') {
            ']'
        } else {
            ')'
        };
        let Some(len) = rest[start..].find(close) else {
            break;
        };
        let label = rest[start + 1..start + len].trim().to_lowercase();
        out.push_str(&rest[..start]);
        if !LABELS.contains(&label.as_str()) {
            out.push_str(&rest[start..=start + len]);
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}

/// Drops sentence punctuation at word ends; `3.5`, `it's` and `example.com` stay.
fn strip_punctuation(text: &str) -> String {
    text.split(' ')
        .map(|word| word.trim_end_matches(['.', ',', '!', '?', ';', ':', '…']))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn lowercase_first(text: &str) -> String {
    let first_word = text.split(' ').next().unwrap_or_default();
    let capitals = first_word.chars().filter(|c| c.is_uppercase()).count();
    // "I", "I'm", "NASA" and "GitHub" are not capitalized because of their position.
    if capitals != 1 || first_word == "I" || first_word.starts_with("I'") {
        return text.to_owned();
    }
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_lowercase().chain(chars).collect())
}

/// Serbian Cyrillic to Latin. This direction has no ambiguity.
fn serbian_to_latin(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let latin = match lower {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'ђ' => "đ",
            'е' => "e",
            'ж' => "ž",
            'з' => "z",
            'и' => "i",
            'ј' => "j",
            'к' => "k",
            'л' => "l",
            'љ' => "lj",
            'м' => "m",
            'н' => "n",
            'њ' => "nj",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'ћ' => "ć",
            'у' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "c",
            'ч' => "č",
            'џ' => "dž",
            'ш' => "š",
            _ => {
                out.push(c);
                continue;
            }
        };
        if c == lower {
            out.push_str(latin);
            continue;
        }
        // Љ is "Lj" in Ljubav but "LJ" in LJUBAV.
        let beside_capital = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .is_some_and(|n| n.is_uppercase())
        };
        if beside_capital(Some(i + 1)) || beside_capital(i.checked_sub(1)) {
            out.extend(latin.chars().flat_map(char::to_uppercase));
        } else {
            let mut letters = latin.chars();
            out.extend(
                letters
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .chain(letters),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: TextOptions = TextOptions {
        punctuation: true,
        capitalize: true,
        trailing_space: false,
        serbian_script: SerbianScript::Latin,
    };

    #[test]
    fn keeps_words_and_joins_lines() {
        assert_eq!(
            finish("  Hello there,\n how are you? ", "en", PLAIN),
            "Hello there, how are you?"
        );
    }

    #[test]
    fn silence_labels_produce_no_text() {
        for raw in [
            "",
            " [BLANK_AUDIO]",
            "(Music)",
            " [ Silence ] ",
            "...",
            "[MUSIC] [BLANK_AUDIO]",
        ] {
            assert_eq!(
                finish(
                    raw,
                    "en",
                    TextOptions {
                        trailing_space: true,
                        ..PLAIN
                    }
                ),
                "",
                "{raw}"
            );
        }
    }

    #[test]
    fn replacements_match_whole_words_in_any_case() {
        let (list, bad) = read_replacements("get hub = GitHub\n\nnonsense\nžaba=Žabac\n= x");
        assert_eq!((list.len(), bad), (2, vec!["nonsense", "= x"]));
        assert_eq!(
            replace("Get hub, get hubs. ŽABA!", &list),
            "GitHub, get hubs. Žabac!"
        );
        assert_eq!(replace("", &list), "");
    }

    #[test]
    fn replacements_do_not_feed_each_other() {
        let (list, _) = read_replacements("a = b\nb = a a");
        assert_eq!(replace("a b", &list), "b a a");
    }

    #[test]
    fn parts_are_joined_with_single_spaces() {
        let options = TextOptions {
            trailing_space: true,
            ..PLAIN
        };
        assert_eq!(
            join(
                &[(" One.", "en"), ("[Music]", "en"), (" Два.", "sr")],
                options
            ),
            "One. Dva. "
        );
        assert_eq!(join(&[("[Music]", "en")], options), "");
    }

    #[test]
    fn dictated_brackets_survive() {
        assert_eq!(
            finish("See (page 4) [draft]", "en", PLAIN),
            "See (page 4) [draft]"
        );
        assert_eq!(
            finish("an open ( bracket", "en", PLAIN),
            "an open ( bracket"
        );
    }

    #[test]
    fn control_characters_never_reach_the_target() {
        assert_eq!(finish("ls\r\nrm\u{1b} x\t", "en", PLAIN), "ls rm x");
    }

    #[test]
    fn punctuation_can_be_removed_without_breaking_numbers() {
        let options = TextOptions {
            punctuation: false,
            ..PLAIN
        };
        assert_eq!(
            finish("Version 3.5, it's on example.com.", "en", options),
            "Version 3.5 it's on example.com"
        );
    }

    #[test]
    fn lowercase_start_spares_pronoun_and_names() {
        let options = TextOptions {
            capitalize: false,
            ..PLAIN
        };
        assert_eq!(finish("Send it to Ana", "en", options), "send it to Ana");
        assert_eq!(finish("I think so", "en", options), "I think so");
        assert_eq!(finish("GitHub is up", "en", options), "GitHub is up");
    }

    #[test]
    fn serbian_cyrillic_becomes_latin() {
        assert_eq!(
            finish("Љубав, њива и џеп. ЉУБАВ", "sr", PLAIN),
            "Ljubav, njiva i džep. LJUBAV"
        );
        assert_eq!(finish("Отвори GitHub", "sr", PLAIN), "Otvori GitHub");
    }

    #[test]
    fn other_cyrillic_languages_are_untouched() {
        assert_eq!(finish("Привет", "ru", PLAIN), "Привет");
    }
}
