use super::*;
use serde_json::{Value, json};

fn parse(value: &Value, duration: f64) -> Vec<Value> {
    value["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let kind = row["skipType"].as_str()?;
            let delta = duration - row["episodeLength"].as_f64()?;
            if delta.abs() > 5. || !matches!(kind, "op" | "ed" | "recap" | "mixed-op" | "mixed-ed")
            {
                return None;
            }
            let shift = if kind.ends_with("ed") { delta } else { 0. };
            let a = row["interval"]["startTime"].as_f64()?;
            let b = row["interval"]["endTime"].as_f64()?;
            let start = (a + shift).max(0.);
            let end = (b + shift).min(duration);
            (a >= 0. && end > start).then(|| json!({"kind":kind,"start":start,"stop":end}))
        })
        .collect()
}
fn fetch(mal: u64, ep: u32, duration: f64) -> Vec<Value> {
    let mut markers = vec![];
    for length in [duration.round(), 0.] {
        let url = format!(
            "https://api.aniskip.com/v2/skip-times/{mal}/{ep}?types=op&types=ed&types=mixed-op&types=mixed-ed&types=recap&episodeLength={length}"
        );
        if let Ok(data) = catalog::fetch(&url, None, &["--max-time", "5"])
            && let Ok(value) = serde_json::from_slice(&data)
        {
            for item in parse(&value, duration) {
                if !markers.iter().any(|m: &Value| m["kind"] == item["kind"]) {
                    markers.push(item)
                }
            }
        }
        if markers
            .iter()
            .any(|m| m["kind"] == "ed" || m["kind"] == "mixed-ed")
        {
            break;
        }
    }
    markers
}

impl App {
    fn marker_key(&self) -> Option<String> {
        Some(format!(
            "{}:{}",
            self.torrent.as_ref()?.hash.to_ascii_lowercase(),
            self.file_choice?
        ))
    }
    pub(super) fn save_marker(&mut self, msg: &str) {
        let Some(p) = &self.playing else { return };
        if p.private || self.lib.private {
            return;
        }
        let Some(key) = self.marker_key() else { return };
        let Some((kind, range)) = msg.split_once(':') else {
            return;
        };
        if !matches!(kind, "op" | "ed" | "mixed-op" | "mixed-ed" | "recap") {
            return;
        }
        let Some((start, end)) = range.split_once(':') else {
            return;
        };
        let (Ok(start), Ok(end)) = (start.parse::<f64>(), end.parse::<f64>()) else {
            return;
        };
        if start == 0. && end == 0. {
            if let Some(entries) = self.lib.skip_times.get_mut(&key) {
                entries.remove(kind);
            }
        } else if start >= 0. && start < end && end <= p.duration {
            self.lib
                .skip_times
                .entry(key)
                .or_default()
                .insert(kind.to_owned(), (start, end));
        } else {
            return;
        }
        self.dirty = true;
    }
    pub(super) fn restore_markers(&self) {
        if let Some(p) = &self.playing
            && let Some(key) = self.marker_key()
            && let Some(entries) = self.lib.skip_times.get(&key)
        {
            let markers=entries.iter().filter(|(_, (a,b))| *a>=0.&&a<b&&*b<=86400.).map(|(kind,(start,end))|json!({"kind":kind,"start":start,"stop":end,"manual":true})).collect::<Vec<_>>();
            let _ = p.player.control(json!([
                "script-message",
                "nen-markers",
                Value::Array(markers).to_string()
            ]));
        }
    }
}
impl Playing {
    pub(super) fn request_markers(&mut self) {
        let Item::Series(a, ep) = &self.item else {
            return;
        };
        if self.markers_requested || self.private || a.mal == 0 || self.duration <= 0. {
            return;
        }
        self.markers_requested = true;
        let (mal, n, duration) = (a.mal, *ep, self.duration);
        let tx = self.player.sender();
        thread::spawn(move || {
            let markers = fetch(mal, n, duration);
            let _ = tx.send(json!([
                "script-message",
                "nen-markers",
                Value::Array(markers).to_string()
            ]));
        });
    }
}

#[test]
fn skips_only_apply_to_the_right_video_length() {
    let rows = json!({"results":[
        {"skipType":"op","interval":{"startTime":10,"endTime":100},"episodeLength":1400},
        {"skipType":"ed","interval":{"startTime":1310,"endTime":1400},"episodeLength":1400},
        {"skipType":"recap","interval":{"startTime":100,"endTime":99},"episodeLength":1400}
    ]});
    assert!(parse(&rows, 1410.).is_empty());
    let markers = parse(&rows, 1396.);
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0]["start"], 10.);
    assert_eq!(markers[1]["start"], 1306.);
    assert_eq!(markers[1]["stop"], 1396.);
}
