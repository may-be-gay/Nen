//! Windows notification icon. Keep the existing window and its event loop.
use eframe::egui;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::{cell::Cell, ptr::null, rc::Rc};
use windows_sys::Win32::{
    Foundation::{HWND, WAIT_OBJECT_0},
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, COLOR_MENUTEXT, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetSysColor, HBITMAP,
    },
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
    },
    UI::{Shell::*, WindowsAndMessaging::*},
};
use windows_sys::core::w;

const CALLBACK: u32 = WM_APP + 0x4e4;
const ID: u32 = 1;
const KEY_SELECT: u32 = NIN_SELECT | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Downloads,
    Quit,
    Failed,
}

#[derive(Clone, Copy)]
enum Event {
    Show,
    Menu(i32, i32),
}

struct Signals {
    ctx: egui::Context,
    taskbar_created: u32,
    restart: Cell<bool>,
    pending: Cell<Option<Event>>,
}

pub struct Tray {
    icon: NOTIFYICONDATAW,
    signals: Rc<Signals>,
    reopen: Option<OwnedHandle>,
    failed: bool,
}

// Only the hidden instance for this library listens for a second launch.
fn event_name(root: &Path) -> Vec<u16> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    root.canonicalize()
        .as_deref()
        .unwrap_or(root)
        .hash(&mut hash);
    format!("Local\\Nen.Restore.{:016x}\0", hash.finish())
        .encode_utf16()
        .collect()
}

pub fn restore_hidden(root: &Path) -> bool {
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name(root).as_ptr()) };
    if event.is_null() {
        return false;
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    unsafe { SetEvent(event.as_raw_handle()) != 0 }
}

fn tooltip(text: &str) -> [u16; 128] {
    // Leave room for the terminator. Do not split a UTF-16 surrogate pair.
    let mut tip = [0; 128];
    let mut used = 0;
    for ch in text.chars() {
        if ch == '\0' || used + ch.len_utf16() >= tip.len() {
            break;
        }
        used += ch.encode_utf16(&mut tip[used..]).len();
    }
    tip
}

// Use the existing tray icon and keep show titles off the desktop.
pub(crate) fn episode_alert(hwnd: isize) {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd as HWND,
        uID: ID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME | NIIF_INFO,
        ..Default::default()
    };
    for (dst, ch) in icon.szInfoTitle.iter_mut().zip("Nen".encode_utf16()) {
        *dst = ch;
    }
    for (dst, ch) in icon
        .szInfo
        .iter_mut()
        .zip("A series you follow has a new release. See Lists > This week.".encode_utf16())
    {
        *dst = ch;
    }
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) };
}

impl Tray {
    pub fn new(hwnd: isize, ctx: &egui::Context, text: &str, root: &Path) -> Result<Self, String> {
        let hwnd = hwnd as HWND;
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if hwnd.is_null() || taskbar_created == 0 {
            return Err("Could not connect to the Windows taskbar.".into());
        }
        // Winit owns these icons. The fallback is a shared system icon.
        let icon = [ICON_SMALL2, ICON_SMALL, ICON_BIG]
            .into_iter()
            .map(|size| unsafe { SendMessageW(hwnd, WM_GETICON, size as usize, 0) as HICON })
            .find(|i| !i.is_null())
            .unwrap_or_else(|| unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) });
        let signals = Rc::new(Signals {
            ctx: ctx.clone(),
            taskbar_created,
            restart: Cell::new(false),
            pending: Cell::new(None),
        });
        // The subclass owns one reference until removal, even if Windows
        // destroys the HWND before the app drops Tray.
        let id = Rc::into_raw(signals.clone()) as usize;
        if unsafe { SetWindowSubclass(hwnd, Some(callback), id, 0) } == 0 {
            unsafe { drop(Rc::from_raw(id as *const Signals)) };
            return Err("Could not attach the tray controls.".into());
        }
        let event = unsafe { CreateEventW(null(), 0, 0, event_name(root).as_ptr()) };
        let tray = Self {
            reopen: (!event.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(event) }),
            icon: NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: ID,
                uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP,
                hIcon: icon,
                szTip: tooltip(text),
                uCallbackMessage: CALLBACK,
                Anonymous: NOTIFYICONDATAW_0 {
                    uVersion: NOTIFYICON_VERSION_4,
                },
                ..Default::default()
            },
            signals,
            failed: false,
        };
        // RedrawWindow(RDW_INTERNALPAINT) does not wake a hidden HWND.
        // A native timer dispatches a bounded number of background ticks.
        if !tray.add() || unsafe { SetTimer(hwnd, id, 400, None) } == 0 {
            return Err("Could not create the Nen tray icon.".into());
        }
        Ok(tray)
    }

    fn add(&self) -> bool {
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.icon) != 0
                && Shell_NotifyIconW(NIM_SETVERSION, &self.icon) != 0
        }
    }

    pub fn update(&mut self, text: &str) {
        let tip = tooltip(text);
        if self.icon.szTip != tip {
            self.icon.szTip = tip;
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.icon) } == 0 && !self.add() {
                self.failed = true;
                self.signals.ctx.request_repaint();
            }
        }
    }

    pub fn poll(&mut self) -> Option<Action> {
        // Explorer also sends TaskbarCreated on a DPI change. Try updating
        // the icon before adding a new one. Never leave Nen inaccessible.
        if self.failed
            || self.signals.restart.take()
                && unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.icon) } == 0
                && !self.add()
        {
            return Some(Action::Failed);
        }
        if self
            .reopen
            .as_ref()
            .is_some_and(|e| unsafe { WaitForSingleObject(e.as_raw_handle(), 0) == WAIT_OBJECT_0 })
        {
            return Some(Action::Show);
        }
        match self.signals.pending.take()? {
            Event::Show => Some(Action::Show),
            Event::Menu(x, y) => self.menu(x, y),
        }
    }

    fn menu(&self, x: i32, y: i32) -> Option<Action> {
        let hwnd = self.icon.hWnd;
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return Some(Action::Show);
        }
        unsafe {
            AppendMenuW(menu, MF_GRAYED, 0, self.icon.szTip.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 1, w!("Open Nen"));
            AppendMenuW(menu, MF_STRING, 2, w!("Downloads"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 3, w!("Quit Nen"));
            let icons = menu_icons(menu);
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                x,
                y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            drop(icons);
            PostMessageW(hwnd, WM_NULL, 0, 0);
            match command {
                1 => Some(Action::Show),
                2 => Some(Action::Downloads),
                3 => Some(Action::Quit),
                _ => {
                    Shell_NotifyIconW(NIM_SETFOCUS, &self.icon);
                    None
                }
            }
        }
    }
}

// Windows borrows these bitmaps for the lifetime of the native popup.
struct MenuIcons([HBITMAP; 3]);

impl Drop for MenuIcons {
    fn drop(&mut self) {
        for bitmap in self.0 {
            if !bitmap.is_null() {
                unsafe { DeleteObject(bitmap) };
            }
        }
    }
}

fn menu_icons(menu: HMENU) -> MenuIcons {
    use std::ptr::null_mut;
    // Match the home, download and close symbols to the system menu text
    // and icon size. Keep the text commands usable if a bitmap cannot load.
    const PATHS: [&[[i8; 4]]; 3] = [
        &[
            [-7, 0, 0, -7],
            [0, -7, 7, 0],
            [-5, -2, -5, 6],
            [-5, 6, 5, 6],
            [5, 6, 5, -2],
        ],
        &[
            [0, -7, 0, 2],
            [-4, -2, 0, 2],
            [0, 2, 4, -2],
            [-6, 2, -6, 6],
            [-6, 6, 6, 6],
            [6, 6, 6, 2],
        ],
        &[[-5, -5, 5, 5], [-5, 5, 5, -5]],
    ];
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(12, 64);
    let [r, g, b, _] = unsafe { GetSysColor(COLOR_MENUTEXT) }.to_le_bytes();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    MenuIcons(std::array::from_fn(|index| {
        let mut bits = null_mut();
        let bitmap = unsafe {
            CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0)
        };
        if bitmap.is_null() || bits.is_null() {
            return bitmap;
        }
        // Top-down, premultiplied BGRA. A 32-bit row has no padding.
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), (size * size) as usize)
        };
        let scale = size as f32 / 16.;
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let x = i as i32 % size;
            let y = i as i32 / size;
            let pt = egui::vec2(x as f32 + 0.5, y as f32 + 0.5) / scale - egui::Vec2::splat(8.);
            let distance = PATHS[index]
                .iter()
                .map(|&[x, y, end_x, end_y]| {
                    let v = pt - egui::vec2(x as f32, y as f32);
                    let segment = egui::vec2((end_x - x) as f32, (end_y - y) as f32);
                    let t = (v.dot(segment) / segment.length_sq()).clamp(0., 1.);
                    (v - segment * t).length()
                })
                .fold(f32::INFINITY, f32::min);
            let coverage = (0.5 + scale * (0.7 - distance)).clamp(0., 1.);
            *pixel = [b, g, r, 255].map(|v| (v as f32 * coverage).round() as u8);
        }
        let item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: bitmap,
            ..Default::default()
        };
        unsafe { SetMenuItemInfoW(menu, index as u32 + 1, 0, &item) };
        bitmap
    }))
}

// Only a successful removal consumes the subclass reference. The app
// and Windows can reach this path in either order on the UI thread.
fn detach(hwnd: HWND, id: usize) {
    if unsafe { RemoveWindowSubclass(hwnd, Some(callback), id) } != 0 {
        unsafe { drop(Rc::from_raw(id as *const Signals)) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe { KillTimer(self.icon.hWnd, Rc::as_ptr(&self.signals) as usize) };
        detach(self.icon.hWnd, Rc::as_ptr(&self.signals) as usize);
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.icon) };
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    _: usize,
) -> isize {
    // The callback only queues input. Opening menus or closing the app
    // here would reenter the window procedure while using its state.
    let signals = unsafe { &*(id as *const Signals) };
    if msg == WM_TIMER && wp == id {
        unsafe { PostMessageW(hwnd, WM_PAINT, 0, 0) };
        return 0;
    }
    if msg == CALLBACK && (lp as u32 >> 16) == ID {
        let event = match lp as u32 & 0xffff {
            NIN_SELECT | KEY_SELECT | NIN_BALLOONUSERCLICK => Event::Show,
            WM_CONTEXTMENU => Event::Menu(wp as i16 as i32, (wp >> 16) as i16 as i32),
            _ => return 0,
        };
        signals.pending.set(Some(event));
        unsafe { PostMessageW(hwnd, WM_PAINT, 0, 0) };
        return 0;
    }
    if msg == signals.taskbar_created {
        signals.restart.set(true);
        unsafe { PostMessageW(hwnd, WM_PAINT, 0, 0) };
    } else if msg == WM_NCDESTROY {
        detach(hwnd, id);
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

#[test]
fn tray_commands_have_native_icons() {
    unsafe {
        let menu = CreatePopupMenu();
        assert!(!menu.is_null());
        for id in 1..=3 {
            assert_ne!(AppendMenuW(menu, MF_STRING, id, w!("Nen")), 0);
        }
        let icons = menu_icons(menu);
        for (i, expected) in icons.0.iter().enumerate() {
            let mut item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                ..Default::default()
            };
            assert_ne!(GetMenuItemInfoW(menu, i as u32 + 1, 0, &mut item), 0);
            assert!(!item.hbmpItem.is_null());
            assert_eq!(&item.hbmpItem, expected);
        }
        DestroyMenu(menu);
    }
}

#[test]
fn tray_tip_fits_windows_and_preserves_unicode() {
    let full = format!("{}𐐀", "x".repeat(125));
    let tip = tooltip(&format!("{full}abc"));
    assert_eq!(tip[127], 0);
    assert_eq!(String::from_utf16(&tip[..127]).unwrap(), full);
    assert_eq!(tooltip(&format!("{}𐐀", "x".repeat(126)))[126], 0);
    assert_eq!(tooltip("Nen\0xyz"), tooltip("Nen"));
}

#[test]
#[ignore = "temporarily adds a Nen icon to the Windows notification area"]
fn tray_handles_hidden_window_and_explorer_restart() {
    use std::ptr::null_mut;
    let ctx = egui::Context::default();
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!hwnd.is_null());
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut tray = Tray::new(hwnd as isize, &ctx, "Nen", root.path()).unwrap();
    assert!(!restore_hidden(other.path()));
    assert!(restore_hidden(root.path()));
    assert_eq!(tray.poll(), Some(Action::Show));
    assert_eq!(tray.poll(), None);
    tray.update("Nen · Downloading 20%");
    assert_eq!(tray.icon.szTip, tooltip("Nen · Downloading 20%"));
    // Remove only the test icon. Simulate the broadcast on this HWND alone.
    unsafe {
        assert_ne!(Shell_NotifyIconW(NIM_DELETE, &tray.icon), 0);
        SendMessageW(hwnd, tray.signals.taskbar_created, 0, 0);
    }
    assert_eq!(tray.poll(), None);
    for msg in [NIN_SELECT, KEY_SELECT, NIN_BALLOONUSERCLICK] {
        unsafe { SendMessageW(hwnd, CALLBACK, 0, (ID << 16 | msg) as isize) };
        assert_eq!(tray.poll(), Some(Action::Show));
        assert_eq!(tray.poll(), None);
    }
    assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
    let icon = tray.icon;
    drop(tray);
    assert!(!restore_hidden(root.path()));
    assert_eq!(unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) }, 0);
    let tray = Tray::new(hwnd as isize, &ctx, "Nen", root.path()).unwrap();
    unsafe { DestroyWindow(hwnd) };
    assert_eq!(Rc::strong_count(&tray.signals), 1);
}
