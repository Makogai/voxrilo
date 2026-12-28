//! Decides what may be typed while the user is still speaking.
//!
//! Recognition runs again and again over the growing recording, and its last
//! words often change. Typed text is never taken back, so a word is released
//! only when two results in a row agree on it, or when the speaker pauses.
//! Punctuation waits for the next word, because a pause looks like a full stop.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Speaking,
    /// The recording ends in silence, so its last word is complete.
    Paused,
}

/// How far a new result may shift against what was typed.
const DRIFT: usize = 3;
/// Typed words compared to find the place to go on.
const CONTEXT: usize = 4;

pub struct LiveText {
    /// The newest words of unfinished speech, which are never typed.
    margin: usize,
    /// Words typed from the current segment, in comparable form.
    typed: Vec<String>,
    previous: Vec<String>,
    /// Punctuation after the last typed word.
    held: String,
    started: bool,
}

impl Default for LiveText {
    fn default() -> Self {
        Self::new(2)
    }
}

impl LiveText {
    /// A larger margin types later, but gets fewer words wrong.
    pub fn new(margin: usize) -> Self {
        Self {
            margin,
            typed: Vec::new(),
            previous: Vec::new(),
            held: String::new(),
            started: false,
        }
    }

    /// Takes a result for the whole current segment; returns what to type now.
    pub fn update(&mut self, text: &str, spaced: bool, stage: Stage) -> String {
        let words: Vec<String> = if spaced {
            text.split_whitespace().map(str::to_owned).collect()
        } else {
            text.chars().map(String::from).collect()
        };
        let plain: Vec<String> = words.iter().map(|w| comparable(w)).collect();
        let stable = match stage {
            Stage::Paused => words.len(),
            Stage::Speaking => {
                let agreed = plain.iter().zip(&self.previous).take_while(|(a, b)| a == b);
                agreed.count().min(words.len().saturating_sub(self.margin))
            }
        };
        let from = self.resume_at(&plain);
        if from > 0 && !self.typed.is_empty() {
            self.held = split_punctuation(&words[from - 1]).1.to_owned();
        }
        let mut out = String::new();
        for i in from..stable.max(from) {
            let (body, punctuation) = split_punctuation(&words[i]);
            out.push_str(&self.held);
            if spaced && self.started {
                out.push(' ');
            }
            out.push_str(body);
            self.held = punctuation.to_owned();
            self.started = true;
            self.typed.push(plain[i].clone());
        }
        self.previous = plain;
        out
    }

    /// Later results no longer contain what was said so far.
    pub fn end_segment(&mut self) {
        self.typed.clear();
        self.previous.clear();
    }

    /// The punctuation still owed.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.held)
    }

    /// Index of the first word that has not been typed. Matches the last typed
    /// words, since a new result may split or join earlier ones differently.
    fn resume_at(&self, words: &[String]) -> usize {
        let count = self.typed.len();
        let score = |end: usize| {
            let typed = self.typed.iter().rev().take(CONTEXT);
            typed
                .zip(words[..end].iter().rev())
                .filter(|(a, b)| a == b)
                .count()
        };
        (count.saturating_sub(DRIFT)..=count + DRIFT)
            .filter(|&end| end <= words.len())
            .max_by_key(|&end| (score(end), std::cmp::Reverse(end.abs_diff(count))))
            .unwrap_or(words.len())
    }
}

fn comparable(word: &str) -> String {
    let letters: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.is_empty() {
        word.to_owned()
    } else {
        letters.to_lowercase()
    }
}

/// Splits off closing punctuation. A lone symbol counts as a word.
fn split_punctuation(word: &str) -> (&str, &str) {
    let body = word.trim_end_matches(|c: char| ".,!?;:…。、，！？".contains(c));
    if body.is_empty() {
        (word, "")
    } else {
        word.split_at(body.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stage::{Paused, Speaking};

    fn typed(steps: &[(&str, Stage)]) -> String {
        let mut live = LiveText::default();
        let mut out: String = steps
            .iter()
            .map(|(t, s)| live.update(t, true, *s))
            .collect();
        out.push_str(&live.finish());
        out
    }

    #[test]
    fn words_wait_until_two_results_agree() {
        let mut live = LiveText::default();
        assert_eq!(live.update("I scream", true, Speaking), "");
        assert_eq!(live.update("Ice cream is", true, Speaking), "");
        assert_eq!(
            live.update("Ice cream is good", true, Speaking),
            "Ice cream"
        );
        assert_eq!(live.update("Ice cream is good.", true, Paused), " is good");
        assert_eq!(live.update("Ice cream is good.", true, Paused), "");
        assert_eq!(live.finish(), ".");
    }

    #[test]
    fn full_stop_of_a_thinking_pause_becomes_what_it_should_be() {
        let steps = [("I came.", Paused), ("I came, I saw.", Paused)];
        assert_eq!(typed(&steps), "I came, I saw.");
    }

    #[test]
    fn a_changed_word_count_neither_repeats_nor_skips() {
        let steps = [
            ("we can not go there", Paused),
            ("we cannot go there today", Paused),
        ];
        assert_eq!(typed(&steps), "we can not go there today");
        let steps = [
            ("we cannot go there", Paused),
            ("we can not go there today", Paused),
        ];
        assert_eq!(typed(&steps), "we cannot go there today");
    }

    #[test]
    fn a_shorter_result_types_nothing() {
        let steps = [("one two three four", Paused), ("one two", Paused)];
        assert_eq!(typed(&steps), "one two three four");
    }

    #[test]
    fn segments_are_joined_with_one_space() {
        let mut live = LiveText::default();
        let mut out = live.update("First part.", true, Paused);
        live.end_segment();
        out += &live.update("Second part.", true, Paused);
        out += &live.finish();
        assert_eq!(out, "First part. Second part.");
    }

    #[test]
    fn scripts_without_spaces_get_none() {
        let mut live = LiveText::default();
        let mut out = live.update("你好", false, Paused);
        out += &live.update("你好，世界。", false, Paused);
        out += &live.finish();
        assert_eq!(out, "你好，世界。");
    }
}
