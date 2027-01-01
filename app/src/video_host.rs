// Keep mpv in the main window so application capture includes the video.
// A disabled container routes input to Nen even when mpv replaces its child.
use serde_json::{Value, json};
use std::{cell::Cell, ptr::null_mut, sync::mpsc::Sender};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        Input::KeyboardAndMouse::{
            ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

struct VideoInput {
    ready: Cell<bool>,
    bounds: Cell<RECT>,
    keyboard: Cell<bool>,
    typing: Cell<bool>,
    high_surrogate: Cell<Option<u16>>,
    episode_menu: Cell<bool>,
    middle_scroll: Cell<bool>,
    boosting: Cell<bool>,
    commands: Sender<Value>,
    keys: std::collections::BTreeMap<u16, &'static str>,
}
impl VideoInput {
    fn cancel_scroll(&self) {
        if self.middle_scroll.replace(false) {
            let _ = self
                .commands
                .send(json!(["script-message", "nen-pointer", "cancel-scroll"]));
        }
    }

    fn character(&self, unit: u16) -> Option<char> {
        let lead = self.high_surrogate.take();
        match unit {
            0xd800..=0xdbff => {
                self.high_surrogate.set(Some(unit));
                None
            }
            0xdc00..=0xdfff => char::decode_utf16([lead?, unit]).next()?.ok(),
            _ => char::from_u32(u32::from(unit)),
        }
    }
    fn release_boost(&self) {
        if self.boosting.replace(false) {
            let _ = self
                .commands
                .send(json!(["script-message", "nen-key", "boost-end"]));
        }
    }
}
pub struct VideoHost {
    container: HWND,
    parent: HWND,
    input: Box<VideoInput>,
}

unsafe extern "system" fn video_input(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    data: usize,
) -> isize {
    let input = unsafe { &*(data as *const VideoInput) };
    const WM_MOUSELEAVE: u32 = 0x02A3;
    if matches!(msg, WM_MOUSELEAVE | WM_CANCELMODE | WM_KILLFOCUS)
        || (msg == WM_ACTIVATEAPP && wp == 0)
    {
        input.cancel_scroll();
    }
    if msg == WM_KILLFOCUS {
        input.high_surrogate.set(None);
    }
    if input.boosting.get()
        && (matches!(msg, WM_KILLFOCUS | WM_CANCELMODE | WM_NCDESTROY)
            || (msg == WM_ACTIVATEAPP && wp == 0)
            || (matches!(msg, WM_KEYUP | WM_SYSKEYUP)
                && input.keys.get(&(wp as u16)) == Some(&"boost")))
    {
        input.release_boost();
    }
    if msg == WM_NCDESTROY {
        unsafe {
            RemoveWindowSubclass(hwnd, Some(video_input), id);
        }
    } else if input.ready.get() {
        let command = match msg {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP => {
                let r = input.bounds.get();
                let x = (lp as i16 as i32 - r.left) as f64 / (r.right - r.left) as f64;
                let y = ((lp >> 16) as i16 as i32 - r.top) as f64 / (r.bottom - r.top) as f64;
                if !((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
                    && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture() }
                        != hwnd
                {
                    input.cancel_scroll();
                    return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                }
                let phase = match msg {
                    WM_MBUTTONDOWN | WM_MBUTTONDBLCLK if input.episode_menu.get() => {
                        // The embedded player consumes movement before the window library
                        // sees it. Ask Windows to notify us when the pointer leaves.
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe { TrackMouseEvent(&mut track) };
                        input.middle_scroll.set(true);
                        "middle-down"
                    }
                    WM_MBUTTONUP if input.middle_scroll.get() => "middle-up",
                    WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP => {
                        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                    }
                    WM_LBUTTONDOWN => {
                        unsafe {
                            SetFocus(hwnd);
                            SetCapture(hwnd);
                        }
                        "down"
                    }
                    WM_LBUTTONUP => {
                        unsafe {
                            ReleaseCapture();
                        }
                        "up"
                    }
                    WM_RBUTTONDOWN => "context",
                    WM_LBUTTONDBLCLK => "double",
                    _ => "move",
                };
                Some(json!([
                    "script-message",
                    "nen-pointer",
                    phase,
                    x.to_string(),
                    y.to_string()
                ]))
            }
            // TranslateMessage supplies layout-aware UTF-16, including committed
            // IME characters. Virtual keys still drive navigation and deletion.
            WM_CHAR | WM_UNICHAR if input.keyboard.get() && input.typing.get() => {
                if msg == WM_UNICHAR && wp == 0xffff {
                    return 1;
                }
                let ch = if msg == WM_CHAR {
                    input.character(wp as u16)
                } else {
                    char::from_u32(wp as u32)
                };
                let Some(ch) = ch.filter(|ch| !ch.is_control()) else {
                    return 0;
                };
                Some(json!(["script-message", "nen-type", ch.to_string()]))
            }
            WM_KEYDOWN if input.keyboard.get() => {
                // Leave app shortcuts and Windows key combinations with the parent.
                let shift = unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0
                };
                if (shift && !matches!(wp, 0x09 | 0x79))
                    || [0x11, 0x12, 0x5b, 0x5c].into_iter().any(|key| unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(key) < 0
                    })
                {
                    return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                }
                let raw = match wp {
                    0x08 => "backspace",
                    0x09 if shift => "backtab",
                    0x09 => "tab",
                    0x79 if shift => "context",
                    0x5d => "context",
                    0x21 => "pageup",
                    0x22 => "pagedown",
                    0x0d => "enter",
                    0x20 => "pause",
                    0x41..=0x5a => &"abcdefghijklmnopqrstuvwxyz"[(wp - 65)..=(wp - 65)],
                    0x23 => "end",
                    0x24 => "home",
                    0x25 => "left",
                    0x26 => "up",
                    0x27 => "right",
                    0x28 => "down",
                    0x2e => "delete",
                    0x30..=0x39 | 0x60..=0x69 => &"0123456789"[(wp & 15)..=(wp & 15)],
                    0x6d | 0xbd => "-",
                    0x6e | 0xbc | 0xbe => ".",
                    _ => "",
                };
                let key = if shift {
                    raw
                } else {
                    input.keys.get(&(wp as u16)).copied().unwrap_or(match wp {
                        0x20 | 0x25..=0x28 => "unbound",
                        _ => raw,
                    })
                };
                if key.is_empty() {
                    return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                }
                if !matches!(
                    key,
                    "left" | "right" | "up" | "down" | "backspace" | "delete"
                ) && lp & (1 << 30) != 0
                {
                    return 0;
                }
                if key == "boost" {
                    input.boosting.set(true);
                }
                Some(json!(["script-message", "nen-key", key, raw]))
            }
            WM_MOUSEWHEEL if input.episode_menu.get() => {
                // Wheel messages use screen coordinates. Keep scrolling outside
                // the video available to the room sidebar.
                let mut point = windows_sys::Win32::Foundation::POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                let r = input.bounds.get();
                if unsafe { windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point) }
                    == 0
                    || !(r.left..r.right).contains(&point.x)
                    || !(r.top..r.bottom).contains(&point.y)
                {
                    return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                }
                let direction = if (wp >> 16) as i16 > 0 {
                    "wheel-up"
                } else {
                    "wheel-down"
                };
                Some(json!(["script-message", "nen-key", direction]))
            }
            _ => None,
        };
        if let Some(c) = command {
            let _ = input.commands.send(c);
            return 0;
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
impl VideoHost {
    pub fn text_mode(&self, enabled: bool) {
        self.input.typing.set(enabled);
        self.input.high_surrogate.set(None);
    }
    pub fn new(
        parent: isize,
        commands: Sender<Value>,
        settings: &crate::options::Options,
    ) -> Result<Self, String> {
        let parent = parent as HWND;
        let container = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                WS_CHILD | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | 4, // SS_BLACKRECT
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        if container.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let input = Box::new(VideoInput {
            ready: Cell::new(false),
            bounds: Cell::new(RECT::default()),
            keyboard: Cell::new(false),
            typing: Cell::new(false),
            high_surrogate: Cell::new(None),
            episode_menu: Cell::new(false),
            middle_scroll: Cell::new(false),
            boosting: Cell::new(false),
            commands,
            keys: settings.keymap(),
        });
        if unsafe {
            SetWindowSubclass(
                parent,
                Some(video_input),
                container as usize,
                &*input as *const _ as usize,
            ) == 0
        } {
            unsafe {
                DestroyWindow(container);
            }
            return Err("Could not attach player controls.".into());
        }
        Ok(Self {
            container,
            parent,
            input,
        })
    }
    pub fn id(&self) -> usize {
        self.container as usize
    }
    // Stop forwarding input immediately, even if the mouse is still down.
    pub fn suspend_input(&self) {
        self.input.cancel_scroll();
        self.input.release_boost();
        self.input.ready.set(false);
        self.input.keyboard.set(false);
        unsafe {
            if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.parent {
                ReleaseCapture();
            }
        }
    }
    pub fn hide(&self) {
        unsafe {
            ShowWindow(self.container, SW_HIDE);
        }
    }
    pub fn place(
        &self,
        rect: eframe::egui::Rect,
        scale: f32,
        ready: bool,
        keyboard: bool,
        episode_menu: bool,
    ) {
        if !keyboard || !ready {
            self.input.release_boost();
        }
        if !episode_menu || !ready {
            self.input.cancel_scroll();
        }
        self.input.episode_menu.set(episode_menu);
        self.input.keyboard.set(keyboard);
        let left = (rect.left() * scale).round() as i32;
        let top = (rect.top() * scale).round() as i32;
        let width = (rect.width() * scale).round().max(1.) as i32;
        let height = (rect.height() * scale).round().max(1.) as i32;
        let prev = self.input.bounds.replace(RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        });
        if self.input.ready.replace(ready) == ready
            && prev.left == left
            && prev.top == top
            && prev.right == left + width
            && prev.bottom == top + height
        {
            return;
        }
        let visibility = if ready {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        unsafe {
            SetWindowPos(
                self.container,
                null_mut(),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | visibility,
            );
        }
    }
}
impl Drop for VideoHost {
    fn drop(&mut self) {
        unsafe {
            RemoveWindowSubclass(self.parent, Some(video_input), self.container as usize);
            DestroyWindow(self.container);
        }
    }
}
