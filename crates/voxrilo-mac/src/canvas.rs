//! Drawing into the current view. Sizes are points, counted from the top left;
//! AppKit takes care of the display's scale.

use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSFontWeightRegular, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSGraphicsContext, NSLineCapStyle, NSLineJoinStyle,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSShadow, NSStringDrawingOptions,
    NSStringNSExtendedStringDrawing,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// Red, green and blue in the lower bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    pub(crate) fn native(self, alpha: f64) -> Retained<NSColor> {
        let part = |shift: u32| f64::from((self.0 >> shift) as u8) / 255.0;
        NSColor::colorWithSRGBRed_green_blue_alpha(part(16), part(8), part(0), alpha)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub(crate) fn native(self) -> NSRect {
        NSRect::new(
            NSPoint::new(self.x.into(), self.y.into()),
            NSSize::new(self.w.max(0.0).into(), self.h.max(0.0).into()),
        )
    }

    pub(crate) fn grown(self, by: f32) -> Self {
        Self {
            x: self.x - by,
            y: self.y - by,
            w: self.w + 2.0 * by,
            h: self.h + 2.0 * by,
        }
    }

    pub(crate) fn contains(self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Font {
    pub size: f32,
    pub bold: bool,
}

impl Font {
    pub(crate) fn native(self) -> Retained<NSFont> {
        // SAFETY: constants of AppKit.
        let weight = unsafe {
            if self.bold {
                NSFontWeightSemibold
            } else {
                NSFontWeightRegular
            }
        };
        NSFont::systemFontOfSize_weight(self.size.into(), weight)
    }
}

fn shape(rect: Rect, radius: f32) -> Retained<NSBezierPath> {
    let radius = f64::from(radius.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0));
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect.native(), radius, radius)
}

pub fn fill(rect: Rect, radius: f32, color: Color, alpha: f32) {
    color.native(alpha.into()).set();
    shape(rect, radius).fill();
}

/// Lies inside of `rect`.
pub fn outline(rect: Rect, radius: f32, width: f32, color: Color) {
    color.native(1.0).set();
    let path = shape(rect.grown(-width / 2.0), radius - width / 2.0);
    path.setLineWidth(width.into());
    path.stroke();
}

/// Fills a shape that casts a soft shadow downwards.
pub fn raised(rect: Rect, radius: f32, color: Color) {
    let shadow = NSShadow::new();
    // Shadows do not follow the flipped coordinates.
    shadow.setShadowOffset(NSSize::new(0.0, -4.0));
    shadow.setShadowBlurRadius(18.0);
    shadow.setShadowColor(Some(&Color(0).native(0.26)));
    NSGraphicsContext::saveGraphicsState_class();
    shadow.set();
    fill(rect, radius, color, 1.0);
    NSGraphicsContext::restoreGraphicsState_class();
}

pub fn lines(points: &[(f32, f32)], width: f32, color: Color) {
    color.native(1.0).set();
    let path = NSBezierPath::bezierPath();
    path.setLineWidth(width.into());
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    for (i, (x, y)) in points.iter().enumerate() {
        let at = NSPoint::new((*x).into(), (*y).into());
        if i == 0 {
            path.moveToPoint(at);
        } else {
            path.lineToPoint(at);
        }
    }
    path.stroke();
}

type Attributes = NSDictionary<NSString, AnyObject>;

fn attributes(font: Font, color: Color) -> Retained<Attributes> {
    // Breaks between words, and ends with an ellipsis if there is no more room.
    let paragraph = NSMutableParagraphStyle::new();
    let (font, color) = (font.native(), color.native(1.0));
    let values: [&AnyObject; 3] = [&font, &color, &paragraph];
    // SAFETY: constants of AppKit.
    let keys = unsafe {
        [
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        ]
    };
    NSDictionary::from_slices(&keys, &values)
}

fn options() -> NSStringDrawingOptions {
    NSStringDrawingOptions::UsesLineFragmentOrigin
        | NSStringDrawingOptions::TruncatesLastVisibleLine
}

pub fn text(text: &str, rect: Rect, font: Font, color: Color) {
    let attributes = attributes(font, color);
    // SAFETY: the attributes have the types that AppKit documents.
    unsafe {
        NSString::from_str(text).drawWithRect_options_attributes_context(
            rect.native(),
            options(),
            Some(&attributes),
            None,
        );
    }
}

pub fn measure(text: &str, max_width: f32, font: Font) -> (f32, f32) {
    let attributes = attributes(font, Color(0));
    // SAFETY: as in `text`.
    let size = unsafe {
        NSString::from_str(text).boundingRectWithSize_options_attributes_context(
            NSSize::new(max_width.into(), 10_000.0),
            options(),
            Some(&attributes),
            None,
        )
    }
    .size;
    (size.width.ceil() as f32, size.height.ceil() as f32)
}
