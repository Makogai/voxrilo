//! The connection to the X server and what is known about the screens.

use crate::{
    canvas::Canvas,
    error::{Error, Result},
    shell::{UiEvent, push_event},
};
use rustix::fd::{AsFd, BorrowedFd};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        randr::ConnectionExt as _,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ColormapAlloc, ConnectionExt as _,
            CreateGCAux, EventMask, Gcontext, ImageFormat, PropMode, VisualClass, Visualid, Window,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

x11rb::atom_manager! {
    pub(crate) Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        UTF8_STRING,
        VOXRILO_PASTE,
        WM_DELETE_WINDOW,
        WM_PROTOCOLS,
        _GTK_THEME_VARIANT,
        _NET_ACTIVE_WINDOW,
        _NET_WM_CM_S0,
        _NET_WM_ICON,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DROPDOWN_MENU,
        _NET_WM_WINDOW_TYPE_NOTIFICATION,
        _NET_WORKAREA,
        text_plain_utf8: b"text/plain;charset=utf-8",
        text_plain: b"text/plain",
    }
}

/// A rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    pub fn overlaps(&self, other: Self) -> bool {
        let common = self.common(other);
        common.w > 0 && common.h > 0
    }

    /// The smallest area with both.
    pub fn around(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }

    fn common(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self {
            x,
            y,
            w: (self.x + self.w).min(other.x + other.w) - x,
            h: (self.y + self.h).min(other.y + other.h) - y,
        }
    }
}

pub(crate) struct Display {
    pub conn: RustConnection,
    pub root: Window,
    pub atoms: Atoms,
    root_depth: u8,
    root_visual: Visualid,
    /// Visual and color map with an alpha channel.
    alpha: Option<(Visualid, u32)>,
    gc: Gcontext,
    gc_alpha: Cell<Option<Gcontext>>,
}

thread_local! {
    static DISPLAY: OnceCell<Rc<Display>> = const { OnceCell::new() };
}

/// The connection of the main thread.
pub(crate) fn display() -> Result<Rc<Display>> {
    DISPLAY.with(|cell| {
        if let Some(display) = cell.get() {
            return Ok(Rc::clone(display));
        }
        let display = Rc::new(Display::open()?);
        Ok(Rc::clone(cell.get_or_init(|| display)))
    })
}

impl Display {
    fn open() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| {
            let hint = if crate::on_wayland() {
                "Voxrilo needs XWayland to show its windows"
            } else {
                "Voxrilo needs a graphical session"
            };
            Error::new(format!("{hint} ({e})."))
        })?;
        let atoms = Atoms::new(&conn)?.reply()?;
        // Large images need it. Asked for now, answered later.
        conn.prefetch_maximum_request_bytes();
        let screen = &conn.setup().roots[screen];
        let (root, root_depth, root_visual) = (screen.root, screen.root_depth, screen.root_visual);
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == VisualClass::TRUE_COLOR && v.red_mask == 0x00FF_0000)
            .map(|v| v.visual_id);
        let alpha = match visual {
            Some(visual) => {
                let map = conn.generate_id()?;
                conn.create_colormap(ColormapAlloc::NONE, map, root, visual)?;
                Some((visual, map))
            }
            None => None,
        };
        let gc = conn.generate_id()?;
        conn.create_gc(gc, root, &CreateGCAux::new().graphics_exposures(0))?;
        // The scale is a property of the root window.
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        Ok(Self {
            conn,
            root,
            atoms,
            root_depth,
            root_visual,
            alpha,
            gc,
            gc_alpha: Cell::new(None),
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.conn.stream().as_fd()
    }

    pub fn flush(&self) -> Result<()> {
        Ok(self.conn.flush()?)
    }

    pub fn poll(&self) -> Result<Option<Event>> {
        Ok(self.conn.poll_for_event()?)
    }

    pub fn numbers(&self, window: Window, name: Atom, kind: AtomEnum) -> Vec<u32> {
        let reply = self
            .conn
            .get_property(false, window, name, kind, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok());
        reply
            .and_then(|r| Some(r.value32()?.collect()))
            .unwrap_or_default()
    }

    /// Whether windows can be see-through, for shadows and round corners.
    pub fn has_compositor(&self) -> bool {
        let owner = self.conn.get_selection_owner(self.atoms._NET_WM_CM_S0);
        self.alpha.is_some()
            && owner
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|r| r.owner != x11rb::NONE)
    }

    pub fn active_window(&self) -> Option<Window> {
        self.numbers(self.root, self.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW)
            .first()
            .copied()
            .filter(|w| *w != x11rb::NONE)
    }

    /// 0 if the window does not say.
    pub fn process_of(&self, window: Window) -> u32 {
        self.numbers(window, self.atoms._NET_WM_PID, AtomEnum::CARDINAL)
            .first()
            .copied()
            .unwrap_or(0)
    }

    /// Where a window is on the screen, without its frame.
    pub fn window_area(&self, window: Window) -> Option<Area> {
        let size = self.conn.get_geometry(window).ok()?;
        let at = self
            .conn
            .translate_coordinates(window, self.root, 0, 0)
            .ok()?;
        let (size, at) = (size.reply().ok()?, at.reply().ok()?);
        Some(Area {
            x: at.dst_x.into(),
            y: at.dst_y.into(),
            w: size.width.into(),
            h: size.height.into(),
        })
    }

    /// The middle of each screen.
    pub fn screens(&self) -> Vec<(i32, i32)> {
        let reply = self.conn.randr_get_monitors(self.root, true).ok();
        let monitors = reply.and_then(|c| c.reply().ok()).map(|r| r.monitors);
        let middle = |m: x11rb::protocol::randr::MonitorInfo| {
            (
                i32::from(m.x) + i32::from(m.width) / 2,
                i32::from(m.y) + i32::from(m.height) / 2,
            )
        };
        monitors
            .unwrap_or_default()
            .into_iter()
            .map(middle)
            .collect()
    }

    /// The part of a screen that panels leave free: of the screen at a place,
    /// or of the main one.
    pub fn free_area(&self, at: Option<(i32, i32)>) -> Area {
        let whole = self.window_area(self.root).unwrap_or(Area {
            x: 0,
            y: 0,
            w: 1280,
            h: 720,
        });
        let monitors = self
            .conn
            .randr_get_monitors(self.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.monitors)
            .unwrap_or_default();
        let area = |m: &x11rb::protocol::randr::MonitorInfo| Area {
            x: m.x.into(),
            y: m.y.into(),
            w: m.width.into(),
            h: m.height.into(),
        };
        let screen = at
            .and_then(|(x, y)| monitors.iter().map(area).find(|m| m.contains(x, y)))
            .or_else(|| monitors.iter().find(|m| m.primary).map(area))
            .or_else(|| monitors.first().map(area))
            .unwrap_or(whole);
        // One rectangle around all screens, so it only helps at the edges.
        let work = self.numbers(self.root, self.atoms._NET_WORKAREA, AtomEnum::CARDINAL);
        if let [x, y, w, h, ..] = work[..] {
            let free = screen.common(Area {
                x: x as i32,
                y: y as i32,
                w: w as i32,
                h: h as i32,
            });
            if free.w > screen.w / 2 && free.h > screen.h / 2 {
                return free;
            }
        }
        screen
    }

    /// 1.0 at 96 dots per inch, as set by the desktop.
    pub fn scale(&self) -> f32 {
        let (name, kind) = (AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING);
        let reply = self
            .conn
            .get_property(false, self.root, name, kind, 0, 65536)
            .ok()
            .and_then(|c| c.reply().ok());
        let text = reply.map(|r| String::from_utf8_lossy(&r.value).into_owned());
        scale_from(&text.unwrap_or_default())
    }

    pub fn set_text(&self, window: Window, name: Atom, text: &str) -> Result<()> {
        let kind = self.atoms.UTF8_STRING;
        self.conn
            .change_property8(PropMode::REPLACE, window, name, kind, text.as_bytes())?;
        Ok(())
    }

    /// Copies pixels into a window of ours, made with the same `alpha`.
    pub fn put(&self, window: Window, canvas: &Canvas, at: (i32, i32), alpha: bool) -> Result<()> {
        let (gc, depth) = match (alpha && self.alpha.is_some(), self.gc_alpha.get()) {
            (false, _) => (self.gc, self.root_depth),
            (true, Some(gc)) => (gc, 32),
            (true, None) => {
                // A context only fits windows of the same depth.
                let gc = self.conn.generate_id()?;
                let settings = CreateGCAux::new().graphics_exposures(0);
                self.conn.create_gc(gc, window, &settings)?;
                self.gc_alpha.set(Some(gc));
                (gc, 32)
            }
        };
        let row = canvas.width as usize * 4;
        // Requests have a size limit, so tall images go in strips.
        let most = (self.conn.maximum_request_bytes().min(1 << 22) - 64) / row;
        let bytes = canvas.bytes();
        for (i, strip) in bytes.chunks(row * most.max(1)).enumerate() {
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                window,
                gc,
                canvas.width as u16,
                (strip.len() / row) as u16,
                at.0 as i16,
                (at.1 + (i * most) as i32) as i16,
                0,
                depth,
                strip,
            )?;
        }
        Ok(())
    }

    /// Depth, visual and color map for a window.
    pub fn look(&self, alpha: bool) -> (u8, Visualid, Option<u32>) {
        match self.alpha.filter(|_| alpha) {
            Some((visual, map)) => (32, visual, Some(map)),
            None => (COPY_DEPTH_FROM_PARENT, self.root_visual, None),
        }
    }
}

fn scale_from(resources: &str) -> f32 {
    let dpi = resources
        .lines()
        .find_map(|l| l.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok());
    // Quarters look clean, and nothing should get smaller than designed.
    (dpi.unwrap_or(96.0) / 96.0 * 4.0).round().clamp(4.0, 16.0) / 4.0
}

/// Notices a new scale.
pub(crate) fn on_event(event: &Event) -> bool {
    match event {
        Event::PropertyNotify(e) if display().is_ok_and(|d| d.root == e.window) => {
            if e.atom == u32::from(AtomEnum::RESOURCE_MANAGER) {
                push_event(UiEvent::PanelRescaled);
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_follows_the_dots_per_inch() {
        assert_eq!(scale_from(""), 1.0);
        assert_eq!(scale_from("Xcursor.size:\t24\nXft.dpi:\t192\n"), 2.0);
        assert_eq!(scale_from("Xft.dpi: 120"), 1.25);
        assert_eq!(scale_from("Xft.dpi: 72"), 1.0);
    }

    #[test]
    fn areas_overlap_in_their_common_part() {
        let area = |x, y, w, h| Area { x, y, w, h };
        let (screen, free) = (area(1920, 0, 1920, 1080), area(0, 32, 3840, 1000));
        assert_eq!(screen.common(free), area(1920, 32, 1920, 1000));
    }
}
