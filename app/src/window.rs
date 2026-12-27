use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::HiDpi::GetDpiForWindow,
    UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNORMAL, SetWindowPlacement,
        WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    },
};

// GetWindowPlacement and SetWindowPlacement both use workspace coordinates.
// Keep the outer rectangle in physical pixels, independent of the app zoom.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Placement {
    bounds: [i32; 4],
    pub maximized: bool,
}

fn native(hwnd: isize) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // The app owns the main HWND on this thread until on_exit returns.
    (unsafe { GetWindowPlacement(hwnd as _, &mut placement) } != 0).then_some(placement)
}

impl Placement {
    // Electron saved the outer size in logical pixels, without a position.
    pub fn from_legacy(hwnd: isize, size: [f32; 2], maximized: bool) -> Option<Self> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // Use the display of the newly created window before its first paint.
        let monitor = unsafe { MonitorFromWindow(hwnd as _, MONITOR_DEFAULTTONEAREST) };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd as _) };
        Some(Self::centered(size, maximized, dpi, &info))
    }

    fn centered(size: [f32; 2], maximized: bool, dpi: u32, info: &MONITORINFO) -> Self {
        let work = info.rcWork;
        let scale = dpi.max(96) as f32 / 96.;
        let width = work.right - work.left;
        let height = work.bottom - work.top;
        let w = width.min((size[0] * scale).round() as i32);
        let h = height.min((size[1] * scale).round() as i32);
        // WINDOWPLACEMENT uses workspace coordinates, excluding the taskbar offset.
        let left = info.rcMonitor.left + (width - w) / 2;
        let top = info.rcMonitor.top + (height - h) / 2;
        Self {
            bounds: [left, top, left + w, top + h],
            maximized,
        }
    }

    pub fn capture(hwnd: isize) -> Option<Self> {
        let placement = native(hwnd)?;
        let r = placement.rcNormalPosition;
        let show = placement.showCmd as i32;
        Some(Self {
            bounds: [r.left, r.top, r.right, r.bottom],
            maximized: show == SW_SHOWMAXIMIZED
                || (show == SW_SHOWMINIMIZED && placement.flags & WPF_RESTORETOMAXIMIZED != 0),
        })
    }

    pub fn load(root: &Path) -> Option<Self> {
        let saved: Self = serde_json::from_slice(&fs::read(root.join("window.json")).ok()?).ok()?;
        let [left, top, right, bottom] = saved.bounds;
        let width = right.checked_sub(left)?;
        let height = bottom.checked_sub(top)?;
        ((720..=65536).contains(&width) && (480..=65536).contains(&height)).then_some(saved)
    }

    pub fn save(self, root: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(file.as_file_mut(), &self)?;
        file.persist(root.join("window.json"))?;
        Ok(())
    }

    pub fn apply(self, hwnd: isize, startup: bool) {
        let Some(mut placement) = native(hwnd) else {
            return;
        };
        let [left, top, right, bottom] = self.bounds;
        placement.rcNormalPosition = RECT {
            left,
            top,
            right,
            bottom,
        };
        // On startup eframe shows the window after painting the first frame.
        if !startup {
            placement.showCmd = if self.maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            } as u32;
        }
        // Windows adjusts the position if the previous monitor is gone.
        unsafe { SetWindowPlacement(hwnd as _, &placement) };
    }
}

#[test]
fn migrated_window_keeps_outer_size_and_fits_the_work_area() {
    let mut info = MONITORINFO::default();
    info.rcWork.right = 1024;
    info.rcWork.bottom = 728;
    let p = Placement::centered([941., 665.], false, 96, &info);
    assert_eq!(p.bounds, [41, 31, 982, 696]);
    info.rcMonitor.left = -1920;
    info.rcWork.left = -1920;
    info.rcWork.right = 0;
    info.rcWork.top = 40;
    info.rcWork.bottom = 1080;
    let p = Placement::centered([880., 980.], true, 144, &info);
    assert_eq!(p.bounds, [-1620, 0, -300, 1040]);
    assert!(p.maximized);
}

#[test]
fn placement_round_trip_and_invalid_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(Placement::load(root).is_none());
    for maximized in [false, true] {
        let placement = Placement {
            bounds: [-1430, 57, -300, 840],
            maximized,
        };
        placement.save(root).unwrap();
        assert_eq!(Placement::load(root), Some(placement));
    }
    for data in [
        "{",
        r#"{"bounds":[0,0,0,0],"maximized":true}"#,
        r#"{"bounds":[-2147483648,0,2147483647,700],"maximized":false}"#,
    ] {
        fs::write(root.join("window.json"), data).unwrap();
        assert!(Placement::load(root).is_none());
    }
}
