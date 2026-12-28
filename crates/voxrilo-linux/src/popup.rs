//! A window without a frame that floats above everything else and never takes
//! the keyboard focus by itself.

use crate::{
    canvas::Canvas,
    display::{Display, display},
    error::Result,
};
use std::rc::Rc;
use x11rb::{
    connection::Connection,
    protocol::{
        shape::{ConnectionExt as _, SK, SO},
        xproto::{
            Atom, AtomEnum, ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
            EventMask, PropMode, Rectangle, StackMode, Window, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

pub(crate) struct Popup {
    display: Rc<Display>,
    pub window: Window,
    pub at: (i32, i32),
    size: (i32, i32),
    visible: bool,
    /// Whether the last drawing had soft edges.
    soft: bool,
    /// What the window shows.
    canvas: Option<Canvas>,
}

impl Popup {
    pub fn new(kind: Atom, events: EventMask) -> Result<Self> {
        let display = display()?;
        let window = display.conn.generate_id()?;
        let (depth, visual, map) = display.look(true);
        let mut settings = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .border_pixel(0)
            .event_mask(events | EventMask::EXPOSURE);
        if let Some(map) = map {
            settings = settings.colormap(map);
        }
        display.conn.create_window(
            depth,
            window,
            display.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &settings,
        )?;
        display.conn.change_property32(
            PropMode::REPLACE,
            window,
            display.atoms._NET_WM_WINDOW_TYPE,
            AtomEnum::ATOM,
            &[kind],
        )?;
        display.conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"voxrilo\0Voxrilo\0",
        )?;
        Ok(Self {
            display,
            window,
            at: (0, 0),
            size: (0, 0),
            visible: false,
            soft: true,
            canvas: None,
        })
    }

    /// Lets clicks through to what is below, or not.
    pub fn set_click_through(&self, on: bool) -> Result<()> {
        let conn = &self.display.conn;
        if on {
            let (order, none) = (ClipOrdering::UNSORTED, &[]);
            conn.shape_rectangles(SO::SET, SK::INPUT, order, self.window, 0, 0, none)?;
        } else {
            conn.shape_mask(SO::SET, SK::INPUT, self.window, 0, 0, x11rb::NONE)?;
        }
        Ok(())
    }

    /// Shows new content at a place on the screen.
    pub fn show(&mut self, canvas: Canvas, at: (i32, i32), opacity: f32) -> Result<()> {
        let conn = &self.display.conn;
        let size = (canvas.width, canvas.height);
        let soft = self.display.has_compositor();
        if self.at != at || self.size != size || !self.visible {
            let place = ConfigureWindowAux::new()
                .x(at.0)
                .y(at.1)
                .width(size.0 as u32)
                .height(size.1 as u32)
                .stack_mode(StackMode::ABOVE);
            conn.configure_window(self.window, &place)?;
        }
        if !soft && (self.size != size || self.soft) {
            // Without a compositor there is no transparency, so the window
            // gets the shape itself.
            let rows = solid_rows(&canvas);
            let order = ClipOrdering::YX_BANDED;
            conn.shape_rectangles(SO::SET, SK::BOUNDING, order, self.window, 0, 0, &rows)?;
        } else if soft && !self.soft {
            conn.shape_mask(SO::SET, SK::BOUNDING, self.window, 0, 0, x11rb::NONE)?;
        }
        (self.at, self.size, self.soft) = (at, size, soft);
        if !self.visible {
            conn.map_window(self.window)?;
            self.visible = true;
        }
        self.canvas = Some(canvas);
        self.draw(opacity)
    }

    /// Moves it and changes how much shines through.
    pub fn move_to(&mut self, at: (i32, i32), opacity: f32) -> Result<()> {
        if self.at != at {
            self.at = at;
            let place = ConfigureWindowAux::new().x(at.0).y(at.1);
            self.display.conn.configure_window(self.window, &place)?;
        }
        self.draw(opacity)
    }

    /// Copies the content to the screen again.
    pub fn draw(&self, opacity: f32) -> Result<()> {
        let Some(canvas) = &self.canvas else {
            return Ok(());
        };
        if self.soft && opacity < 1.0 {
            let faded = canvas.faded(opacity);
            self.display.put(self.window, &faded, (0, 0), true)?;
        } else {
            self.display.put(self.window, canvas, (0, 0), true)?;
        }
        self.display.flush()
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.canvas = None;
            let _ = self.display.conn.unmap_window(self.window);
            let _ = self.display.flush();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        let _ = self.display.conn.destroy_window(self.window);
        let _ = self.display.flush();
    }
}

/// One rectangle per row, around what is not see-through. Shadows are left out.
fn solid_rows(canvas: &Canvas) -> Vec<Rectangle> {
    let width = canvas.width as usize;
    let rows = canvas.pixels().chunks(width).enumerate();
    rows.filter_map(|(y, row)| {
        let solid = |p: &u32| p >> 24 > 127;
        let from = row.iter().position(solid)?;
        let to = row.iter().rposition(solid)?;
        Some(Rectangle {
            x: from as i16,
            y: y as i16,
            width: (to - from + 1) as u16,
            height: 1,
        })
    })
    .collect()
}
