//! A small software canvas with premultiplied alpha, and text.
//!
//! The windows are a few rounded shapes and some text. Drawing them here avoids
//! a toolkit or a GPU renderer in memory for the whole session.

use cosmic_text::{
    Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Hinting, Metrics, Shaping,
    SwashCache, SwashContent, Weight, Wrap, fontdb,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    ops::Range,
    sync::{Mutex, PoisonError},
    thread::{self, JoinHandle},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Font {
    /// Pixels, already scaled for the display.
    pub size: f32,
    pub bold: bool,
}

#[derive(Clone)]
pub struct Canvas {
    pixels: Vec<u32>,
    /// Rows that may be drawn on.
    clip: Range<usize>,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        Self {
            pixels: vec![0; width as usize * height as usize],
            clip: 0..height as usize,
            width,
            height,
        }
    }

    /// Limits drawing to these rows.
    pub fn clip_rows(&mut self, from: f32, to: f32) {
        self.clip = span(from, to, self.height);
    }

    /// Blue, green, red and alpha, as X wants them on this machine.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: every bit pattern of a u32 is four valid bytes, and the
        // length covers the same memory.
        unsafe {
            std::slice::from_raw_parts(self.pixels.as_ptr().cast(), size_of_val(&*self.pixels))
        }
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// A copy that lets more of the background through.
    pub fn faded(&self, opacity: f32) -> Self {
        let part = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
        let fade = |p: &u32| {
            // Two channels at a time.
            let even = (((p & 0x00FF_00FF) * part) >> 8) & 0x00FF_00FF;
            let odd = ((p >> 8 & 0x00FF_00FF) * part) & 0xFF00_FF00;
            even | odd
        };
        Self {
            pixels: self.pixels.iter().map(fade).collect(),
            clip: self.clip.clone(),
            ..*self
        }
    }

    pub fn fill(&mut self, rect: Rect, radius: f32, color: Color, alpha: f32) {
        self.shade(rect, radius, (1.0, 0.5), color, |distance| {
            (0.5 - distance).clamp(0.0, 1.0) * alpha
        });
    }

    pub fn outline(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        self.shade(rect, radius, (1.0, width + 0.5), color, |distance| {
            let outer = (0.5 - distance).clamp(0.0, 1.0);
            let inner = (0.5 - (distance + width)).clamp(0.0, 1.0);
            outer - inner
        });
    }

    /// A soft shadow reaching `spread` pixels beyond the shape.
    pub fn shadow(&mut self, rect: Rect, radius: f32, spread: f32, strength: f32) {
        self.shade(rect, radius, (spread, 0.0), Color(0), |distance| {
            let near = (1.0 - distance / spread).clamp(0.0, 1.0);
            near * near * strength
        });
    }

    /// `alpha` turns the distance from the edge, negative inside, into opacity.
    /// It is 0 beyond `reach` and constant deeper than `depth`.
    fn shade(
        &mut self,
        rect: Rect,
        radius: f32,
        (reach, depth): (f32, f32),
        color: Color,
        alpha: impl Fn(f32) -> f32,
    ) {
        let radius = radius.min(rect.w / 2.0).min(rect.h / 2.0);
        let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let columns = span(rect.x - reach, rect.x + rect.w + reach, self.width);
        let width = self.width as usize;
        let rows = span(rect.y - reach, rect.y + rect.h + reach, self.height);
        let inner = alpha(-depth);
        let solid = blend(0, color, 1.0);
        let clip = self.clip.clone();
        let pixels = &mut self.pixels;
        for y in rows.start.max(clip.start)..rows.end.min(clip.end) {
            // Most pixels are deep inside, where no distance is needed.
            let middle = y as f32 + 0.5;
            let from_edge = (middle - rect.y).min(rect.y + rect.h - middle);
            let inset = if from_edge >= radius.max(depth) {
                depth
            } else if from_edge >= depth {
                radius.max(depth)
            } else {
                f32::INFINITY
            };
            let deep = if inset * 2.0 < rect.w {
                let from = (rect.x + inset).ceil().max(columns.start as f32) as usize;
                let to = (rect.x + rect.w - inset).floor().max(0.0) as usize;
                from..to.clamp(from, columns.end.max(from))
            } else {
                columns.end..columns.end
            };
            let row = &mut pixels[y * width..][..width];
            if inner >= 1.0 {
                row[deep.clone()].fill(solid);
            } else if inner > 0.0 {
                for pixel in &mut row[deep.clone()] {
                    *pixel = blend(*pixel, color, inner);
                }
            }
            for x in (columns.start..deep.start).chain(deep.end..columns.end) {
                // Signed distance from the pixel centre to the rounded rectangle.
                let dx = (x as f32 + 0.5 - cx).abs() - (rect.w / 2.0 - radius);
                let dy = (y as f32 + 0.5 - cy).abs() - (rect.h / 2.0 - radius);
                let outside = dx.max(0.0).hypot(dy.max(0.0));
                let distance = outside + dx.max(dy).min(0.0) - radius;
                let alpha = alpha(distance);
                if alpha > 0.0 {
                    row[x] = blend(row[x], color, alpha);
                }
            }
        }
    }

    /// A stroke with round ends.
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        let reach = width / 2.0 + 1.0;
        let columns = span(
            from.0.min(to.0) - reach,
            from.0.max(to.0) + reach,
            self.width,
        );
        let rows = span(
            from.1.min(to.1) - reach,
            from.1.max(to.1) + reach,
            self.height,
        );
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).max(f32::EPSILON);
        let (row, clip) = (self.width as usize, self.clip.clone());
        let pixels = &mut self.pixels;
        for y in rows.start.max(clip.start)..rows.end.min(clip.end) {
            for x in columns.clone() {
                let (px, py) = (x as f32 + 0.5 - from.0, y as f32 + 0.5 - from.1);
                let along = ((px * dx + py * dy) / length).clamp(0.0, 1.0);
                let distance = (px - along * dx).hypot(py - along * dy) - width / 2.0;
                let pixel = &mut pixels[y * row + x];
                *pixel = blend(*pixel, color, (0.5 - distance).clamp(0.0, 1.0));
            }
        }
    }

    /// Draws text in the system font, cut with an ellipsis if it does not fit.
    pub fn text(&mut self, text: &str, rect: Rect, font: Font, color: Color) {
        if rect.w <= 0.0 || rect.h <= 0.0 || text.is_empty() {
            return;
        }
        with_text(|fonts| {
            let mut buffer = fonts.layout(text, rect.w.ceil(), font, Some(rect.h.ceil() + 1.0));
            let at = (rect.x.round() as i32, rect.y.round() as i32);
            self.glyphs(fonts, &mut buffer, at, color);
        });
    }

    /// Draws prepared text with its top left corner at a place.
    pub fn glyphs(&mut self, fonts: &mut Fonts, buffer: &mut Buffer, at: (i32, i32), color: Color) {
        buffer.shape_until_scroll(&mut fonts.system, false);
        let (width, clip) = (self.width, self.clip.clone());
        let pixels = &mut self.pixels;
        let mut put = |x: i32, y: i32, color: Color, alpha: f32| {
            if (0..width).contains(&x) && y >= 0 && clip.contains(&(y as usize)) {
                let pixel = &mut pixels[(y * width + x) as usize];
                *pixel = blend(*pixel, color, alpha);
            }
        };
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let glyph = glyph.physical((0.0, run.line_y.round()), 1.0);
                let Some(image) = fonts.glyphs.get_image(&mut fonts.system, glyph.cache_key) else {
                    continue;
                };
                let left = at.0 + glyph.x + image.placement.left;
                let top = at.1 + glyph.y - image.placement.top;
                let columns = image.placement.width.max(1) as usize;
                let place = |i: usize| (left + (i % columns) as i32, top + (i / columns) as i32);
                match image.content {
                    SwashContent::Color => {
                        for (i, pixel) in image.data.as_chunks::<4>().0.iter().enumerate() {
                            let [r, g, b, a] = *pixel;
                            let (x, y) = place(i);
                            let color = Color(u32::from_be_bytes([0, r, g, b]));
                            put(x, y, color, f32::from(a) / 255.0);
                        }
                    }
                    _ => {
                        for (i, coverage) in image.data.iter().enumerate().filter(|(_, c)| **c > 0)
                        {
                            let (x, y) = place(i);
                            put(x, y, color, f32::from(*coverage) / 255.0);
                        }
                    }
                }
            }
        }
    }

    #[cfg(test)]
    fn pixel(&self, x: i32, y: i32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }
}

/// Width and height of `text` when wrapped to `max_width`.
pub fn measure(text: &str, max_width: f32, font: Font) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    with_text(|fonts| {
        let key = (
            text.to_owned(),
            max_width as u32,
            font.size.to_bits(),
            font.bold,
        );
        if let Some(size) = fonts.sizes.get(&key) {
            return *size;
        }
        let mut buffer = fonts.layout(text, max_width, font, None);
        buffer.shape_until_scroll(&mut fonts.system, false);
        let size = buffer
            .layout_runs()
            .fold((0.0_f32, 0.0_f32), |(w, h), run| {
                (
                    w.max(run.line_w.ceil()),
                    h.max(run.line_top + run.line_height),
                )
            });
        if fonts.sizes.len() > 400 {
            fonts.sizes.clear();
        }
        fonts.sizes.insert(key, size);
        size
    })
}

/// Everything needed to draw text.
pub struct Fonts {
    pub system: FontSystem,
    glyphs: SwashCache,
    family: String,
    sizes: HashMap<(String, u32, u32, bool), (f32, f32)>,
}

impl Fonts {
    fn load() -> Self {
        let system = FontSystem::new();
        let family = choose_family(system.db());
        Self {
            system,
            glyphs: SwashCache::new(),
            family,
            sizes: HashMap::new(),
        }
    }

    pub fn attributes(&self, bold: bool) -> Attrs<'_> {
        Attrs::new()
            .family(Family::Name(&self.family))
            .weight(if bold {
                Weight::SEMIBOLD
            } else {
                Weight::NORMAL
            })
    }

    fn layout(&mut self, text: &str, width: f32, font: Font, cut_at: Option<f32>) -> Buffer {
        let mut buffer = Buffer::new_empty(metrics(font));
        buffer.set_hinting(Hinting::Enabled);
        buffer.set_wrap(Wrap::WordOrGlyph);
        // Without a height, every line is laid out.
        buffer.set_size(Some(width), None);
        if let Some(height) = cut_at {
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Height(height)));
        }
        buffer.set_text(text, &self.attributes(font.bold), Shaping::Advanced, None);
        buffer
    }
}

pub fn metrics(font: Font) -> Metrics {
    Metrics::new(font.size, (font.size * 1.36).round())
}

/// The font of the desktop, or a similar one.
fn choose_family(db: &fontdb::Database) -> String {
    let installed = |name: &str| {
        db.faces()
            .any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
    };
    let wanted = crate::desktop::font_family();
    let known = [
        "Adwaita Sans",
        "Inter",
        "Cantarell",
        "Ubuntu Sans",
        "Ubuntu",
        "Noto Sans",
        "Open Sans",
        "Roboto",
        "DejaVu Sans",
        "Liberation Sans",
    ];
    wanted
        .into_iter()
        .chain(known.map(str::to_owned))
        .find(|name| installed(name))
        .unwrap_or_else(|| "sans-serif".into())
}

static LOADING: Mutex<Option<JoinHandle<Fonts>>> = Mutex::new(None);

/// Looks at the installed fonts in the background, which takes a moment.
pub(crate) fn load_fonts() {
    let mut loading = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    if loading.is_none() {
        *loading = thread::Builder::new()
            .name("voxrilo-fonts".into())
            .spawn(Fonts::load)
            .ok();
    }
}

/// Uses the fonts, waiting for them if they are still being loaded.
pub(crate) fn with_text<T>(action: impl FnOnce(&mut Fonts) -> T) -> T {
    thread_local! {
        static FONTS: RefCell<Option<Fonts>> = const { RefCell::new(None) };
    }
    FONTS.with_borrow_mut(|fonts| {
        action(fonts.get_or_insert_with(|| {
            let loading = LOADING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            loading
                .and_then(|thread| thread.join().ok())
                .unwrap_or_else(Fonts::load)
        }))
    })
}

fn span(from: f32, to: f32, limit: i32) -> Range<usize> {
    let clamp = |v: f32| v.clamp(0.0, limit as f32) as usize;
    clamp(from.floor())..clamp(to.ceil())
}

fn blend(under: u32, color: Color, alpha: f32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let top = if shift == 24 {
            255.0
        } else {
            (color.0 >> shift & 0xFF) as f32
        };
        let below = (under >> shift & 0xFF) as f32;
        out |= ((top * alpha + below * (1.0 - alpha)).round() as u32) << shift;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 40.0,
        h: 20.0,
    };

    #[test]
    fn rounded_fill_is_solid_inside_and_clear_at_corners() {
        let mut canvas = Canvas::new(40, 20);
        canvas.fill(ALL, 10.0, Color(0x00FF_5B2E), 1.0);
        assert_eq!(canvas.pixel(20, 10), 0xFFFF_5B2E);
        assert_eq!(canvas.pixel(0, 0), 0);
    }

    #[test]
    fn the_shortcut_for_inner_pixels_changes_nothing() {
        let rect = Rect {
            x: 3.4,
            y: 2.7,
            w: 41.3,
            h: 25.8,
        };
        type Draw = fn(&mut Canvas, Rect, f32, bool);
        // With an endless depth, every pixel takes the exact way.
        let draws: [(&str, Draw); 3] = [
            ("fill", |c, r, radius, fast| {
                let depth = if fast { 0.5 } else { 1e9 };
                c.shade(r, radius, (1.0, depth), Color(0x00FF_5B2E), |d| {
                    (0.5 - d).clamp(0.0, 1.0)
                });
            }),
            ("tint", |c, r, radius, fast| {
                let depth = if fast { 0.5 } else { 1e9 };
                c.shade(r, radius, (1.0, depth), Color(0x0012_3456), |d| {
                    (0.5 - d).clamp(0.0, 1.0) * 0.4
                });
            }),
            ("shadow", |c, r, radius, fast| {
                let depth = if fast { 0.0 } else { 1e9 };
                c.shade(r, radius, (6.0, depth), Color(0), |d| {
                    (1.0 - d / 6.0).clamp(0.0, 1.0) * 0.2
                });
            }),
        ];
        for (name, draw) in draws {
            for radius in [0.0, 7.5, 30.0] {
                let mut fast = Canvas::new(50, 34);
                let mut exact = Canvas::new(50, 34);
                draw(&mut fast, rect, radius, true);
                draw(&mut exact, rect, radius, false);
                assert!(fast.pixels == exact.pixels, "{name} with radius {radius}");
            }
        }
    }

    #[test]
    fn colors_never_exceed_alpha() {
        let mut canvas = Canvas::new(80, 40);
        canvas.shadow(ALL, 8.0, 20.0, 0.3);
        canvas.fill(ALL, 8.0, Color(0x00FF_FFFF), 0.6);
        canvas.text(
            "Wq",
            ALL,
            Font {
                size: 14.0,
                bold: true,
            },
            Color(0x00FF_FFFF),
        );
        for (x, y) in (0..80).flat_map(|x| (0..40).map(move |y| (x, y))) {
            let p = canvas.pixel(x, y);
            assert!([0, 8, 16].iter().all(|s| p >> s & 0xFF <= p >> 24), "{p:x}");
        }
    }

    #[test]
    fn text_is_drawn_and_measured() {
        let font = Font {
            size: 14.0,
            bold: false,
        };
        let (w, h) = measure("Listening", 400.0, font);
        assert!(w > 30.0 && h > 10.0, "{w}x{h}");
        assert!(measure("Listening for a while now", 60.0, font).1 > h * 1.9);
        let mut canvas = Canvas::new(80, 30);
        canvas.text(
            "M",
            Rect {
                x: 0.0,
                y: 0.0,
                w: 80.0,
                h: 30.0,
            },
            font,
            Color(0),
        );
        assert!((0..80).any(|x| (0..30).any(|y| canvas.pixel(x, y) >> 24 > 128)));
    }
}
