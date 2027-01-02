//! Gives the program its icon and version details. Writes a compiled resource
//! file directly, so that no resource compiler is needed.

use std::{env, fs, path::Path};

const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;
const VERSION: u16 = 16;
const SIZES: [usize; 5] = [16, 24, 32, 48, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |name| env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "macos" {
        // The bindings name many system libraries that Voxrilo does not use.
        println!("cargo:rustc-link-arg-bins=-Wl,-dead_strip_dylibs");
        // Its class is only looked up by name while running, so the linker would
        // drop it too. macOS 27 no longer loads it on its own.
        println!("cargo:rustc-link-arg-bins=-Wl,-needed_framework,ServiceManagement");
    }
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    if env::var_os("CARGO_FEATURE_GPU").is_some() {
        // Computers without a graphics driver must still be able to start it.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:vulkan-1.dll");
    }
    let mut out = Vec::new();
    // An empty entry marks the 32-bit resource format.
    resource(&mut out, 0, 0, &[]);
    let mut group = [0_u16, 1, SIZES.len() as u16]
        .map(u16::to_le_bytes)
        .concat();
    for (i, size) in SIZES.into_iter().enumerate() {
        let image = icon(size);
        let number = i as u16 + 1;
        // 0 stands for 256.
        group.extend([size as u8, size as u8, 0, 0]);
        group.extend([1_u16, 32].map(u16::to_le_bytes).concat());
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(number.to_le_bytes());
        resource(&mut out, ICON, number, &image);
    }
    resource(&mut out, ICON_GROUP, 1, &group);
    resource(&mut out, VERSION, 1, &version(&var("CARGO_PKG_VERSION")));
    let path = Path::new(&var("OUT_DIR")).join("voxrilo.res");
    fs::write(&path, out).expect("could not write the resource file");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn resource(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32_u32.to_le_bytes());
    for number in [kind, name] {
        out.extend([0xFF, 0xFF]);
        out.extend(number.to_le_bytes());
    }
    // Data version, flags (movable, pure), language (US English), two versions.
    out.extend(0_u32.to_le_bytes());
    out.extend([0x1030_u16, 0x0409].map(u16::to_le_bytes).concat());
    out.extend([0; 8]);
    out.extend(data);
    pad(out);
}

fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// The mark on a dark tile: a text cursor opened into a waveform.
fn icon(size: usize) -> Vec<u8> {
    let mut out = Vec::new();
    // Bitmap header. The height counts the color image and the unused mask.
    out.extend(
        [40_u32, size as u32, 2 * size as u32]
            .map(u32::to_le_bytes)
            .concat(),
    );
    out.extend([1_u16, 32].map(u16::to_le_bytes).concat());
    out.extend([0; 24]);
    let unit = size as f32 / 32.0;
    let inside = |x: f32, y: f32, left: f32, top: f32, w: f32, h: f32, radius: f32| {
        let dx = (x - left - w / 2.0).abs() - (w / 2.0 - radius);
        let dy = (y - top - h / 2.0).abs() - (h / 2.0 - radius);
        let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
        (0.5 - distance * unit).clamp(0.0, 1.0)
    };
    // Bitmaps store the bottom row first.
    for row in (0..size).rev() {
        for column in 0..size {
            let (x, y) = ((column as f32 + 0.5) / unit, (row as f32 + 0.5) / unit);
            let tile = inside(x, y, 0.0, 0.0, 32.0, 32.0, 7.0);
            let bars = [5.0, 12.0, 20.0, 12.0, 5.0];
            let bar = bars
                .iter()
                .enumerate()
                .map(|(i, h)| inside(x, y, 5.5 + 4.5 * i as f32, 16.0 - h / 2.0, 3.0, *h, 1.5));
            let bar = bar.fold(0.0, f32::max);
            let mix = |dark: f32| (dark + (255.0 - dark) * bar) as u8;
            out.extend([mix(26.0), mix(24.0), mix(23.0), (tile * 255.0) as u8]);
        }
    }
    out.extend(vec![0; size.div_ceil(32) * 4 * size]);
    out
}

fn version(text: &str) -> Vec<u8> {
    let mut parts = text.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (high, low) = (next() << 16 | next(), next() << 16);
    let fixed: Vec<u8> = [
        0xFEEF_04BD,
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3F,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ]
    .iter()
    .flat_map(|v: &u32| v.to_le_bytes())
    .collect();
    let wide = |s: &str| -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    let strings = [
        ("FileDescription", "Voxrilo"),
        ("ProductName", "Voxrilo"),
        ("FileVersion", text),
        ("ProductVersion", text),
    ]
    .map(|(name, value)| {
        block(
            name,
            value.encode_utf16().count() as u16 + 1,
            1,
            &wide(value),
            &[],
        )
    });
    let table = block("040904B0", 0, 1, &[], &strings);
    let info = block("StringFileInfo", 0, 1, &[], &[table]);
    let translation = [0x0409_u16, 0x04B0].map(u16::to_le_bytes).concat();
    let translation = block("Translation", 4, 0, &translation, &[]);
    let vars = block("VarFileInfo", 0, 1, &[], &[translation]);
    block(
        "VS_VERSION_INFO",
        fixed.len() as u16,
        0,
        &fixed,
        &[info, vars],
    )
}

/// One node of the version tree: length, value length, type, name, value, children.
fn block(name: &str, value_len: u16, kind: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = [0, value_len, kind].map(u16::to_le_bytes).concat();
    out.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    pad(&mut out);
    out.extend(value);
    for child in children {
        pad(&mut out);
        out.extend(child);
    }
    let len = out.len() as u16;
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}
