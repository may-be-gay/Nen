use super::*;
use crate::app::{dialogs::switch, settings_search};
use eframe::egui::{self, Align, Layout, RichText, TextEdit, vec2};

const GROUPS: [(&str, &str); 5] = [
    (
        "Watch progress",
        "Resume points, watch time, rewatches and fan edits",
    ),
    ("Notes and moments", "Personal notes and saved scenes"),
    ("Lists and queue", "Favorites, custom lists and reminders"),
    (
        "Playback preferences",
        "Audio, subtitles and per-anime choices",
    ),
    (
        "Layout and saved searches",
        "Home shelves, lists and saved searches",
    ),
];

fn title(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(chrome::bold(17.)));
}
fn row<R>(ui: &mut Ui, label: &str, action: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_row_height(34.);
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - 148.).max(54.));
            ui.add(egui::Label::new(RichText::new(label).strong()).truncate());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), action)
            .inner
    })
    .inner
}
fn groups(ui: &mut Ui, enabled: &mut [bool; 5]) {
    for (index, (label, hint)) in GROUPS.iter().enumerate() {
        ui.scope(|ui| {
            switch(ui, label, &mut enabled[index]);
        })
        .response
        .on_hover_text(*hint);
    }
}
pub(in crate::app) fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    let visuals = ui.visuals();
    ui.add(
        egui::Button::new(RichText::new(label).color(visuals.panel_fill))
            .fill(visuals.hyperlink_color),
    )
}
fn profile_name(ui: &mut Ui, name: &str, reserved: f32) {
    ui.scope(|ui| {
        ui.set_max_width((ui.available_width() - reserved).max(50.));
        ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
    });
}

impl App {
    pub(in crate::app) fn profile_sync_row(&mut self, ui: &mut Ui) {
        let s = &mut self.profile_sync;
        ui.horizontal(|ui| {
            ui.set_row_height(36.);
            ui.label("Sync across devices");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.lib.private {
                    ui.weak("Paused");
                    return;
                }
                let label = if s.link.is_some() || !s.error.is_empty() || s.review.is_some() {
                    s.status()
                } else {
                    "Set up"
                };
                if chrome::quiet_button(ui, label, true) {
                    s.account_page(true);
                }
            });
        });
    }

    pub(in crate::app) fn profile_sync_page(&mut self, ui: &mut Ui) -> bool {
        let s = &mut self.profile_sync;
        if self.lib.private || s.page == Page::Account {
            return false;
        }
        settings_search::anchor(ui, "profile_sync");
        ui.spacing_mut().item_spacing = vec2(10., 9.);
        let page = s.page.clone();

        if page == Page::Resolve {
            if self.notice == REVIEW_NOTICE {
                self.notice.clear();
            }
            if self
                .toast
                .as_ref()
                .is_some_and(|(text, _)| text == REVIEW_NOTICE)
            {
                self.toast = None;
            }
        }
        let busy = s.worker.is_some();
        let joining = matches!(s.worker, Some((Job::Join, _)));
        ui.horizontal(|ui| {
            title(
                ui,
                match page {
                    Page::Import => "Import synced profile?",
                    Page::Manage if s.link.is_none() => "Sync this profile",
                    Page::Accounts => "Linked accounts",
                    Page::Scope => "What syncs on this device",
                    Page::Resolve => "Review changes",
                    Page::Devices => "Linked devices",
                    Page::Remove(_) => "Remove device",
                    Page::Leave | Page::Reset => "Disconnect this device",
                    Page::Delete => "Delete synced data",
                    _ => "Profile sync",
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !s.block_switch() && chrome::quiet_button(ui, "Back", false) {
                    s.incoming = None;
                    s.error.clear();
                    s.page = match page {
                        Page::Manage => Page::Account,
                        Page::Remove(_) => Page::Devices,
                        _ => Page::Manage,
                    };
                    s.message.clear();
                }
            });
        });
        ui.separator();
        if joining {
            ui.weak("Importing profile…");
            return true;
        }
        if !s.error.is_empty() {
            ui.label(RichText::new(&s.error).color(ui.visuals().warn_fg_color));
        }
        if !s.message.is_empty() {
            ui.weak(&s.message);
        }

        let result = ui
            .push_id("private_sync", |ui| {
                if busy {
                    // Background checks must not flash the whole page.
                    ui.visuals_mut().disabled_alpha = 1.;
                    ui.disable();
                }
                self.profile_sync_body(ui)
            })
            .inner;
        if let Err(error) = result {
            self.profile_sync.error = error;
        }
        true
    }
    fn manage_profile_sync(&mut self, ui: &mut Ui) -> Result<()> {
        let s = &mut self.profile_sync;
        let slot = self.profiles.active;
        let name = self.profiles.names[&slot].clone();
        let picture = self.profiles.picture(slot);
        if let Some(link) = &s.link {
            let paused = link.paused;
            let ready = link.base.revision > 0 && !paused && !s.revoked;
            let device_count = link.base.devices.len() - 1;
            let enabled = link.enabled;
            let accounts = link.base.accounts.clone();
            let status = s.status();
            let compact = ui.available_width() < 340.;
            let mut controls = |ui: &mut Ui| {
                if s.revoked {
                    return;
                }
                if !paused && s.review.is_none() && ui.button("Sync now").clicked() {
                    s.now();
                }
                if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                    let mut link = s.link.as_ref().unwrap().clone();
                    link.paused = !paused;
                    match link.save(&self.root) {
                        Ok(()) => {
                            s.link = Some(link);
                            s.now();
                        }
                        Err(e) => s.error = e,
                    }
                }
            };
            ui.horizontal(|ui| {
                self.accounts.portrait(ui, picture, 32., false);
                profile_name(ui, &name, if compact { 120. } else { 290. });
                ui.weak(status);
                if !compact {
                    ui.with_layout(Layout::right_to_left(Align::Center), &mut controls);
                }
            });
            if compact {
                ui.horizontal(controls);
            }
            if s.review.is_some() && ui.button("Review changes").clicked() {
                s.page = Page::Resolve;
            }
            ui.separator();
            ui.add_enabled_ui(ready && s.review.is_none(), |ui| {
                row(ui, "What syncs", |ui| {
                    let count = enabled.iter().filter(|x| **x).count();
                    if chrome::quiet_button(ui, &format!("{count} of 5"), true) {
                        s.groups = enabled;
                        s.page = Page::Scope;
                    }
                });
                row(ui, &format!("Linked devices  ·  {device_count}"), |ui| {
                    if chrome::quiet_button(ui, "Manage", true) {
                        s.device_edit = None;
                        s.page = Page::Devices;
                    }
                });
                row(ui, "Import with", |ui| {
                    let label = Provider::ALL
                        .iter()
                        .filter(|p| accounts.contains_key(*p))
                        .map(|p| p.label())
                        .collect::<Vec<_>>()
                        .join(" or ");
                    if chrome::quiet_button(
                        ui,
                        if label.is_empty() {
                            "Link account"
                        } else {
                            &label
                        },
                        true,
                    ) {
                        s.page = Page::Accounts;
                    }
                });
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button("Disconnect").clicked() {
                    s.page = if s.revoked || s.link.as_ref().unwrap().base.revision == 0 {
                        Page::Reset
                    } else {
                        Page::Leave
                    };
                }
                if ready && ui.button("Delete synced data").clicked() {
                    s.page = Page::Delete;
                }
            });
        } else if self.profiles.sync_ids.contains_key(&slot) {
            if ui.button("Reset connection").clicked() {
                s.page = Page::Reset;
            }
        } else {
            let providers: Vec<_> = Provider::ALL
                .into_iter()
                .filter_map(|p| {
                    self.accounts
                        .connected_user(p)
                        .map(|name| (p, name.to_owned()))
                })
                .collect();
            if providers.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for p in Provider::ALL {
                        if ui
                            .add_enabled(
                                !self.accounts.busy,
                                egui::Button::new(format!("Connect {}", p.label())),
                            )
                            .clicked()
                        {
                            self.connect_for_sync(ui.ctx(), p);
                        }
                    }
                });
                if !self.accounts.notice.is_empty() {
                    ui.weak(&self.accounts.notice);
                }
                return Ok(());
            }
            if !providers.iter().any(|(p, _)| Some(*p) == s.provider) {
                s.provider = Some(providers[0].0);
            }
            ui.horizontal_wrapped(|ui| {
                self.accounts.portrait(ui, picture, 32., false);
                profile_name(ui, &name, 0.);
            });
            ui.horizontal_wrapped(|ui| {
                ui.strong("Sync with");
                for (p, user) in &providers {
                    let label = format!("{}  ·  {user}", p.label());
                    if providers.len() > 1 {
                        if chrome::tab(ui, &label, s.provider == Some(*p)) {
                            s.provider = Some(*p);
                        }
                    } else {
                        ui.weak(label);
                    }
                }
            });
            ui.add_space(2.);
            ui.strong("What syncs");
            groups(ui, &mut s.groups);
            ui.separator();
            if primary(ui, "Start sync")
                .on_hover_text(
                    "Sign in with the same account to import this profile on another device.",
                )
                .clicked()
            {
                let provider = s.provider.ok_or(wire::INVALID)?;
                self.check_sync_account(ui.ctx(), provider)?;
            }
        }
        Ok(())
    }
    fn account_access(&mut self, ui: &mut Ui) -> Result<()> {
        let enabled = self.profile_sync.link()?.base.accounts.clone();
        for provider in Provider::ALL {
            let linked = enabled.contains_key(&provider);
            let user = self.accounts.connected_user(provider);
            let label = match enabled.get(&provider).map(String::as_str).or(user) {
                Some(user) => format!("{}  ·  {user}", provider.label()),
                None => provider.label().to_string(),
            };
            if row(ui, &label, |ui| {
                if linked && enabled.len() == 1 {
                    ui.weak("Linked");
                    false
                } else if linked {
                    ui.button("Unlink").clicked()
                } else if user.is_some() {
                    ui.button("Link")
                        .on_hover_text("Allow this account to import your synced profile.")
                        .clicked()
                } else {
                    ui.button("Connect").clicked()
                }
            }) {
                if linked {
                    self.profile_sync.unlink_account(ui.ctx(), provider)?;
                } else if user.is_some() {
                    self.check_sync_account(ui.ctx(), provider)?;
                } else {
                    self.open_account_section("overview");
                    self.connect_for_sync(ui.ctx(), provider);
                }
            }
        }
        Ok(())
    }
    fn profile_sync_body(&mut self, ui: &mut Ui) -> Result<()> {
        let s = &mut self.profile_sync;
        let page = s.page.clone();
        let ctx = ui.ctx().clone();
        let slot = self.profiles.active;
        let name = self.profiles.names[&slot].clone();
        match page {
            Page::Manage => return self.manage_profile_sync(ui),
            Page::Accounts => return self.account_access(ui),
            Page::Import => {
                let incoming = s.incoming.as_ref().ok_or(wire::EXPIRED)?;
                let login = &incoming.login;
                ui.label(format!("{}  ·  {}", login.provider.label(), login.user()));
                ui.weak(format!(
                    "Move this connection to the imported profile. {name} stays separate."
                ));
                let accept = ui
                    .horizontal_wrapped(|ui| {
                        if primary(ui, "Import profile").clicked() {
                            true
                        } else {
                            if ui.button("Not now").clicked() {
                                s.incoming = None;
                                s.page = Page::Manage;
                            }
                            false
                        }
                    })
                    .inner;
                if accept {
                    let pending = s.incoming.take().ok_or(wire::EXPIRED)?;
                    s.page = Page::Manage;
                    self.import_synced_profile(&ctx, pending.grant, *pending.login)?;
                }
            }
            Page::Scope => {
                ui.strong(&name);
                groups(ui, &mut s.groups);
                ui.separator();
                if primary(ui, "Save changes")
                    .on_hover_text("Turning sync off keeps the data on each device.")
                    .clicked()
                {
                    let selected = s.groups;
                    self.change_groups(selected)?;
                }
            }
            Page::Devices => {
                let link = s.link.as_ref().ok_or(wire::INVALID)?;
                let own = link.access.credentials.id();
                let mut edit = s.device_edit.clone();
                let mut save = None;
                let mut remove = None;
                let mut devices: Vec<_> = link
                    .base
                    .devices
                    .iter()
                    .filter(|(id, _)| **id != link.base.recovery)
                    .collect();
                devices.sort_by_key(|(id, d)| (**id != own, d.name.to_lowercase()));
                for (id, device) in devices {
                    if *id == own
                        && let Some(value) = edit.as_mut()
                    {
                        let cancel = ui
                            .horizontal_wrapped(|ui| {
                                let width = (ui.available_width() - 185.).max(106.);
                                let field = ui.add(chrome::input(
                                    TextEdit::singleline(value)
                                        .char_limit(40)
                                        .desired_width(width)
                                        .margin(egui::Margin::symmetric(11, 9)),
                                ));
                                if primary(ui, "Save").clicked()
                                    || field.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    save = Some(value.clone());
                                }
                                ui.button("Cancel").clicked()
                            })
                            .inner;
                        if cancel {
                            edit = None;
                            s.error.clear();
                        }
                        continue;
                    }
                    let label = if *id == own {
                        format!("{}  ·  This device", device.name)
                    } else {
                        device.name.clone()
                    };
                    row(ui, &label, |ui| {
                        if *id == own {
                            if chrome::quiet_button(ui, "Rename", false) {
                                edit = Some(device.name.clone());
                            }
                        } else if chrome::quiet_button(ui, "Remove", false) {
                            remove = Some(id.clone());
                        }
                    });
                }
                s.device_edit = edit;
                if let Some(name) = save {
                    s.rename_device(&ctx, &name)?;
                } else if let Some(id) = remove {
                    s.page = Page::Remove(id);
                }
            }
            Page::Resolve => {
                if let Some(pending) = &mut s.review {
                    let mut complete = true;
                    for (i, conflict) in pending.review.conflicts.iter_mut().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.spacing_mut().interact_size.y = 26.;
                            ui.spacing_mut().item_spacing.y = 4.;
                            ui.strong(&conflict.title);
                            for (choice, label, value) in [
                                (data::Choice::Local, "This device", &conflict.local),
                                (data::Choice::Remote, "Other device", &conflict.remote),
                            ] {
                                ui.radio_value(
                                    &mut conflict.choice,
                                    Some(choice),
                                    format!("{label}   ·   {value}"),
                                );
                            }
                            if conflict.both {
                                ui.radio_value(
                                    &mut conflict.choice,
                                    Some(data::Choice::Both),
                                    "Keep both",
                                );
                            }
                            ui.separator();
                        });
                        complete &= conflict.choice.is_some();
                    }
                    if ui
                        .add_enabled(complete, egui::Button::new("Apply choices"))
                        .clicked()
                    {
                        let remote = pending.remote.clone();
                        self.merge_remote(remote, true)?;
                    }
                }
            }
            Page::Leave | Page::Remove(_) => {
                let link = s.link()?;
                let id = if let Page::Remove(id) = page {
                    id
                } else {
                    link.access.credentials.id()
                };
                if let Some(device) = link.base.devices.get(&id) {
                    ui.label(format!(
                        "Stop syncing {name} on {}? Its local data stays on that device.",
                        device.name
                    ));
                    if ui.button("Disconnect device").clicked() {
                        if id == link.access.credentials.id() {
                            s.disconnect(&ctx)?;
                        } else {
                            let mut vault = link.base.clone();
                            vault.devices.remove(&id);
                            s.change_devices(&ctx, vault)?;
                        }
                    }
                }
            }
            Page::Reset => {
                ui.label("Disconnect sync and keep this profile on this computer?");
                if ui.button("Keep local profile").clicked() {
                    Link::clear(&self.root, &mut self.profiles)?;
                    *s = State::default();
                }
            }
            Page::Delete => {
                ui.label(format!("Delete the synced copy of {name} and disconnect all devices? Local copies will stay on each device."));
                if ui.button("Delete synced copy").clicked() {
                    let link = s.link()?;
                    let access = link.access.clone();
                    let revision = link.base.revision;
                    s.run(&ctx, Job::Manage, move || {
                        access.delete(revision)?;
                        Ok(Reply::Removed)
                    });
                }
            }
            Page::Account => {}
        }

        Ok(())
    }
}
