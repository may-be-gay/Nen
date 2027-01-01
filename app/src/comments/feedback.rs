use super::{Error, client};
use crate::app::{accounts, chrome, dialogs, panels};
use crate::diagnostics::Log;
use eframe::egui::{self, RichText, Ui};
use std::{sync::mpsc, thread, time::Duration};

#[derive(Default)]
pub(in crate::app) struct Feedback {
    tab: usize,
    body: String,
    logs: Option<String>,
    device: Option<String>,
    nonce: Option<String>,
    pending: Option<mpsc::Receiver<Result<(), Error>>>,
    status: &'static str,
    revision: u64,
}

impl Feedback {
    fn changed(&mut self) {
        self.nonce = None;
        self.status = "";
    }

    fn send(&mut self, ui: &Ui) {
        if self.pending.is_some() || self.body.trim().is_empty() {
            return;
        }
        // Reuse the receipt only for retries of this exact submission.
        let Some(nonce) = self.nonce.clone().or_else(|| client::nonce().ok()) else {
            self.status = "Could not send. Try again.";
            return;
        };
        self.nonce = Some(nonce.clone());
        let kind = if self.tab == 0 { "bug" } else { "feedback" };
        let body = self.body.trim().to_owned();
        let (device, logs) = (self.device.clone(), self.logs.clone());
        let ctx = ui.ctx().clone();
        let (tx, rx) = mpsc::channel();
        self.status = "";
        self.pending = Some(rx);
        let _ = thread::Builder::new().spawn(move || {
            let result = client::feedback(kind, &body, &nonce, device.as_deref(), logs.as_deref());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self, ui: &Ui) {
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Unavailable),
        };
        self.pending = None;
        self.status = match result {
            Ok(()) => {
                self.body.clear();
                self.revision += 1;
                self.logs = None;
                self.device = None;
                self.nonce = None;
                if self.tab == 0 {
                    "Report sent"
                } else {
                    "Feedback sent"
                }
            }
            Err(Error::Rate) => "Too many submissions. Try again later.",
            Err(Error::Invalid) => "Check your message and try again.",
            Err(_) => "Could not send. Try again.",
        };
    }

    pub(in crate::app) fn show(&mut self, ui: &mut Ui, log: &Log, compact: bool) {
        self.poll(ui);
        let busy = self.pending.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            ui.set_width(ui.available_width());
            if panels::tabs(ui, &mut self.tab, &["Report a bug", "Send feedback"]) {
                self.changed();
                self.device = None;
                self.logs = None;
            }
            let placeholder = if self.tab == 0 {
                "What happened? Include the steps to repeat it."
            } else {
                "What would you like to see in Nen?"
            };
            let rows = if compact { 3 } else { 4 };
            let response = chrome::vertical_scroll()
                .id_salt(("feedback body", self.revision))
                .auto_shrink([false, true])
                .max_height(if compact { 78. } else { 90. })
                .show(ui, |ui| {
                    ui.add(chrome::input(
                        egui::TextEdit::multiline(&mut self.body)
                            .id_salt(("feedback message", self.revision))
                            .hint_text(RichText::new(placeholder).weak())
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .char_limit(3000)
                            .margin(egui::Margin::symmetric(10, 8)),
                    ))
                })
                .inner;
            if response.changed() {
                self.changed();
            }

            // Freeze both attachments when selected. Send exactly the preview.
            ui.spacing_mut().interact_size.y = 36.;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.;
                let mut logs = self.logs.is_some();
                if ui
                    .add_enabled_ui(log.enabled(), |ui| {
                        dialogs::switch(ui, "Include logs", &mut logs)
                    })
                    .inner
                {
                    self.changed();
                    self.logs = if logs { log.preview() } else { None };
                    if logs && self.logs.is_none() {
                        self.status = "No logs available.";
                    }
                }
                let mut device = self.device.is_some();
                if dialogs::switch(ui, "Device information", &mut device) {
                    self.changed();
                    self.device = device.then(|| device_info(ui.ctx()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !self.body.trim().is_empty(),
                            accounts::account_button(ui, "Send", true),
                        )
                        .clicked()
                    {
                        self.send(ui);
                    }
                });
            });
        });
        if self.pending.is_some() {
            ui.spinner();
        } else if !self.status.is_empty() {
            panels::caption(ui, self.status);
        } else if self.body.chars().count() >= 2700 {
            panels::caption(ui, format!("{} / 3000", self.body.chars().count()));
        }
        if self.device.is_some() || self.logs.is_some() {
            ui.separator();
            if let Some(device) = &self.device {
                panels::caption(ui, device);
            }
            if let Some(logs) = &self.logs {
                chrome::vertical_scroll()
                    .id_salt(("feedback logs", self.revision))
                    .auto_shrink([false, true])
                    .max_height(if compact { 58. } else { 78. })
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(logs).weak().size(11.5))
                                .wrap()
                                .selectable(true),
                        );
                    });
            }
        }
    }
}

// No hostname, account, IDs, network details, paths or environment variables.
fn device_info(ctx: &egui::Context) -> String {
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW},
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let mut fields = Vec::new();
    // Both calls write to initialized structures with the required size fields.
    if unsafe { RtlGetVersion(&mut version) } == 0 {
        fields.push(format!("Windows build {}", version.dwBuildNumber));
    }
    fields.push(std::env::consts::ARCH.into());
    if let Ok(n) = thread::available_parallelism() {
        fields.push(format!("{n} threads"));
    }
    if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
        fields.push(format!(
            "{:.1} GiB RAM",
            memory.ullTotalPhys as f64 / 1073741824.
        ));
    }
    fields.push(format!("{:.0}% UI scale", ctx.pixels_per_point() * 100.));
    fields.join(" · ")
}
