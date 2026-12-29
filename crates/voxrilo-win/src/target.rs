use crate::shell::Waker;
use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY,
        },
        Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
            IUIAutomationValuePattern, UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID,
            UIA_CalendarControlTypeId, UIA_CheckBoxControlTypeId, UIA_ClassNamePropertyId,
            UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
            UIA_EditControlTypeId, UIA_HeaderControlTypeId, UIA_HeaderItemControlTypeId,
            UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId, UIA_IsPasswordPropertyId,
            UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_MenuBarControlTypeId,
            UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_ProgressBarControlTypeId,
            UIA_RadioButtonControlTypeId, UIA_RuntimeIdPropertyId, UIA_ScrollBarControlTypeId,
            UIA_SliderControlTypeId, UIA_SplitButtonControlTypeId, UIA_StatusBarControlTypeId,
            UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TitleBarControlTypeId,
            UIA_ToolBarControlTypeId, UIA_TreeControlTypeId, UIA_TreeItemControlTypeId,
            UIA_ValueIsReadOnlyPropertyId, UIA_ValuePatternId,
        },
        WindowsAndMessaging::{
            GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
        },
    },
};
use windows::core::Result;

/// The window and control that had the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    window: isize,
    control: isize,
    process: u32,
}

impl Target {
    pub fn focused() -> Option<Self> {
        // SAFETY: plain queries; `info` has its size set as required.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_invalid() {
                return None;
            }
            let mut process = 0;
            let thread = GetWindowThreadProcessId(window, Some(&mut process));
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let control = match GetGUIThreadInfo(thread, &mut info) {
                Ok(()) => info.hwndFocus,
                Err(_) => HWND::default(),
            };
            Some(Self {
                window: window.0 as isize,
                control: control.0 as isize,
                process,
            })
        }
    }

    pub fn window(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    pub fn process(&self) -> u32 {
        self.process
    }

    /// Unlike `==`, true for another control of the window as well.
    pub fn shares_window(&self, other: &Self) -> bool {
        self.window == other.window
    }
}

/// Whether a process outranks ours. Windows silently ignores input sent to one,
/// and Voxrilo does not try to get around that.
pub fn is_elevated_above_us(process: u32) -> bool {
    // SAFETY: handles are checked and closed by `integrity`.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return true;
        };
        let theirs = integrity(handle);
        let _ = CloseHandle(handle);
        match (theirs, integrity(GetCurrentProcess())) {
            (Some(theirs), Some(ours)) => theirs > ours,
            // Access to its token is refused only to lower-ranked processes.
            _ => true,
        }
    }
}

unsafe fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    // Aligned for TOKEN_MANDATORY_LABEL, with room for its SID.
    let mut buffer = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the buffer outlives every pointer into it.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last))
    }
}

/// What UI Automation reports about the focused field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Identifies the element while it exists; empty if the app gives none.
    pub id: Vec<i32>,
    pub is_password: bool,
    /// False only if typed text would certainly vanish.
    pub takes_text: bool,
}

/// Asks UI Automation about the focused field on its own thread. The question
/// goes to the target app, which may answer slowly or never.
pub struct FieldWatcher {
    requests: Sender<u64>,
    replies: Receiver<(u64, Option<Field>)>,
}

impl FieldWatcher {
    /// `waker` is poked whenever a reply can be read.
    pub fn new(waker: Waker) -> std::io::Result<Self> {
        let (requests, incoming) = channel::<u64>();
        let (outgoing, replies) = channel();
        thread::Builder::new()
            .name("voxrilo-focus".into())
            .spawn(move || {
                // SAFETY: initializes COM for this thread, which lives as long as the process.
                let automation = unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    CoCreateInstance::<_, IUIAutomation2>(
                        &CUIAutomation8,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )
                };
                if let Ok(automation) = &automation {
                    // SAFETY: plain setters. A hung app must not block the next session.
                    unsafe {
                        let _ = automation.SetConnectionTimeout(1000);
                        let _ = automation.SetTransactionTimeout(1000);
                    }
                }
                // SAFETY: COM calls on the thread that created the object.
                let questions = automation.and_then(|a| unsafe { Ok((questions(&a)?, a)) });
                for ticket in incoming {
                    let field = questions.as_ref().ok().and_then(|(questions, a)| {
                        // SAFETY: as above.
                        unsafe {
                            let element = a.GetFocusedElementBuildCache(questions).ok()?;
                            describe(&element)
                        }
                    });
                    if outgoing.send((ticket, field)).is_err() {
                        return;
                    }
                    waker.wake();
                }
            })?;
        Ok(Self { requests, replies })
    }

    /// The reply carries the same ticket.
    pub fn ask(&self, ticket: u64) {
        // The thread ends only when `self` is dropped.
        let _ = self.requests.send(ticket);
    }

    pub fn reply(&self) -> Option<(u64, Option<Field>)> {
        self.replies.try_recv().ok()
    }
}

/// All that `describe` reads, so that the app is asked only once. Each question
/// may wait until the app has time.
unsafe fn questions(automation: &IUIAutomation2) -> Result<IUIAutomationCacheRequest> {
    // SAFETY: plain setters on a new object.
    unsafe {
        let questions = automation.CreateCacheRequest()?;
        for property in [
            UIA_IsPasswordPropertyId,
            UIA_RuntimeIdPropertyId,
            UIA_ClassNamePropertyId,
            UIA_ControlTypePropertyId,
            UIA_ValueIsReadOnlyPropertyId,
        ] {
            questions.AddProperty(property)?;
        }
        questions.AddPattern(UIA_ValuePatternId)?;
        Ok(questions)
    }
}

/// `element` comes with the answers to `questions`.
unsafe fn describe(element: &IUIAutomationElement) -> Option<Field> {
    // SAFETY: the array is owned by us and destroyed once.
    unsafe {
        let is_password = element.CachedIsPassword().ok()?.as_bool();
        let id = match element.GetRuntimeId() {
            Ok(array) => {
                let id = read_ints(array).unwrap_or_default();
                let _ = SafeArrayDestroy(array);
                id
            }
            Err(_) => Vec::new(),
        };
        Some(Field {
            id,
            is_password,
            takes_text: takes_text(element),
        })
    }
}

/// Apps that draw everything themselves describe their fields poorly, so
/// anything unknown counts as a text field.
unsafe fn takes_text(element: &IUIAutomationElement) -> bool {
    // SAFETY: plain queries.
    unsafe {
        let class = element.CachedClassName().unwrap_or_default().to_string();
        if ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&class.as_str()) {
            return false;
        }
        let Ok(kind) = element.CachedControlType() else {
            return true;
        };
        if NEVER_TEXT.contains(&kind) {
            return false;
        }
        // A web page is a document that cannot be edited.
        let may_be_fixed = [
            UIA_DocumentControlTypeId,
            UIA_EditControlTypeId,
            UIA_ComboBoxControlTypeId,
        ];
        !may_be_fixed.contains(&kind)
            || !element
                .GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|value| value.CachedIsReadOnly())
                .is_ok_and(|fixed| fixed.as_bool())
    }
}

/// Table cells are missing here, since spreadsheets take text in them.
const NEVER_TEXT: [UIA_CONTROLTYPE_ID; 24] = [
    UIA_ButtonControlTypeId,
    UIA_CalendarControlTypeId,
    UIA_CheckBoxControlTypeId,
    UIA_HeaderControlTypeId,
    UIA_HeaderItemControlTypeId,
    UIA_HyperlinkControlTypeId,
    UIA_ImageControlTypeId,
    UIA_ListControlTypeId,
    UIA_ListItemControlTypeId,
    UIA_MenuBarControlTypeId,
    UIA_MenuControlTypeId,
    UIA_MenuItemControlTypeId,
    UIA_ProgressBarControlTypeId,
    UIA_RadioButtonControlTypeId,
    UIA_ScrollBarControlTypeId,
    UIA_SliderControlTypeId,
    UIA_SplitButtonControlTypeId,
    UIA_StatusBarControlTypeId,
    UIA_TabControlTypeId,
    UIA_TabItemControlTypeId,
    UIA_TitleBarControlTypeId,
    UIA_ToolBarControlTypeId,
    UIA_TreeControlTypeId,
    UIA_TreeItemControlTypeId,
];

unsafe fn read_ints(array: *const SAFEARRAY) -> Option<Vec<i32>> {
    // SAFETY: indexes stay within the bounds the array reports.
    unsafe {
        let (first, last) = (
            SafeArrayGetLBound(array, 1).ok()?,
            SafeArrayGetUBound(array, 1).ok()?,
        );
        (first..=last)
            .map(|i| {
                let mut value = 0_i32;
                SafeArrayGetElement(array, &i, (&raw mut value).cast()).ok()?;
                Some(value)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_process_is_not_above_us() {
        assert!(!is_elevated_above_us(std::process::id()));
    }

    #[test]
    fn an_inaccessible_process_counts_as_elevated() {
        // The System process always has id 4 and refuses ordinary access.
        assert!(is_elevated_above_us(4));
    }
}
