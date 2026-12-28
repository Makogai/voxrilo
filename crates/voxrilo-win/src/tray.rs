use crate::{
    canvas::{Canvas, Color, Rect},
    menu::{self, Anchor},
    overlay::taskbar_is_light,
    shell::WM_TRAY,
    wide,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{CreateBitmap, DeleteObject},
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu,
            GetCursorPos, GetSystemMetrics, HICON, HMENU, ICONINFO, MF_CHECKED, MF_GRAYED,
            MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow,
            TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
        },
    },
};
use windows::core::{Error, PCWSTR, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    /// `id` must not be 0, which stands for "nothing chosen".
    Command {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        /// What is chosen in it now.
        value: String,
        items: Vec<MenuItem>,
    },
    Separator,
}

pub struct Tray {
    window: HWND,
    icon: HICON,
    tooltip: String,
    recording: bool,
}

impl Tray {
    pub fn new(window: HWND, tooltip: &str) -> Result<Self> {
        let mut tray = Self {
            window,
            icon: HICON::default(),
            tooltip: tooltip.into(),
            recording: false,
        };
        tray.restore()?;
        Ok(tray)
    }

    /// Adds the icon, also after Explorer restarted.
    pub fn restore(&mut self) -> Result<()> {
        self.replace_icon()?;
        let mut data = self.data();
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `data` is complete and correctly sized.
        unsafe {
            // Clears a leftover entry, which would make adding fail.
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            Shell_NotifyIconW(NIM_ADD, &data).ok()?;
            Shell_NotifyIconW(NIM_SETVERSION, &data).ok()
        }
    }

    pub fn set_recording(&mut self, recording: bool) -> Result<()> {
        if self.recording == recording {
            return Ok(());
        }
        self.recording = recording;
        self.replace_icon()?;
        // SAFETY: as in `restore`.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) }.ok()
    }

    pub fn set_tip(&mut self, tooltip: &str) -> Result<()> {
        self.tooltip = tooltip.into();
        // SAFETY: as in `restore`.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) }.ok()
    }

    /// Opens the menu at the pointer.
    pub fn open_menu(&self, items: Vec<MenuItem>) -> Result<()> {
        let mut at = POINT::default();
        // SAFETY: a plain query.
        unsafe { GetCursorPos(&mut at)? };
        let anchor = Anchor {
            area: RECT {
                left: at.x,
                top: at.y,
                right: at.x,
                bottom: at.y,
            },
            above: true,
            width: 320.0,
            owner: self.window,
        };
        menu::open(0, items, anchor)
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip = wide(&self.tooltip);
        let len = tip.len().min(data.szTip.len() - 1);
        data.szTip[..len].copy_from_slice(&tip[..len]);
        data
    }

    fn replace_icon(&mut self) -> Result<()> {
        let color = match (self.recording, taskbar_is_light()) {
            (true, _) => Color(0x00FF_5B2E),
            (false, true) => Color(0x0017_181A),
            (false, false) => Color(0x00FF_FFFF),
        };
        let icon = draw_icon(color)?;
        self.free_icon();
        self.icon = icon;
        Ok(())
    }

    fn free_icon(&mut self) {
        if !self.icon.is_invalid() {
            // SAFETY: created by `draw_icon`; the taskbar keeps its own copy.
            let _ = unsafe { DestroyIcon(self.icon) };
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: removes our own icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        self.free_icon();
    }
}

/// The mark: a text cursor opened into a waveform.
fn draw_icon(color: Color) -> Result<HICON> {
    // SAFETY: a plain query.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let unit = size as f32 / 16.0;
    let mut canvas = Canvas::new(size, size)?;
    for (i, height) in [3.0, 8.0, 14.0, 8.0, 3.0].into_iter().enumerate() {
        let bar = Rect {
            x: (1.0 + i as f32 * 3.0) * unit,
            y: (16.0 - height) / 2.0 * unit,
            w: 2.0 * unit,
            h: height * unit,
        };
        canvas.fill(bar, unit, color, 1.0);
    }
    // SAFETY: Windows copies both bitmaps into the icon.
    unsafe {
        let mask = CreateBitmap(size, size, 1, 1, None);
        if mask.is_invalid() {
            return Err(Error::from_thread());
        }
        let info = ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: canvas.bitmap(),
            ..Default::default()
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Shows a Windows menu and returns the chosen command.
pub(crate) fn native_menu(
    owner: HWND,
    items: &[MenuItem],
    at: POINT,
    above: bool,
) -> Result<Option<u32>> {
    let menu = Menu::build(items)?;
    // SAFETY: the menu lives until the call returns.
    let chosen = unsafe {
        // Required, or the menu would stay open when clicking elsewhere.
        let _ = SetForegroundWindow(owner);
        let mut flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        if above {
            flags |= TPM_BOTTOMALIGN;
        }
        let chosen = TrackPopupMenu(menu.0, flags, at.x, at.y, None, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        chosen
    };
    Ok((chosen.0 != 0).then_some(chosen.0 as u32))
}

struct Menu(HMENU);

impl Menu {
    fn build(items: &[MenuItem]) -> Result<Self> {
        // SAFETY: labels are copied by Windows. A submenu belongs to its parent
        // once appended, so its guard is forgotten then.
        unsafe {
            let menu = Self(CreatePopupMenu()?);
            for item in items {
                match item {
                    MenuItem::Separator => AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?,
                    MenuItem::Command {
                        id,
                        label,
                        checked,
                        enabled,
                    } => {
                        let mut flags = MF_STRING;
                        if *checked {
                            flags |= MF_CHECKED;
                        }
                        if !*enabled {
                            flags |= MF_GRAYED;
                        }
                        // A single & would underline the next letter.
                        let label = wide(&label.replace('&', "&&"));
                        AppendMenuW(menu.0, flags, *id as usize, PCWSTR(label.as_ptr()))?;
                    }
                    MenuItem::Submenu { label, items, .. } => {
                        let submenu = Self::build(items)?;
                        let label = wide(label);
                        let handle = submenu.0.0 as usize;
                        AppendMenuW(menu.0, MF_POPUP, handle, PCWSTR(label.as_ptr()))?;
                        std::mem::forget(submenu);
                    }
                }
            }
            Ok(menu)
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: destroys the menu and its submenus once.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}
