//! Workshop titles and update dates from Steam's public GetPublishedFileDetails API.

use crate::model::Mod;
use crate::util;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct WorkshopName {
    pub title: String,
    pub checked_at: DateTime<Utc>,
    #[serde(default)]
    pub released_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub release_checked: bool,
}

pub struct WorkshopNames {
    path: PathBuf,
    gate: Mutex<()>,
    attempted: Mutex<HashMap<String, DateTime<Utc>>>,
    cache: Mutex<BTreeMap<String, WorkshopName>>,
}

const ENDPOINT: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";

impl WorkshopNames {
    pub fn default_path() -> PathBuf {
        util::data_path("workshop-names.json")
    }

    /// Optional cache: a failed read never prevents opening the manager.
    pub fn load(path: PathBuf) -> Self {
        let cache = util::read_text(&path)
            .ok()
            .and_then(|text| {
                serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&text).ok()
            })
            .map(|entries| {
                entries
                    .into_iter()
                    .filter(|(id, _)| util::is_digits(id))
                    .filter_map(|(id, v)| {
                        serde_json::from_value::<WorkshopName>(v)
                            .ok()
                            .map(|n| (id, n))
                    })
                    .filter(|(_, n)| !n.title.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        Self {
            path,
            gate: Mutex::new(()),
            attempted: Mutex::new(HashMap::new()),
            cache: Mutex::new(cache),
        }
    }

    pub fn apply(&self, mods: &mut [Mod]) {
        let cache = self.cache.lock().unwrap();
        for m in mods.iter_mut().filter(|m| m.is_workshop()) {
            if let Some(entry) = cache.get(&m.workshop_id) {
                m.name = entry.title.clone();
                m.workshop_updated_utc = entry.released_at;
                m.workshop_details_loaded = entry.release_checked;
            }
        }
    }

    #[cfg(test)]
    pub fn cached_title(&self, id: &str) -> Option<String> {
        self.cache.lock().unwrap().get(id).map(|n| n.title.clone())
    }

    /// Refresh stale or missing entries. Returns a warning when the lookup failed.
    pub fn refresh(&self, ids: &[String]) -> Option<String> {
        let _gate = self.gate.lock().unwrap();
        let now = Utc::now();
        let pending: Vec<String> = {
            let cache = self.cache.lock().unwrap();
            let attempted = self.attempted.lock().unwrap();
            let mut seen = std::collections::HashSet::new();
            ids.iter()
                .filter(|id| util::is_digits(id) && seen.insert((*id).clone()))
                .filter(|id| {
                    cache.get(*id).is_none_or(|v| {
                        !v.release_checked || now - v.checked_at > Duration::days(1)
                    }) && attempted
                        .get(*id)
                        .is_none_or(|last| now - *last > Duration::minutes(5))
                })
                .cloned()
                .collect()
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .build()
            .into();
        for batch in pending.chunks(100) {
            {
                let mut attempted = self.attempted.lock().unwrap();
                for id in batch {
                    attempted.insert(id.clone(), now);
                }
            }
            let mut fields: Vec<(String, String)> =
                vec![("itemcount".into(), batch.len().to_string())];
            for (i, id) in batch.iter().enumerate() {
                fields.push((format!("publishedfileids[{i}]"), id.clone()));
            }
            let form: Vec<(&str, &str)> = fields
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let body = match agent.post(ENDPOINT).send_form(form) {
                Ok(mut response) => match response.body_mut().read_to_string() {
                    Ok(body) => body,
                    Err(e) => return Some(failure(&e)),
                },
                Err(e) => return Some(failure(&e)),
            };
            let titles = match parse_details(&body, batch) {
                Ok(titles) => titles,
                Err(e) => return Some(format!("Workshop names could not be refreshed: {e}")),
            };
            let mut cache = self.cache.lock().unwrap();
            let found = !titles.is_empty();
            for (id, mut entry) in titles {
                entry.checked_at = now;
                cache.insert(id, entry);
            }
            if found && let Err(e) = util::write_json(&*cache, &self.path) {
                return Some(format!("Workshop names could not be refreshed: {e}"));
            }
        }
        None
    }
}

fn failure(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => {
            "Workshop lookup timed out. Cached and local names are still available.".into()
        }
        other => format!("Workshop names could not be refreshed: {other}"),
    }
}

/// Parse a GetPublishedFileDetails response, keeping only requested, available
/// Empire at War (app 32470) entries.
pub fn parse_details(
    json: &str,
    requested: &[String],
) -> Result<BTreeMap<String, WorkshopName>, String> {
    let document: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let items = document
        .get("response")
        .and_then(|r| r.get("publishedfiledetails"))
        .and_then(|d| d.as_array())
        .ok_or_else(|| "The Steam response has no published file details.".to_string())?;
    let mut result = BTreeMap::new();
    for item in items {
        let Some(id) = item.get("publishedfileid").and_then(|v| v.as_str()) else {
            continue;
        };
        if !requested.iter().any(|r| r == id) {
            continue;
        }
        if item.get("result").and_then(|v| v.as_i64()) != Some(1) {
            continue;
        }
        if item.get("consumer_app_id").and_then(|v| v.as_i64()) != Some(32470) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
        else {
            continue;
        };
        let released = item
            .get("time_updated")
            .and_then(|v| v.as_i64())
            .filter(|s| *s > 0 && *s <= 253_402_300_799)
            .and_then(|s| DateTime::from_timestamp(s, 0));
        result.insert(
            id.to_string(),
            WorkshopName {
                title: title.trim().into(),
                checked_at: Utc::now(),
                released_at: released,
                release_checked: true,
            },
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_response() {
        let json = r#"{"response":{"result":1,"resultcount":4,"publishedfiledetails":[
            {"publishedfileid":"123456","result":1,"consumer_app_id":32470,"title":" Steam fleet title ","time_updated":1767355200},
            {"publishedfileid":"222","result":9},
            {"publishedfileid":"333","result":1,"consumer_app_id":440,"title":"Other game"},
            {"publishedfileid":"999","result":1,"consumer_app_id":32470,"title":"Not requested"}]}}"#;
        let requested = vec!["123456".to_string(), "222".into(), "333".into()];
        let parsed = parse_details(json, &requested).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed["123456"].title, "Steam fleet title");
        assert_eq!(
            parsed["123456"].released_at,
            DateTime::from_timestamp(1_767_355_200, 0)
        );
        let undated = parse_details(&json.replace("1767355200", "-1"), &requested).unwrap();
        assert_eq!(undated["123456"].released_at, None);
    }

    #[test]
    fn reads_dotnet_cache() {
        let dir = std::env::temp_dir().join(format!("emm-ws-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("workshop-names.json");
        std::fs::write(&file, r#"{"123":{"Title":"Fleet","CheckedAt":"2026-01-01T10:00:00.1234567+00:00","ReleasedAt":"2026-01-02T12:00:00+00:00","ReleaseChecked":true},"bad":{"Title":"x","CheckedAt":"2026-01-01T10:00:00+00:00"}}"#).unwrap();
        let names = WorkshopNames::load(file);
        assert_eq!(names.cached_title("123").as_deref(), Some("Fleet"));
        assert_eq!(names.cached_title("bad"), None);
    }
}
