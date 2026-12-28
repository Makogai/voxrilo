//! A small software canvas with premultiplied alpha.
//!
//! The overlay is a few rounded shapes and a line of text. Drawing it here
//! avoids keeping a GPU renderer in memory for the whole session.

use crate::wide;
use std::{cell::RefCell, ops::Range};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
        DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_NOPREFIX, DT_WORDBREAK,
        DeleteDC, DeleteObject, DrawTextW, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
        SelectObject, SetBkColor, SetTextColor,
    },
};
use windows::core::{Error, Result, w};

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

/// A memory bitmap selected into its own device context.
struct Bitmap {
    dc: HDC,
    handle: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u32,
    len: usize,
}

impl Bitmap {
    fn new(width: i32, height: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: rows run from top to bottom.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: Windows allocates width * height 32-bit pixels, zeroed.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut pixels = std::ptr::null_mut();
            let handle = match CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                Ok(handle) => handle,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let previous = SelectObject(dc, handle.into());
            Ok(Self {
                dc,
                handle,
                previous,
                pixels: pixels.cast(),
                len: (width * height) as usize,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the allocation lives as long as `self` and is only used here.
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.len) }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: restores the context before freeing what was selected into it.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.handle.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub struct Canvas {
    bitmap: Bitmap,
    /// Rows that may be drawn on.
    clip: Range<usize>,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Self> {
        let (width, height) = (width.max(1), height.max(1));
        Ok(Self {
            bitmap: Bitmap::new(width, height)?,
            clip: 0..height as usize,
            width,
            height,
        })
    }

    /// Limits drawing to these rows.
    pub fn clip_rows(&mut self, from: f32, to: f32) {
        self.clip = span(from, to, self.height);
    }

    pub fn dc(&self) -> HDC {
        self.bitmap.dc
    }

    pub fn bitmap(&self) -> HBITMAP {
        self.bitmap.handle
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
        let pixels = self.bitmap.pixels();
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
        let pixels = self.bitmap.pixels();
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
    pub fn text(&mut self, text: &str, rect: Rect, font: Font, color: Color) -> Result<()> {
        let (w, h) = (rect.w.ceil() as i32, rect.h.ceil() as i32);
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        // GDI writes no alpha. White on black in grayscale gives the coverage of
        // each pixel, which is then blended in the wanted color.
        let mut mask = Bitmap::new(w, h)?;
        draw_text(
            mask.dc,
            text,
            font,
            &mut RECT {
                right: w,
                bottom: h,
                ..Default::default()
            },
            DT_END_ELLIPSIS,
        );
        let (left, top) = (rect.x.round() as i32, rect.y.round() as i32);
        let (width, clip) = (self.width, self.clip.clone());
        let pixels = self.bitmap.pixels();
        for (i, coverage) in mask.pixels().iter().enumerate() {
            let (x, y) = (left + i as i32 % w, top + i as i32 / w);
            let coverage = coverage & 0xFF;
            if coverage > 0 && (0..width).contains(&x) && clip.contains(&(y.max(-1) as usize)) {
                let pixel = &mut pixels[(y * width + x) as usize];
                *pixel = blend(*pixel, color, coverage as f32 / 255.0);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn pixel(&mut self, x: i32, y: i32) -> u32 {
        let at = (y * self.width + x) as usize;
        self.bitmap.pixels()[at]
    }
}

/// Width and height of `text` when wrapped to `max_width`.
pub fn measure(text: &str, max_width: f32, font: Font) -> (f32, f32) {
    // SAFETY: a temporary context, deleted below.
    let dc = unsafe { CreateCompatibleDC(None) };
    let mut rect = RECT {
        right: max_width as i32,
        ..Default::default()
    };
    draw_text(dc, text, font, &mut rect, DT_CALCRECT);
    // SAFETY: created above.
    let _ = unsafe { DeleteDC(dc) };
    (rect.right as f32, rect.bottom as f32)
}

fn draw_text(dc: HDC, text: &str, font: Font, rect: &mut RECT, extra: DRAW_TEXT_FORMAT) {
    let mut text = wide(text);
    text.pop();
    if text.is_empty() {
        *rect = RECT::default();
        return;
    }
    // SAFETY: the shared font is deselected again and never deleted.
    unsafe {
        let previous = SelectObject(dc, font_handle(font).into());
        SetBkColor(dc, COLORREF(0));
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        DrawTextW(
            dc,
            &mut text,
            rect,
            DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL | extra,
        );
        SelectObject(dc, previous);
    }
}

/// Fonts are kept, because Windows takes about a millisecond to prepare one.
/// There are only a few sizes for each display scale.
fn font_handle(font: Font) -> HFONT {
    thread_local! {
        static FONTS: RefCell<Vec<((i32, i32), HFONT)>> = const { RefCell::new(Vec::new()) };
    }
    let key = (font.size.round() as i32, if font.bold { 600 } else { 400 });
    FONTS.with_borrow_mut(|fonts| {
        if let Some((_, handle)) = fonts.iter().find(|(k, _)| *k == key) {
            return *handle;
        }
        // SAFETY: constant strings.
        let handle = unsafe {
            CreateFontW(
                -key.0,
                0,
                0,
                0,
                key.1,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI Variable Text"),
            )
        };
        fonts.push((key, handle));
        handle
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
        let mut canvas = Canvas::new(40, 20).unwrap();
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
                let mut fast = Canvas::new(50, 34).unwrap();
                let mut exact = Canvas::new(50, 34).unwrap();
                draw(&mut fast, rect, radius, true);
                draw(&mut exact, rect, radius, false);
                assert!(
                    fast.bitmap.pixels() == exact.bitmap.pixels(),
                    "{name} with radius {radius}"
                );
            }
        }
    }

    #[test]
    fn colors_never_exceed_alpha() {
        let mut canvas = Canvas::new(80, 40).unwrap();
        canvas.shadow(ALL, 8.0, 20.0, 0.3);
        canvas.fill(ALL, 8.0, Color(0x00FF_FFFF), 0.6);
        canvas
            .text(
                "Wq",
                ALL,
                Font {
                    size: 14.0,
                    bold: true,
                },
                Color(0x00FF_FFFF),
            )
            .unwrap();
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
        let mut canvas = Canvas::new(80, 30).unwrap();
        canvas
            .text(
                "M",
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 80.0,
                    h: 30.0,
                },
                font,
                Color(0),
            )
            .unwrap();
        assert!((0..80).any(|x| (0..30).any(|y| canvas.pixel(x, y) >> 24 > 128)));
    }
}
