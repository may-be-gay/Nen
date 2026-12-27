use super::*;
use crate::network::{
    self, Binding, Change,
    adapter::{self, Adapter},
};
use egui::{RichText, vec2};

#[derive(Default)]
pub(super) struct Settings {
    draft: Option<Binding>,
    devices: Vec<Adapter>,
    scan: Option<mpsc::Receiver<std::io::Result<Vec<Adapter>>>>,
    scan_failed: bool,
    due: Option<Instant>,
    change: Option<Change>,
    error: Option<String>,
    scroll: bool,
    offline: bool,
    route: Option<adapter::Route>,
    check: Option<mpsc::Receiver<bool>>,
    result: Option<bool>,
}

impl Settings {
    #[cfg(test)]
    pub(super) fn example_device(&mut self) {
        let mut nic = adapter::test_adapter();
        nic.name = "Example VPN".into();
        nic.addresses = vec![
            "192.0.2.7".parse().unwrap(),
            "2001:db8::10".parse().unwrap(),
        ];
        self.devices = vec![nic];
        self.due = Some(Instant::now() + Duration::from_secs(60));
        self.scan = None;
    }

    pub(super) fn open(&mut self, current: Option<Binding>) {
        if self.change.is_none() {
            self.draft = current;
            self.error = None;
        }
        self.scroll = false;
        self.due = None;
        self.reset_check();
    }

    fn reset_check(&mut self) {
        self.check = None;
        self.result = None;
    }

    fn test_connection(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.check {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                reply => {
                    self.result = Some(reply.unwrap_or(false));
                    self.check = None;
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            let test = egui::Button::new("Test connection").min_size(vec2(121., 33.));
            if ui.add_enabled(self.check.is_none(), test).clicked() {
                let (tx, rx) = mpsc::channel();
                self.check = Some(rx);
                self.result = None;
                let ctx = ui.ctx().clone();
                thread::spawn(move || {
                    // No account, user name or access token is needed.
                    let _ = tx.send(network::check_anilist());
                    ctx.request_repaint();
                });
            }
            match self.result {
                Some(true) => hint(ui, "Connected to AniList."),
                Some(false) => hint(ui, "Could not reach AniList on this interface."),
                None if self.check.is_some() => hint(ui, "Checking AniList…"),
                None => {}
            }
        });
    }

    fn poll_devices(&mut self, ctx: &Context) {
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(Ok(rows)) => {
                    self.devices = rows;
                    self.scan_failed = false;
                }
                _ => self.scan_failed = true,
            }
            self.scan = None;
            self.due = Some(Instant::now() + Duration::from_secs(5));
        }
        if let Some(delay) = self
            .due
            .and_then(|d| d.checked_duration_since(Instant::now()))
        {
            ctx.request_repaint_after(delay);
            return;
        }
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(adapter::enumerate());
            ctx.request_repaint();
        });
    }

    fn interface(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Network interface").font(chrome::bold(11.5)));
        let mut rows = vec![(None, "Any interface".to_owned())];
        let selected = self.draft.as_ref().map(|b| b.id.as_str());
        for nic in &self.devices {
            let label = if nic.route(None).is_some() {
                nic.name.clone()
            } else {
                format!("{} · Offline", nic.name)
            };
            rows.push((Some(nic.id.as_str()), label));
        }
        // A disconnected VPN can disappear entirely from the Windows list.
        // Keep it selected until the user explicitly applies another choice.
        if let Some(b) = &self.draft
            && !rows.iter().any(|(id, _)| *id == selected)
        {
            let label = if self.scan.is_some() {
                b.name.clone()
            } else {
                format!("{} · Unavailable", b.name)
            };
            rows.push((selected, label));
        }
        let current = rows.iter().find(|(id, _)| *id == selected).unwrap();
        if let Some(id) = chrome::select_value(
            ui,
            "Network interface",
            &current.1,
            chrome::bold(12.),
            36.,
            rows.iter().map(|(id, text)| (*id, text.as_str())),
            selected,
        ) && id != selected
        {
            self.draft = id
                .and_then(|id| self.devices.iter().find(|a| a.id == id))
                .map(|a| Binding {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    address: None,
                });
            self.error = None;
            self.reset_check();
        }
    }

    fn address(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("IP address").font(chrome::bold(11.5)));
        let mut rows = vec![(None, "All addresses".to_owned())];
        if let Some(b) = &self.draft {
            if let Some(a) = self.devices.iter().find(|a| a.id == b.id) {
                for &ip in &a.addresses {
                    rows.push((Some(ip), ip.to_string()));
                }
            }
            if let Some(pin) = b.address
                && !rows.iter().any(|(ip, _)| *ip == Some(pin))
            {
                rows.push((Some(pin), format!("{pin} · Unavailable")));
            }
        }
        let pin = self.draft.as_ref().and_then(|b| b.address);
        let current = rows.iter().find(|(ip, _)| *ip == pin).unwrap();
        ui.add_enabled_ui(self.draft.is_some() && rows.len() > 1, |ui| {
            if let Some(ip) = chrome::select_value(
                ui,
                "Network address",
                &current.1,
                chrome::bold(12.),
                36.,
                rows.iter().map(|(ip, text)| (*ip, text.as_str())),
                pin,
            ) && let Some(draft) = &mut self.draft
            {
                draft.address = ip;
                self.error = None;
                self.reset_check();
            }
        });
    }
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.).weak());
}

impl App {
    pub(super) fn network_settings(&mut self, ui: &mut Ui) {
        self.network.poll_devices(ui.ctx());
        let pending = self.network.change.is_some();
        let top = ui.cursor().min;
        if ui.available_width() >= 424. {
            ui.columns(2, |cols| {
                self.appearance(&mut cols[0]);
                cols[1].add_enabled_ui(!pending, |ui| self.network.interface(ui));
            });
        } else {
            self.appearance(ui);
            ui.add_space(5.);
            ui.add_enabled_ui(!pending, |ui| self.network.interface(ui));
        }
        let editor = &mut self.network;
        if std::mem::take(&mut editor.scroll) {
            ui.scroll_to_rect(
                egui::Rect::from_min_size(top, vec2(1., 1.)).expand(10.),
                Some(egui::Align::Min),
            );
        }
        let changed = editor.draft != self.profiles.network;
        if editor.scan_failed {
            hint(ui, "Could not read the network interfaces. Retrying…");
        }
        if editor.draft.is_none() && !changed && !pending && editor.error.is_none() {
            return;
        }
        ui.add_space(4.);
        if editor.draft.is_some() {
            ui.add_enabled_ui(!pending, |ui| editor.address(ui));
            ui.add_space(3.);
        }
        let in_room = self.together.connecting();
        let streaming =
            self.playing.is_some() || self.source_switch.is_some() || self.waiting.is_some();
        let retry = matches!(network::status(), Err(network::FAILED));
        let status = if pending {
            "Waiting for open connections to finish…"
        } else if changed && in_room {
            "Leave Watch together before switching networks."
        } else if changed && streaming {
            "Close the player before switching networks."
        } else if retry && !changed {
            "Network access is blocked. Select Retry to start the connection."
        } else if let Some(binding) = &editor.draft {
            if (!changed && network::status().is_err())
                || (changed && binding.find(&editor.devices).is_none() && editor.scan.is_none())
            {
                "Nen will wait for this network before it connects."
            } else {
                "All profiles use this interface. Downloads pause if it disconnects."
            }
        } else if changed {
            "Windows will choose the network for all profiles, including active downloads."
        } else {
            "Choose a VPN or another interface to use for all profiles."
        };
        hint(ui, status);
        if let Some(error) = &editor.error {
            ui.label(error);
        }
        if !changed && !pending && editor.draft.is_some() && network::status().is_ok() {
            editor.test_connection(ui);
        }
        if changed || pending || retry {
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                if !pending
                    && ui
                        .add_enabled(
                            !in_room && !streaming,
                            egui::Button::new(if !changed && retry { "Retry" } else { "Apply" })
                                .min_size(vec2(76., 33.)),
                        )
                        .clicked()
                {
                    match Change::start(ui.ctx(), editor.draft.clone()) {
                        Ok(change) => {
                            editor.change = Some(change);
                            editor.error = None;
                            ui.ctx().request_repaint();
                        }
                        Err(message) => editor.error = Some(message),
                    }
                }
                if (changed || pending) && chrome::quiet_button(ui, "Cancel", false) {
                    editor.change = None;
                    editor.open(self.profiles.network.clone());
                }
            });
        }
    }

    pub(super) fn network_tick(&mut self, ctx: &Context) {
        let mut refresh = false;
        if let Some(change) = &self.network.change {
            if !change.ready() {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            let change = self.network.change.take().unwrap();
            let mut next = self.profiles.clone();
            next.network.clone_from(&self.network.draft);
            // On a first run, write the active library before profiles.json.
            self.dirty = true;
            self.save();
            if self.dirty || next.save(&self.root).is_err() {
                self.network.error = Some(
                    "Could not save the network setting. The previous setting is still active."
                        .into(),
                );
                return;
            }
            change.apply();
            self.profiles = next;
            refresh = true;
        }
        let status = network::status();
        let offline = status.is_err();
        let route = status.ok().flatten();
        if self.network.route != route {
            self.network.reset_check();
            self.network.due = None;
            // A DHCP renewal can replace the address without an offline frame.
            // The relay drops the old sockets, so continue the same transfer.
            if self.network.route.is_some() {
                self.suspend_transfer(ctx);
            }
            self.network.route = route;
        }
        if !offline && (refresh || self.network.offline) {
            self.notice.clear();
            self.toast = None;
            self.reload(ctx);
        }
        if offline
            && !self.network.offline
            && self
                .playing
                .as_ref()
                .is_some_and(|p| p.local_stamp.is_none() && !matches!(p.item, Item::Local(_)))
        {
            self.player_notice("Waiting for the selected network.");
        }
        self.network.offline = offline;
    }

    pub(super) fn network_alert(&mut self, ui: &mut Ui) {
        if !self.network.offline || self.network.change.is_some() {
            return;
        }
        let Some(binding) = &self.profiles.network else {
            return;
        };
        let waiting = format!("Waiting for {}", binding.name);
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            hint(ui, &waiting);
            if chrome::quiet_button(ui, "Network settings", true) {
                self.open_dialog(Dialog::Settings);
                self.network.scroll = true;
            }
        });
    }
}
