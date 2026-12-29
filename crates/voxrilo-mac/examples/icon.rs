//! Draws the app icon as an icon set for `iconutil`; see scripts/package-macos.sh.

#[cfg(target_os = "macos")]
fn main() {
    use objc2::AllocAnyThread;
    use objc2_app_kit::{
        NSBezierPath, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace,
        NSGraphicsContext,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

    let folder = std::path::PathBuf::from(std::env::args().nth(1).expect("name a folder"));
    std::fs::create_dir_all(&folder).unwrap();
    for (name, size) in [
        ("16x16", 16),
        ("16x16@2x", 32),
        ("32x32", 32),
        ("32x32@2x", 64),
        ("128x128", 128),
        ("128x128@2x", 256),
        ("256x256", 256),
        ("256x256@2x", 512),
        ("512x512", 512),
        ("512x512@2x", 1024),
    ] {
        // SAFETY: no buffer is passed in, so AppKit allocates one of this size.
        let image = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                size,
                size,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }
        .unwrap();
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&image).unwrap();
        NSGraphicsContext::setCurrentContext(Some(&context));
        // Apple's grid: a tile of 824 in a square of 1024.
        let unit = size as f64 / 1024.0;
        let rounded = |x: f64, y: f64, w: f64, h: f64, radius: f64| {
            let area = NSRect::new(
                NSPoint::new(x * unit, y * unit),
                NSSize::new(w * unit, h * unit),
            );
            let radius = radius * unit;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(area, radius, radius).fill();
        };
        NSColor::colorWithSRGBRed_green_blue_alpha(0.09, 0.094, 0.102, 1.0).set();
        rounded(100.0, 100.0, 824.0, 824.0, 185.0);
        // The mark: a text cursor opened into a waveform.
        NSColor::whiteColor().set();
        for (i, height) in [128.0, 308.0, 514.0, 308.0, 128.0].into_iter().enumerate() {
            let x = 512.0 + (i as f64 - 2.0) * 116.0 - 38.0;
            rounded(x, 512.0 - height / 2.0, 76.0, height, 38.0);
        }
        context.flushGraphics();
        // SAFETY: no properties are passed.
        let png = unsafe {
            image.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        };
        let path = folder.join(format!("icon_{name}.png"));
        std::fs::write(path, png.unwrap().to_vec()).unwrap();
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
