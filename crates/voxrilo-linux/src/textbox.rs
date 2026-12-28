//! Several lines of text to edit, for the settings window.

use crate::{
    canvas::{Canvas, Color, Font, Rect, metrics, with_text},
    keys::{DeadKeys, Press},
};
use cosmic_text::{
    Action, Attrs, Buffer, Change, Cursor, Edit, Editor, Hinting, Motion, Selection, Shaping, Wrap,
};
use std::time::{Duration, Instant};
use xkeysym::Keysym;

const SIZE: f32 = 16.0;
/// The caret is on and off for this long.
const BLINK: Duration = Duration::from_millis(530);
/// Then it stays on, so that nothing has to wake up any more.
const BLINK_FOR: Duration = Duration::from_secs(10);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// What a key press asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wish {
    Copy(String),
    Paste,
}

pub(crate) struct Inks {
    pub text: Color,
    pub selection: Color,
}

pub(crate) struct TextBox {
    editor: Editor<'static>,
    dead_keys: DeadKeys,
    scale: f32,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// The last click: when, where, and how many there were in a row.
    clicked: Option<(Instant, (i32, i32), u8)>,
    /// The caret is on from here.
    touched: Instant,
}

impl TextBox {
    /// `size` is in pixels.
    pub fn new(text: &str, size: (f32, f32), scale: f32) -> Self {
        let mut buffer = Buffer::new_empty(metrics(font(scale)));
        buffer.set_hinting(Hinting::Enabled);
        buffer.set_wrap(Wrap::WordOrGlyph);
        with_text(|fonts| {
            let look = fonts.attributes(false);
            buffer.set_text(text, &look, Shaping::Advanced, None);
        });
        let mut new = Self {
            editor: Editor::new(buffer),
            dead_keys: DeadKeys::default(),
            scale: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            clicked: None,
            touched: Instant::now(),
        };
        new.resize(size, scale);
        new
    }

    pub fn resize(&mut self, size: (f32, f32), scale: f32) {
        self.scale = scale;
        let metrics = metrics(font(scale));
        self.editor
            .with_buffer_mut(|b| b.set_metrics_and_size(metrics, Some(size.0), Some(size.1)));
        with_text(|fonts| self.editor.shape_as_needed(&mut fonts.system, false));
    }

    pub fn text(&self) -> String {
        self.editor.with_buffer(|buffer| {
            let lines: Vec<&str> = buffer.lines.iter().map(|l| l.text()).collect();
            lines.join("\n")
        })
    }

    /// Puts text in place of the selection.
    pub fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.change(|editor, look| {
            editor.insert_string(&text, Some(cosmic_text::AttrsList::new(look)));
        });
    }

    fn change(&mut self, action: impl FnOnce(&mut Editor<'static>, &Attrs<'_>)) {
        self.touched = Instant::now();
        with_text(|fonts| {
            self.editor.start_change();
            action(&mut self.editor, &fonts.attributes(false));
            if let Some(change) = self.editor.finish_change()
                && !change.items.is_empty()
            {
                self.undo.push(change);
                self.redo.clear();
            }
            self.editor.shape_as_needed(&mut fonts.system, false);
        });
    }

    fn act(&mut self, action: Action) {
        with_text(|fonts| {
            self.editor.start_change();
            self.editor.action(&mut fonts.system, action);
            if let Some(change) = self.editor.finish_change()
                && !change.items.is_empty()
            {
                self.undo.push(change);
                self.redo.clear();
            }
            self.editor.shape_as_needed(&mut fonts.system, false);
        });
    }

    fn step_back(&mut self, forward: bool) {
        let from = if forward {
            &mut self.redo
        } else {
            &mut self.undo
        };
        let Some(mut change) = from.pop() else { return };
        if !forward {
            change.reverse();
        }
        self.editor.set_selection(Selection::None);
        self.editor.apply_change(&change);
        if !forward {
            change.reverse();
        }
        if forward {
            self.undo.push(change);
        } else {
            self.redo.push(change);
        }
        with_text(|fonts| self.editor.shape_as_needed(&mut fonts.system, false));
    }

    /// Handles a key press.
    pub fn key(&mut self, press: &Press) -> Option<Wish> {
        self.touched = Instant::now();
        let ctrl = press.ctrl && !press.alt;
        let motion = match press.symbol {
            Keysym::Left | Keysym::KP_Left if ctrl => Some(Motion::LeftWord),
            Keysym::Right | Keysym::KP_Right if ctrl => Some(Motion::RightWord),
            Keysym::Home | Keysym::KP_Home if ctrl => Some(Motion::BufferStart),
            Keysym::End | Keysym::KP_End if ctrl => Some(Motion::BufferEnd),
            Keysym::Left | Keysym::KP_Left => Some(Motion::Left),
            Keysym::Right | Keysym::KP_Right => Some(Motion::Right),
            Keysym::Up | Keysym::KP_Up => Some(Motion::Up),
            Keysym::Down | Keysym::KP_Down => Some(Motion::Down),
            Keysym::Home | Keysym::KP_Home => Some(Motion::Home),
            Keysym::End | Keysym::KP_End => Some(Motion::End),
            Keysym::Page_Up | Keysym::KP_Page_Up => Some(Motion::PageUp),
            Keysym::Page_Down | Keysym::KP_Page_Down => Some(Motion::PageDown),
            _ => None,
        };
        if let Some(motion) = motion {
            self.go(motion, press.shift);
            return None;
        }
        match press.symbol {
            Keysym::BackSpace => {
                if ctrl && self.editor.selection() == Selection::None {
                    self.go(Motion::LeftWord, true);
                }
                self.act(Action::Backspace);
            }
            Keysym::Insert | Keysym::KP_Insert if press.shift => return Some(Wish::Paste),
            Keysym::Insert | Keysym::KP_Insert if ctrl => return self.copy(),
            Keysym::Delete | Keysym::KP_Delete => {
                if press.shift {
                    return self.cut();
                }
                if ctrl && self.editor.selection() == Selection::None {
                    self.go(Motion::RightWord, true);
                }
                self.act(Action::Delete);
            }
            Keysym::Return | Keysym::KP_Enter => self.insert("\n"),
            _ if ctrl => {
                // The key counts, whatever the layout calls it.
                let letter = press.character.map(|c| c.to_ascii_lowercase());
                match letter {
                    Some('a') => self.select_all(),
                    Some('c') => return self.copy(),
                    Some('x') => return self.cut(),
                    Some('v') => return Some(Wish::Paste),
                    Some('z') => self.step_back(press.shift),
                    Some('y') => self.step_back(true),
                    _ => {}
                }
            }
            _ if press.alt || press.win => {}
            _ => {
                let text = self.dead_keys.text(press);
                if !text.is_empty() {
                    self.insert(&text);
                }
            }
        }
        None
    }

    fn go(&mut self, motion: Motion, select: bool) {
        let before = self.editor.cursor();
        match (select, self.editor.selection_bounds()) {
            (true, None) => self.editor.set_selection(Selection::Normal(before)),
            (true, _) => {}
            (false, Some((start, end))) => {
                self.editor.set_selection(Selection::None);
                // Left and right only leave the selection.
                let edge = match motion {
                    Motion::Left => Some(start),
                    Motion::Right => Some(end),
                    _ => None,
                };
                if let Some(edge) = edge {
                    self.editor.set_cursor(edge);
                    with_text(|f| self.editor.shape_as_needed(&mut f.system, false));
                    return;
                }
            }
            (false, None) => self.editor.set_selection(Selection::None),
        }
        self.act(Action::Motion(motion));
    }

    fn select_all(&mut self) {
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.act(Action::Motion(Motion::BufferEnd));
    }

    fn copy(&self) -> Option<Wish> {
        let text = self.editor.copy_selection()?;
        (!text.is_empty()).then_some(Wish::Copy(text))
    }

    fn cut(&mut self) -> Option<Wish> {
        let wish = self.copy()?;
        self.change(|editor, _| {
            editor.delete_selection();
        });
        Some(wish)
    }

    /// The button went down at a place in the box.
    pub fn press(&mut self, x: i32, y: i32, extend: bool) {
        let now = Instant::now();
        self.touched = now;
        let count = match self.clicked {
            Some((when, at, count))
                if now - when < DOUBLE_CLICK && (at.0 - x).abs() < 6 && (at.1 - y).abs() < 6 =>
            {
                count % 3 + 1
            }
            _ => 1,
        };
        self.clicked = Some((now, (x, y), count));
        self.act(match count {
            _ if extend => Action::Drag { x, y },
            1 => Action::Click { x, y },
            2 => Action::DoubleClick { x, y },
            _ => Action::TripleClick { x, y },
        });
    }

    pub fn drag(&mut self, x: i32, y: i32) {
        self.touched = Instant::now();
        self.act(Action::Drag { x, y });
    }

    /// Scrolls without moving the caret.
    pub fn scroll(&mut self, lines: f32) {
        let pixels = lines * metrics(font(self.scale)).line_height;
        with_text(|fonts| {
            self.editor
                .action(&mut fonts.system, Action::Scroll { pixels });
            self.editor
                .with_buffer_mut(|b| b.shape_until_scroll(&mut fonts.system, false));
        });
    }

    /// The caret starts anew when the box gets the focus.
    pub fn wake(&mut self) {
        self.touched = Instant::now();
    }

    /// Whether the caret is visible, and when that changes.
    pub fn caret(&self, now: Instant) -> (bool, Option<Instant>) {
        let passed = now.saturating_duration_since(self.touched);
        if passed > BLINK_FOR {
            return (true, None);
        }
        let phase = (passed.as_millis() / BLINK.as_millis()) as u32;
        (
            phase.is_multiple_of(2),
            Some(self.touched + BLINK * (phase + 1)),
        )
    }

    /// Draws the text with the top left corner of `area` at its place.
    pub fn draw(&mut self, canvas: &mut Canvas, area: Rect, inks: &Inks, caret: bool) {
        let bounds = self.editor.selection_bounds();
        let cursor = self.editor.cursor();
        let caret_width = (1.5 * self.scale).round().max(1.0);
        let place = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: (area.x + x).round(),
            y: (area.y + y).round(),
            w,
            h,
        };
        canvas.clip_rows(area.y, area.y + area.h);
        self.editor.with_buffer(|buffer| {
            for run in buffer.layout_runs() {
                let Some((start, end)) = bounds else { break };
                if run.line_i < start.line || run.line_i > end.line {
                    continue;
                }
                for (x, w) in run.highlight(start, end) {
                    let mark = place(x, run.line_top, w.ceil(), run.line_height);
                    canvas.fill(mark, 0.0, inks.selection, 1.0);
                }
                if run.glyphs.is_empty() && end.line > run.line_i {
                    let w = 6.0 * self.scale;
                    let mark = place(0.0, run.line_top, w, run.line_height);
                    canvas.fill(mark, 0.0, inks.selection, 1.0);
                }
            }
        });
        let at = (area.x.round() as i32, area.y.round() as i32);
        with_text(|fonts| {
            self.editor
                .with_buffer_mut(|buffer| canvas.glyphs(fonts, buffer, at, inks.text));
        });
        if caret {
            self.editor.with_buffer(|buffer| {
                let on = |run: cosmic_text::LayoutRun| {
                    Some((run.cursor_position(&cursor)?, run.line_top, run.line_height))
                };
                if let Some((x, y, h)) = buffer.layout_runs().find_map(on) {
                    canvas.fill(place(x, y, caret_width, h), 0.0, inks.text, 1.0);
                }
            });
        }
        canvas.clip_rows(0.0, canvas.height as f32);
    }
}

fn font(scale: f32) -> Font {
    Font {
        size: SIZE * scale,
        bold: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(symbol: Keysym, ctrl: bool, shift: bool) -> Press {
        Press {
            symbol,
            character: symbol.key_char().filter(|c| !c.is_control()),
            shift,
            ctrl,
            alt: false,
            win: false,
        }
    }

    fn text_box(text: &str) -> TextBox {
        TextBox::new(text, (300.0, 100.0), 1.0)
    }

    #[test]
    fn typing_goes_to_the_caret() {
        let mut text = text_box("one\ntwo");
        text.key(&press(Keysym::End, true, false));
        for symbol in [Keysym::Return, Keysym::dead_caron, Keysym::c, Keysym::a] {
            text.key(&press(symbol, false, false));
        }
        assert_eq!(text.text(), "one\ntwo\nča");
        text.key(&press(Keysym::BackSpace, false, false));
        assert_eq!(text.text(), "one\ntwo\nč");
    }

    #[test]
    fn a_selection_is_copied_replaced_and_brought_back() {
        let mut text = text_box("one two");
        text.key(&press(Keysym::End, false, false));
        text.key(&press(Keysym::Left, true, true));
        let copied = text.key(&press(Keysym::c, true, false));
        assert_eq!(copied, Some(Wish::Copy("two".into())));
        text.insert("đ 😀");
        assert_eq!(text.text(), "one đ 😀");
        text.key(&press(Keysym::z, true, false));
        assert_eq!(text.text(), "one two");
        text.key(&press(Keysym::y, true, false));
        assert_eq!(text.text(), "one đ 😀");
        text.key(&press(Keysym::a, true, false));
        assert!(text.key(&press(Keysym::x, true, false)).is_some());
        assert_eq!(text.text(), "");
        assert_eq!(text.key(&press(Keysym::v, true, false)), Some(Wish::Paste));
    }

    #[test]
    fn the_caret_stops_blinking() {
        let text = text_box("");
        let at = |ms| text.caret(text.touched + Duration::from_millis(ms));
        assert!(at(10).0 && !at(600).0 && at(1100).0);
        assert_eq!(at(11_000), (true, None));
    }
}
