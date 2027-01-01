use super::*;
use egui::{Align, Layout, RichText, vec2};
use panels::{caption, heading};

pub(super) struct LastCheck {
    pub time: u64,
    pub entries: BTreeMap<u64, Entry>,
    pub baseline: Option<WatchList>,
    pub unmapped: usize,
    differences: std::sync::OnceLock<Vec<Difference>>,
}
impl LastCheck {
    pub fn read(rows: &BTreeMap<u64, Entry>, auth: &Credentials, mal_ids: &HashSet<u64>) -> Self {
        let entries = rows
            .iter()
            .map(|(&id, e)| {
                let mut row = Watch::from_entry(e).as_entry(id);
                let a = &e.anime;
                row.anime = Anime {
                    id: a.id,
                    mal: a.mal,
                    title: a.title.clone(),
                    format: a.format.clone(),
                    episodes: a.episodes,
                    total_known: a.total_known,
                    adult: a.adult,
                    airing_status: a.airing_status.clone(),
                    ..Default::default()
                };
                (id, row)
            })
            .collect();
        Self {
            differences: Default::default(),
            time: now(),
            entries,
            baseline: auth.baseline.clone(),
            unmapped: mal_ids.len().saturating_sub(rows.len()),
        }
    }
}

#[derive(Default)]
pub(super) struct RangeEdit {
    anime: Anime,
    first: String,
    last: String,
    reset: bool,
    confirm: Option<Selection>,
    forecast: Option<(Selection, Option<Forecast>)>,
}
fn limit(a: &Anime) -> u32 {
    let mut end = a.row_count().min(100_000);
    if a.next_episode > 0 {
        end = end.min(
            a.next_episode
                .saturating_sub(u32::from(a.upcoming(a.next_episode, now()))),
        );
    }
    if a.airing_status == "NOT_YET_RELEASED" {
        0
    } else {
        end
    }
}

// Only the consecutive prefix goes to a tracking account. A reset in the
// middle preserves later watches and the playback positions outside the range.
fn changed_entry(
    mut e: Entry,
    start: u32,
    end: u32,
    reset: bool,
    labels: Option<(&crate::episodes::State, Option<i32>)>,
) -> Option<(Entry, usize)> {
    if start == 0 || end < start || end > limit(&e.anime) || e.progress > 100_000 {
        return None;
    }
    let old = e.progress;
    let changed = (start..=end)
        .filter(|&n| {
            if reset {
                e.is_watched(n) || e.positions.contains_key(&n)
            } else {
                !e.is_watched(n)
            }
        })
        .collect::<Vec<_>>();
    let count = changed.len();
    if changed.is_empty() {
        return None;
    }
    let time = e.touch(None);
    if reset {
        if old >= start {
            e.watched.extend(end + 1..=old);
            e.progress = start - 1;
            e.edits.protected = false;
            if e.status == "COMPLETED" {
                e.status = "CURRENT".into();
                // Correct the same run. A missing completion with archived runs
                // means a new rewatch in both set_status and the statistics.
                if e.history.is_empty() {
                    e.completed = None;
                } else {
                    e.completed.get_or_insert(time);
                }
            }
        }
        for n in changed {
            e.watched.remove(&n);
            e.edits.pending.remove(&n);
            e.local_pending.remove(&n);
            e.manual.remove(&n);
            e.positions.remove(&n);
            e.episode_updated.remove(&n);
            e.watched_at.remove(&n);
        }
    } else {
        if (start == 1 || e.progress > 0) && matches!(e.status.as_str(), "" | "PLANNING") {
            e.status = "CURRENT".into();
        }
        for n in changed {
            e.manual.insert(n);
            e.episode_updated.insert(n, time);
            e.watched_at.insert(n, time);
            e.queue_completion(n);
        }
        e.advance_pending();
        if !labels.is_some_and(|(data, offset)| data.credit_skipped_filler(&mut e, offset)) {
            e.check_completion();
        }
    }
    if reset && e.edit_progress_protected() {
        // Resetting an out-of-order episode may leave the count unchanged.
        // Older completed edits must not put that episode back on startup.
        e.count_updated = time;
    }
    if e.progress != old {
        e.allow_progress_sync();
        e.count_updated = time;
        e.episode = e.progress.saturating_add(1);
    }
    Some((e, count))
}

fn safe_pair(a: &Entry, b: &Entry, provider: &str) -> bool {
    compatible_entries(a, b)
        && valid_status(&a.status)
        && valid_status(&b.status)
        && (provider != MAL || b.anime.mal > 0)
}
struct Difference {
    id: u64,
    status: &'static str,
    change: String,
    reviewable: bool,
    gap: Option<u32>,
}

// Use the planned value. For example, a protected progress count can
// differ from the value on either list before merging.
fn summary(old: Option<&Entry>, new: &Entry) -> String {
    let Some(old) = old else {
        return describe_entry(new);
    };
    match changed_fields(new, Some(old)) {
        [false, true, false] => format!("Ep. {} → {}", old.progress, new.progress),
        [true, false, false] => format!("{} → {}", watch_label(old), watch_label(new)),
        [false, false, true] => format!("Rewatches {} → {}", old.repeat, new.repeat),
        [false, false, false] => String::new(),
        fields => format!("{} changes", fields.into_iter().filter(|v| *v).count()),
    }
}

fn differences(
    lib: &Library,
    mut input: SyncInput,
    view: &LastCheck,
    provider: &str,
) -> Vec<Difference> {
    if view.baseline.is_none() {
        input.mode = Mode::Startup;
    }
    let mut base = view.baseline.clone().unwrap_or_default();
    let plan = plan_sync(&input, &view.entries, &mut base, view.baseline.is_none());
    let mut actions = BTreeMap::new();
    for e in &plan.downloads {
        actions.insert(e.anime.id, ("Receive", Some(e)));
    }
    for e in &plan.uploads {
        let label = if actions.contains_key(&e.id()) {
            "Merge"
        } else {
            "Send"
        };
        actions.insert(e.id(), (label, e.here.as_ref()));
    }
    for e in &plan.conflicts {
        actions.insert(e.anime.id, ("Review", None));
    }
    let mut ids = actions
        .keys()
        .chain(&plan.unverified)
        .chain(input.unverified.keys())
        .chain(&input.protected_progress)
        .copied()
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    let mut rows = Vec::new();
    for id in ids {
        let here = lib.entries.get(&id);
        let there = view.entries.get(&id);
        if !lib.show_adult
            && (here.is_some_and(|e| e.anime.adult) || there.is_some_and(|e| e.anime.adult))
        {
            continue;
        }
        let pending = plan.unverified.contains(&id)
            || (input.unverified.contains_key(&id)
                && (input.favorite_edits.contains_key(&id)
                    || input.local.contains_key(&id) && !input.from_devices.contains(&id)));
        let action = actions.get(&id).filter(|_| state(here) != state(there));
        // Two identical list counts can still hide finished edits beyond a gap.
        let gap = here
            .filter(|e| {
                !pending && action.is_none() && e.edit_progress_protected() && !e.watched.is_empty()
            })
            .map(Entry::required_tv_episode);
        if !pending && gap.is_none() && action.is_none() {
            continue;
        }
        let reviewable = here
            .zip(there)
            .is_some_and(|(a, b)| action.is_some() && !pending && safe_pair(a, b, provider));
        let (action, target) = action.copied().unwrap_or(("Waiting", None));
        let status =
            if pending || (gap.is_none() && there.is_some() && here.is_some() && !reviewable) {
                "Awaiting verification"
            } else if provider == MAL && there.is_none() && gap.is_none() {
                "Verify match"
            } else {
                action
            };
        let change = match (status, target) {
            ("Send", Some(new)) => summary(there, new),
            ("Receive", Some(new)) => summary(here, new),
            ("Merge", Some(new)) => describe_entry(new),
            _ => String::new(),
        };
        rows.push(Difference {
            id,
            status,
            change,
            reviewable,
            gap,
        });
    }
    rows.sort_by_key(|row| match row.status {
        "Review" => 0,
        "Awaiting verification" => 1,
        "Waiting" => 2,
        _ => 3,
    });
    rows
}

impl Accounts {
    pub(in crate::app) fn invalidate_previews(&mut self) {
        self.range.forecast = None;
        for user in self.users.values_mut() {
            if let Some(view) = &mut user.preview {
                view.differences.take();
            }
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Selection {
    first: u32,
    last: u32,
    reset: bool,
    max: u32,
    progress: u32,
    updated: u64,
    revision: u64,
    labels_ready: bool,
}
struct Forecast {
    count: usize,
    progress: u32,
    gaps: String,
    providers: Vec<(&'static str, ProgressLine)>,
}

struct ProgressLine {
    value: String,
    target: Option<u32>,
    status: &'static str,
}

impl ProgressLine {
    fn unchanged(value: impl Into<String>, status: &'static str) -> Self {
        Self {
            value: value.into(),
            target: None,
            status,
        }
    }
    fn change(value: impl Into<String>, target: u32, status: &'static str) -> Self {
        Self {
            value: value.into(),
            target: Some(target),
            status,
        }
    }

    fn show(&self, ui: &mut Ui, name: &str) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 9.;
            ui.allocate_ui_with_layout(
                vec2(101., 18.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(101.);
                    ui.label(RichText::new(name).font(chrome::bold(12.5)));
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(18.);
                ui.label(RichText::new(&self.value).size(12.5));
                if let Some(target) = self.target {
                    ui.label(RichText::new("→").weak().size(13.));
                    ui.label(RichText::new(target.to_string()).font(chrome::bold(12.5)));
                }
                if !self.status.is_empty() {
                    let stamp = RichText::new(self.status).weak().size(12.);
                    if ui.available_width() > 136. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(stamp));
                    } else {
                        ui.label(stamp);
                    }
                }
            });
        });
    }
}

// Editing a range must not replace official metadata with an offline search result.
fn range_entry(
    local: Option<&Entry>,
    a: &Anime,
    key: Selection,
    labels: Option<(&crate::episodes::State, Option<i32>)>,
) -> Option<(Entry, usize)> {
    let mut entry = local.cloned().unwrap_or_else(|| Entry {
        anime: a.clone(),
        ..Default::default()
    });
    let stored = &mut entry.anime;
    if stored.id != a.id || (stored.mal != 0 && a.mal != 0 && stored.mal != a.mal) {
        return None;
    }
    if !a.catalog_only {
        if stored.catalog_only && !stored.matches_official(a) {
            return None;
        }
        update_catalog(stored, a.clone());
        if stored.episode_total().is_none() && a.episodes >= stored.episodes {
            stored.episodes = a.episodes;
            stored.next_episode = a.next_episode;
            stored.next_airing = a.next_airing;
        }
    }
    changed_entry(entry, key.first, key.last, key.reset, labels)
}

fn provider_result(after: &Entry, provider: &str, user: &Connected, linked: bool) -> ProgressLine {
    if after.anime.catalog_only {
        return ProgressLine::unchanged("Waiting for title verification", "");
    }
    if !can_send(after) {
        return ProgressLine::unchanged("Local only", "");
    }
    let id = after.anime.id;
    let Some(view) = &user.preview else {
        return ProgressLine::unchanged(format!("Target {}", after.progress), "Not checked");
    };
    let there = view.entries.get(&id);
    if let Some(row) = there
        && !safe_pair(after, row, provider)
    {
        return ProgressLine::unchanged("Needs review", "");
    }
    let old = there
        .map(|e| e.progress.to_string())
        .unwrap_or_else(|| "No matched entry".into());
    if user.retry || view.baseline.is_none() || user.before_import.is_some() {
        return ProgressLine::unchanged(old, "Check before syncing");
    }
    let mut base = view
        .baseline
        .as_ref()
        .and_then(|m| m.get(&id))
        .map(|v| BTreeMap::from([(id, v.clone())]))
        .unwrap_or_default();
    let input = SyncInput {
        from_devices: if after.has_synced_progress() {
            HashSet::from([id])
        } else {
            HashSet::new()
        },
        local: BTreeMap::from([(id, Watch::from_entry(after))]),
        titles: BTreeMap::from([(id, TitleMatch::of(&after.anime))]),
        linked_edits: linked.then(|| HashSet::from([id])),
        protected_progress: if after.edit_progress_protected() {
            vec![id]
        } else {
            vec![]
        },
        mode: Mode::Automatic,
        before_import: None,
        unverified: Default::default(),
        favorite_edits: Default::default(),
    };
    let remote = there
        .map(|e| BTreeMap::from([(id, e.clone())]))
        .unwrap_or_default();
    let plan = plan_sync(&input, &remote, &mut base, false);
    if !plan.conflicts.is_empty() {
        ProgressLine::unchanged(old, "Review required")
    } else if !plan.uploads.is_empty() {
        if provider == MAL && there.is_none() {
            ProgressLine::change(old, after.progress, "Verify before sending")
        } else {
            ProgressLine::change(old, after.progress, "Pending")
        }
    } else if !plan.downloads.is_empty() {
        ProgressLine::unchanged(old, "Incoming change")
    } else {
        ProgressLine::unchanged(old, "No change")
    }
}

impl App {
    pub(in crate::app) fn edit_range(&mut self, a: &Anime, n: u32) {
        self.open_episode_range(a, n, false);
    }
    pub(in crate::app) fn open_episode_range(&mut self, a: &Anime, n: u32, reset: bool) {
        if self.lib.private || a.id == 0 || limit(a) == 0 {
            return;
        }
        let n = n.clamp(1, limit(a));
        self.accounts.range = RangeEdit {
            anime: a.clone(),
            first: n.to_string(),
            last: n.to_string(),
            reset,
            ..Default::default()
        };
        self.open_dialog(Dialog::Panel(Panel::Range));
    }
    pub(in crate::app) fn range_panel(&mut self, ui: &mut Ui) -> bool {
        if self.lib.private {
            return true;
        }
        let state = &mut self.accounts.range;
        let a = &state.anime;
        let max = limit(a);
        if max == 0 {
            return true;
        }
        ui.spacing_mut().item_spacing = vec2(12., 7.);
        ui.add(egui::Label::new(RichText::new(&a.title).weak().size(13.)).truncate())
            .on_hover_text(&a.title);
        let mut mode = usize::from(state.reset);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for (i, label) in ["Mark as watched", "Reset progress"].iter().enumerate() {
                if chrome::tab(ui, label, mode == i) {
                    mode = i;
                }
            }
            if ui.available_size_before_wrap().x < 70. {
                ui.end_row();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chrome::quiet_button(ui, "All aired", false) {
                    state.first = "1".to_owned();
                    state.last = max.to_string();
                }
            });
        });
        ui.separator();
        state.reset = mode == 1;
        ui.columns(2, |cols| {
            if preferences::episode_field(&mut cols[0], "From episode", &mut state.first)
                && let Ok(n) = state.first.parse::<u32>()
                && n <= max
                && state.last.parse::<u32>().is_ok_and(|end| n > end)
            {
                state.last = state.first.clone();
            }
            preferences::episode_field(&mut cols[1], "To episode", &mut state.last);
        });
        let first = state.first.parse::<u32>().unwrap_or_default();
        let last = state.last.parse::<u32>().unwrap_or_default();
        let local = self.lib.entries.get(&a.id);
        let labels = self
            .selected
            .as_ref()
            .filter(|s| s.id == a.id && s.supports_filler_skip())
            .map(|_| {
                (
                    &self.episode_data,
                    self.lib.episode_offsets.get(&a.id).copied(),
                )
            });
        let key = Selection {
            first,
            last,
            reset: state.reset,
            max,
            progress: local.map_or(0, |e| e.progress),
            updated: local.map_or(0, |e| e.updated),
            revision: local.map_or(0, |e| e.count_updated),
            labels_ready: labels.is_some_and(|(data, _)| data.labels_ready),
        };
        if state.forecast.as_ref().is_none_or(|(old, _)| *old != key) {
            let summary = range_entry(local, a, key, labels).map(|(after, count)| Forecast {
                count,
                progress: after.progress,
                gaps: availability::ranges(after.watched.iter().copied().collect()),
                providers: self
                    .accounts
                    .users
                    .iter()
                    .map(|(&provider, account)| {
                        (
                            provider,
                            provider_result(
                                &after,
                                provider,
                                account,
                                self.accounts.users.len() > 1,
                            ),
                        )
                    })
                    .collect(),
            });
            state.forecast = Some((key, summary));
        }
        let Some((_, Some(after))) = &state.forecast else {
            state.confirm = None;
            if first == 0 || last < first || last > max {
                caption(ui, format!("Choose episodes from 1 to {max}."));
            } else {
                caption(ui, "No changes for these episodes.");
            }
            return false;
        };
        ui.add_space(5.);
        ui.separator();
        ui.add_space(2.);
        heading(ui, "Progress");
        let local_change = if key.progress == after.progress {
            ProgressLine::unchanged(key.progress.to_string(), "No change")
        } else {
            ProgressLine::change(key.progress.to_string(), after.progress, "")
        };
        local_change.show(ui, "Nen");
        for (provider, result) in &after.providers {
            result.show(ui, provider);
        }
        if !after.gaps.is_empty() {
            ProgressLine::unchanged(&after.gaps, "").show(ui, "After gap");
        }
        ui.add_space(4.);
        ui.separator();
        let reduce = after.progress < key.progress;
        if state.confirm != Some(key) || !state.reset {
            state.confirm = None
        }
        let mut ready = true;
        if state.reset {
            let mut confirm = state.confirm.is_some();
            if ui
                .checkbox(
                    &mut confirm,
                    if reduce && !after.providers.is_empty() {
                        "Allow a lower episode count on connected accounts"
                    } else {
                        "Clear the selected watch positions"
                    },
                )
                .changed()
            {
                state.confirm = confirm.then_some(key);
            }
            ready = confirm;
        }
        ui.add_space(8.);
        let count = after.count;
        let label = if state.reset {
            if count == 1 {
                "Reset 1 episode".to_owned()
            } else {
                format!("Reset {count} episodes")
            }
        } else {
            format!("Mark {count} as watched")
        };
        let (apply, cancel) = ui
            .allocate_ui_with_layout(
                vec2(ui.available_width(), 36.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let apply = ui
                        .add_enabled(
                            ready && !self.accounts.busy,
                            account_button(ui, &label, true),
                        )
                        .clicked();
                    (apply, chrome::quiet_button(ui, "Cancel", false))
                },
            )
            .inner;
        if cancel {
            return true;
        }
        if apply {
            let Some((changed, actual)) = range_entry(local, a, key, labels) else {
                return false;
            };
            if actual != count || changed.progress != after.progress {
                state.confirm = None;
                state.forecast = None;
                return false;
            }
            self.lib.entries.insert(a.id, changed);
            self.dirty = true;
            self.invalidate_lists();
            self.notice = "Episode progress updated.".into();
            return true;
        }
        false
    }

    pub(super) fn sync_preview(&mut self, ui: &mut Ui) {
        let Some(&first_provider) = self.accounts.users.keys().next() else {
            return;
        };
        if self.lib.private {
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(6., 5.);
            ui.spacing_mut().interact_size.y = 30.;
            ui.spacing_mut().button_padding = vec2(6., 4.);
            let id = ui.id().with("sync preview provider");
            // A cached preview is passive. Hold automatic sync only when the
            // user explicitly selects a list or requests a fresh comparison.
            let mut provider = ui
                .data(|d| d.get_temp::<&'static str>(id))
                .filter(|p| self.accounts.users.contains_key(p))
                .unwrap_or(first_provider);
            let check = ui
                .horizontal_wrapped(|ui| {
                    ui.set_row_height(32.);
                    account_heading(ui, "Sync preview");
                    let controls = if self.accounts.users.len() == 1 {
                        126.
                    } else {
                        204.
                    };
                    if ui.available_size_before_wrap().x < controls {
                        ui.end_row();
                    }
                    if self.accounts.users.len() == 1 {
                        ui.weak(RichText::new(provider).size(12.));
                    } else {
                        for &name in self.accounts.users.keys() {
                            if chrome::tab(ui, name, name == provider) {
                                self.accounts.comparing = true;
                                provider = name;
                                ui.data_mut(|d| d.insert_temp(id, name));
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut hint = format!("Check {provider} without syncing");
                        if let Some(when) = self.accounts.users[provider]
                            .preview
                            .as_ref()
                            .and_then(|v| sync_time(v.time))
                        {
                            hint.push_str(&format!("\nLast checked {when}"));
                        }
                        chrome::square_sized(ui, "Refresh", &hint, !self.accounts.busy, 30.)
                            .clicked()
                    })
                    .inner
                })
                .inner;
            if check {
                self.accounts.comparing = true;
                self.account_request(ui.ctx(), provider, Task::Compare);
            }
            let Some(user) = self.accounts.users.get(provider) else {
                return;
            };
            let Some(view) = &user.preview else {
                if !self.accounts.busy {
                    caption(
                        ui,
                        if user.retry {
                            "Check failed"
                        } else {
                            "Not checked"
                        },
                    );
                }
                return;
            };
            let rows = view.differences.get_or_init(|| {
                differences(
                    &self.lib,
                    self.sync_input(provider, Mode::Automatic),
                    view,
                    provider,
                )
            });
            let fresh = !user.retry && now().saturating_sub(view.time) < 300;
            if user.retry {
                caption(ui, "Check failed");
            } else if !fresh && !rows.is_empty() {
                caption(ui, "Refresh to review");
            } else if rows.is_empty() && view.unmapped == 0 {
                caption(ui, "No changes");
            }
            if view.unmapped > 0 {
                caption(ui, format!("{} unmatched", view.unmapped));
            }
            if rows.is_empty() {
                return;
            }

            const PAGE: usize = 5;
            let page_id = id.with((provider, view.time));
            let mut page = ui
                .data(|d| d.get_temp::<usize>(page_id))
                .unwrap_or_default()
                .min((rows.len() - 1) / PAGE);
            let first = page * PAGE;
            let mut edit_gap = None;
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .corner_radius(5.)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    for (index, row) in rows.iter().skip(first).take(PAGE).enumerate() {
                        if index > 0 {
                            account_rule(ui);
                        }
                        let here = self.lib.entries.get(&row.id);
                        let there = view.entries.get(&row.id);
                        let can_review = row.reviewable
                            && fresh
                            && !self.accounts.busy
                            && here.zip(there).is_some_and(|(a, b)| {
                                safe_pair(a, b, provider)
                                    && changed_fields(a, Some(b)).into_iter().any(|v| v)
                            });
                        let can_edit = row.gap.is_some_and(|n| {
                            !self.accounts.busy && here.is_some_and(|e| n <= limit(&e.anime))
                        });
                        if !sync_row(ui, provider, row, here, there, can_review || can_edit) {
                            continue;
                        }
                        if let (Some(n), Some(e)) = (row.gap, here) {
                            edit_gap = Some((e.anime.clone(), n));
                        } else if can_review {
                            self.accounts.review = Some(Review {
                                choices: Default::default(),
                                provider,
                                source: None,
                                changes: vec![Change {
                                    here: here.cloned(),
                                    there: there.cloned(),
                                    choice: Choice::Keep,
                                }],
                            });
                        }
                    }
                });
            if rows.len() > PAGE {
                ui.horizontal(|ui| {
                    caption(
                        ui,
                        format!("Page {} of {}", page + 1, rows.len().div_ceil(PAGE)),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if chrome::square_sized(
                            ui,
                            "Next",
                            "Next changes",
                            first + PAGE < rows.len(),
                            30.,
                        )
                        .clicked()
                        {
                            page += 1;
                        }
                        if chrome::square_sized(ui, "Previous", "Previous changes", page > 0, 30.)
                            .clicked()
                        {
                            page -= 1;
                        }
                    });
                });
                ui.data_mut(|d| d.insert_temp(page_id, page));
            }
            if let Some((anime, n)) = edit_gap {
                self.edit_range(&anime, n);
            }
        });
        account_separator(ui);
    }
}

fn sync_row(
    ui: &mut Ui,
    provider: &str,
    row: &Difference,
    here: Option<&Entry>,
    there: Option<&Entry>,
    interactive: bool,
) -> bool {
    let Some(title) = here.or(there).map(|e| &e.anime.title) else {
        return false;
    };
    let status = match row.status {
        "Send" => format!("To {provider}"),
        "Receive" => "To Nen".to_owned(),
        s => s.to_owned(),
    };
    let detail = if let Some(n) = row.gap {
        format!("Waiting for TV episode {n}")
    } else if row.change.is_empty() {
        status
    } else {
        format!("{}  ·  {status}", row.change)
    };
    let font = egui::FontId::proportional(12.);
    let muted = ui.visuals().weak_text_color();
    let detail_width = ui
        .painter()
        .layout_no_wrap(detail.clone(), font.clone(), muted)
        .size()
        .x
        .ceil();
    let inset = if interactive { 31. } else { 11. };
    let width = ui.available_width();
    let stacked = width < detail_width + inset + 148.;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, if stacked { 51. } else { 37. }),
        if interactive {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let full = || {
        if let (Some(_), Some(e)) = (row.gap, here) {
            let mut watched = e.watched.iter().copied().collect();
            let (ranges, more) = availability::range_preview(&mut watched, 4);
            let extra = if more > 0 {
                format!(" +{more}")
            } else {
                String::new()
            };
            let edit = if interactive {
                "\nClick to edit episodes."
            } else {
                ""
            };
            return format!(
                "{title}\nFinished TV episodes {ranges}{extra}\n{detail} before syncing to {provider}.{edit}"
            );
        }
        let current = here
            .map(describe_entry)
            .unwrap_or_else(|| "No entry".into());
        let remote = there
            .map(describe_entry)
            .unwrap_or_else(|| "No match".into());
        format!("{title}\nNen · {current}\n{provider} · {remote}\n{detail}")
    };
    if interactive {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Review {}", full()))
        });
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
    }
    if ui.is_rect_visible(rect) {
        let hot = interactive && (response.has_focus() || response.hovered());
        let fg = ui.visuals().text_color();
        if hot {
            ui.painter()
                .rect_filled(rect, 5., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if interactive {
            chrome::icon(
                ui,
                "Next",
                rect.right_center() - vec2(16., 0.),
                if hot { fg } else { muted },
            );
        }
        let mut name = rect;
        name.min.x += 11.;
        name.max.x -= inset;
        let mut info = name;
        if stacked {
            name.max.y = rect.center().y + 4.;
            info.min.y = rect.center().y - 4.;
        } else {
            info.min.x = info.right() - detail_width;
            name.max.x = info.left() - 14.;
        }
        chrome::text_line(ui, name, title, chrome::bold(13.), fg);
        chrome::text_line(ui, info, &detail, font, muted);
    }
    let response = response.on_hover_ui(|ui| {
        ui.label(full());
    });
    interactive
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}
