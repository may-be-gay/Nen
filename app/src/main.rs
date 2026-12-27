#![windows_subsystem = "windows"]
mod app;
mod backup;
mod catalog;
mod edits;
mod episodes;
mod library;
#[cfg(test)]
mod live_tests;
mod migration;
mod network;
mod options;
mod playback;
mod social;
mod stream_cache;
mod tray;
mod video_host;
mod window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{fs, io, path::PathBuf};

fn run_window(
    name: &str,
    mut options: eframe::NativeOptions,
    create: eframe::AppCreator<'_>,
) -> eframe::Result {
    // A basic Windows display driver can expose only OpenGL 1.1. Retry with
    // Direct3D only if graphics setup failed before Nen created the app.
    options.renderer = eframe::Renderer::Glow;
    let mut fallback = options.clone();
    let mut pending = Some(create);
    let result = eframe::run_native(
        name,
        options,
        Box::new(|cc| pending.take().expect("create Nen once")(cc)),
    );
    if let Err(
        eframe::Error::OpenGL(_) | eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..),
    ) = &result
        && let Some(create) = pending
    {
        fallback.renderer = eframe::Renderer::Wgpu;
        return eframe::run_native(name, fallback, create);
    }
    result
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let installed = std::env::current_exe()?
        .with_file_name("installed.txt")
        .is_file();
    let mut window = migration::Window::default();
    let mut previous = None;
    let root = if let Some(p) = std::env::var_os("NEN_RUST_DATA") {
        PathBuf::from(p)
    } else {
        let local = PathBuf::from(
            std::env::var_os("LOCALAPPDATA").ok_or("Missing local application data directory")?,
        );
        if installed {
            let root = local.join("Nen").join("Desktop");
            let old = PathBuf::from(
                std::env::var_os("APPDATA").ok_or("Missing roaming application data directory")?,
            )
            .join("Nen");
            window = migration::first_launch(&old, &root).map_err(|e| {
                format!(
                    "Could not import the previous Nen library. Original files are unchanged. {e}"
                )
            })?;
            previous = Some((old, local.join("Nen Rust Test")));
            root
        } else {
            local.join("Nen Rust Test")
        }
    };
    fs::create_dir_all(&root)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("library.lock"))?;
    if lock.try_lock().is_err() {
        if tray::restore_hidden(&root) {
            return Ok(());
        }
        return Err("The Nen library is open in another window.".into());
    }
    let profiles = library::Profiles::read(&root)?;
    let lib = match library::Library::read(&library::Profiles::path(&root, profiles.active)) {
        Ok(v) => v,
        Err(e)
            if profiles.active == 0
                && e.kind() == io::ErrorKind::NotFound
                && !root.join("profiles.json").try_exists()? =>
        {
            Default::default()
        }
        Err(e) => return Err(e.into()),
    };
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/nen.png"))?;
    let saved = window::Placement::load(&root);
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(window.size.unwrap_or([1320., 900.]))
            .with_maximized(saved.map_or(window.maximized, |p| p.maximized))
            .with_min_inner_size([720., 480.])
            .with_icon(icon),
        ..Default::default()
    };
    run_window(
        if installed { "Nen" } else { "Nen · Rust test" },
        opts,
        Box::new(move |cc| {
            let RawWindowHandle::Win32(handle) = cc.window_handle()?.as_raw() else {
                return Err("Windows is required".into());
            };
            let hwnd = handle.hwnd.get();
            if let Some(placement) = saved
                .or_else(|| window::Placement::from_legacy(hwnd, window.size?, window.maximized))
            {
                placement.apply(hwnd, true);
            }
            // Install the saved policy before any catalog, sync or player jobs start.
            network::initialize(&cc.egui_ctx, profiles.network.clone());
            Ok(Box::new(app::App::new(
                &cc.egui_ctx,
                root,
                previous,
                lock,
                lib,
                profiles,
                hwnd,
            )))
        }),
    )?;
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        rfd::MessageDialog::new()
            .set_title("Nen could not start")
            .set_description(e.to_string())
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}
