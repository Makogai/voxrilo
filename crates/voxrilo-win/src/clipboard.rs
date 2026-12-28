use crate::wide;
use windows::Win32::{
    Foundation::{GlobalFree, HANDLE, HWND},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
};

/// Replaces the clipboard with `text`. Called only when the user asks to copy.
pub fn copy_text(owner: HWND, text: &str) -> windows::core::Result<()> {
    struct Open;
    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: closes the clipboard opened below.
            let _ = unsafe { CloseClipboard() };
        }
    }
    let data = wide(text);
    // SAFETY: the block is large enough for `data`, and belongs to Windows once
    // SetClipboardData succeeds.
    unsafe {
        OpenClipboard(Some(owner))?;
        let _open = Open;
        EmptyClipboard()?;
        let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(data.as_slice()))?;
        let memory = GlobalLock(block).cast::<u16>();
        if memory.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread());
        }
        memory.copy_from_nonoverlapping(data.as_ptr(), data.len());
        // Reports an "error" of zero when the last lock is released.
        let _ = GlobalUnlock(block);
        if let Err(e) = SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(block.0))) {
            let _ = GlobalFree(Some(block));
            return Err(e);
        }
    }
    Ok(())
}
