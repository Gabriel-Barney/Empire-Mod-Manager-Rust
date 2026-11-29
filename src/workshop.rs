//! Workshop titles and update dates from Steam's public GetPublishedFileDetails API.
//!
//! The cache keeps an entry for a day once Steam reported its update date, and a
//! failed or unanswered ID is not asked for again for five minutes. Lookups go
//! out in batches of at most 100 IDs.

use crate::model::Mod;
use crate::util;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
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

const ENDPOINT: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const BATCH: usize = 100;

fn time_to_live() -> Duration {
    Duration::days(1)
}

fn retry_after() -> Duration {
    Duration::minutes(5)
}

/// Why a lookup produced no response body.
enum TransportError {
    TimedOut,
    Failed(String),
}

/// Posting a lookup form to Steam.
trait Transport: Send + Sync {
    fn post(&self, fields: &[(String, String)]) -> Result<String, TransportError>;
}

struct SteamTransport(ureq::Agent);

impl Transport for SteamTransport {
    fn post(&self, fields: &[(String, String)]) -> Result<String, TransportError> {
        let form: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let failed = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => TransportError::TimedOut,
            other => TransportError::Failed(other.to_string()),
        };
        self.0
            .post(ENDPOINT)
            .send_form(form)
            .map_err(failed)?
            .body_mut()
            .read_to_string()
            .map_err(failed)
    }
}

trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

pub struct WorkshopNames {
    path: PathBuf,
    gate: Mutex<()>,
    attempted: Mutex<HashMap<String, DateTime<Utc>>>,
    cache: Mutex<BTreeMap<String, WorkshopName>>,
    transport: Box<dyn Transport>,
    clock: Box<dyn Clock>,
}

impl WorkshopNames {
    /// Optional cache: a failed read never prevents opening the manager.
    pub fn load(path: PathBuf) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .https_only(true)
            .build()
            .into();
        Self::with(path, Box::new(SteamTransport(agent)), Box::new(SystemClock))
    }

    fn with(path: PathBuf, transport: Box<dyn Transport>, clock: Box<dyn Clock>) -> Self {
        let cache = util::read_text(&path)
            .ok()
            .map(|text| parse_cache(&text))
            .unwrap_or_default();
        Self {
            path,
            gate: Mutex::new(()),
            attempted: Mutex::new(HashMap::new()),
            cache: Mutex::new(cache),
            transport,
            clock,
        }
    }

    /// Cached metadata for one Workshop ID, with the title trimmed.
    pub fn lookup(&self, id: &str) -> Option<WorkshopName> {
        let cache = self.cache.lock().unwrap();
        cache.get(id.trim()).map(|entry| WorkshopName {
            title: entry.title.trim().to_string(),
            ..entry.clone()
        })
    }

    /// Apply cached titles and dates to Workshop mods (used by `--refresh-workshop`).
    pub fn apply(&self, mods: &mut [Mod]) {
        for m in mods.iter_mut().filter(|m| m.is_workshop()) {
            if let Some(entry) = self.lookup(&m.workshop_id) {
                m.name = entry.title;
                m.workshop_updated_utc = entry.released_at;
                m.workshop_details_loaded = entry.release_checked;
            }
        }
    }

    /// IDs whose cache entry is missing, expired or has no checked date, and that
    /// were not attempted within the retry window.
    fn pending(&self, ids: &[String], now: DateTime<Utc>) -> Vec<String> {
        let cache = self.cache.lock().unwrap();
        let attempted = self.attempted.lock().unwrap();
        let mut seen = HashSet::new();
        ids.iter()
            .filter(|id| util::is_digits(id) && seen.insert((*id).clone()))
            .filter(|id| {
                cache
                    .get(*id)
                    .is_none_or(|v| !v.release_checked || now - v.checked_at > time_to_live())
                    && attempted
                        .get(*id)
                        .is_none_or(|last| now - *last > retry_after())
            })
            .cloned()
            .collect()
    }

    /// Refresh stale or missing entries. Returns a warning when the lookup failed;
    /// cached metadata stays available either way.
    pub fn refresh(&self, ids: &[String]) -> Option<String> {
        let _gate = self.gate.lock().unwrap();
        let now = self.clock.now();
        let pending = self.pending(ids, now);
        for batch in pending.chunks(BATCH) {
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
            let body = match self.transport.post(&fields) {
                Ok(body) => body,
                Err(TransportError::TimedOut) => {
                    return Some(
                        "Workshop lookup timed out. Cached and local names are still available."
                            .into(),
                    );
                }
                Err(TransportError::Failed(e)) => {
                    return Some(format!("Workshop names could not be refreshed: {e}"));
                }
            };
            let titles = match parse_details(&body, batch, now) {
                Ok(titles) => titles,
                Err(e) => return Some(format!("Workshop names could not be refreshed: {e}")),
            };
            let mut cache = self.cache.lock().unwrap();
            if titles.is_empty() {
                continue;
            }
            cache.extend(titles.clone());
            // Another copy of the program may have saved titles meanwhile: merge
            // under the file's lock, keeping whichever entry was checked last.
            let mut stored = None;
            let saved = crate::storage::update_json(&self.path, |current| {
                let mut merged = current.map(|text| parse_cache(&text)).unwrap_or_default();
                for (id, name) in cache.iter() {
                    let newer = merged
                        .get(id)
                        .is_none_or(|on_disk| on_disk.checked_at <= name.checked_at);
                    if newer || titles.contains_key(id) {
                        merged.insert(id.clone(), name.clone());
                    }
                }
                stored = Some(merged.clone());
                merged
            });
            if let Some(merged) = stored {
                *cache = merged;
            }
            if let Err(e) = saved {
                return Some(format!("Workshop names could not be refreshed: {e}"));
            }
        }
        None
    }
}

/// Usable entries of a saved cache; malformed entries and non-numeric IDs are skipped.
fn parse_cache(text: &str) -> BTreeMap<String, WorkshopName> {
    serde_json::from_str::<BTreeMap<String, serde_json::Value>>(text)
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
        .unwrap_or_default()
}

/// Parse a GetPublishedFileDetails response, keeping only requested, available
/// Empire at War (app 32470) entries, stamped as checked at `now`.
fn parse_details(
    json: &str,
    requested: &[String],
    now: DateTime<Utc>,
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
        if item.get("consumer_app_id").and_then(|v| v.as_u64())
            != Some(crate::game::STEAM_APP_ID.into())
        {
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
                checked_at: now,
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
    use std::sync::Arc;

    /// Answers lookups from a fixed catalog of titles, recording each request.
    #[derive(Default)]
    struct FakeSteam {
        titles: Mutex<HashMap<String, String>>,
        requests: Mutex<Vec<Vec<String>>>,
        /// Fail every request: `Some(true)` times out, `Some(false)` errors.
        failing: Mutex<Option<bool>>,
        /// A raw body returned instead of a generated one.
        body: Mutex<Option<String>>,
    }

    impl Transport for Arc<FakeSteam> {
        fn post(&self, fields: &[(String, String)]) -> Result<String, TransportError> {
            let ids: Vec<String> = fields
                .iter()
                .filter(|(k, _)| k.starts_with("publishedfileids["))
                .map(|(_, v)| v.clone())
                .collect();
            assert_eq!(fields[0], ("itemcount".into(), ids.len().to_string()));
            self.requests.lock().unwrap().push(ids.clone());
            match *self.failing.lock().unwrap() {
                Some(true) => return Err(TransportError::TimedOut),
                Some(false) => return Err(TransportError::Failed("offline".into())),
                None => {}
            }
            if let Some(body) = self.body.lock().unwrap().clone() {
                return Ok(body);
            }
            let titles = self.titles.lock().unwrap();
            let items: Vec<String> = ids
                .iter()
                .filter_map(|id| {
                    titles.get(id).map(|t| {
                        format!(
                            r#"{{"publishedfileid":"{id}","result":1,"consumer_app_id":32470,"title":"{t}","time_updated":1767355200}}"#
                        )
                    })
                })
                .collect();
            Ok(format!(
                r#"{{"response":{{"publishedfiledetails":[{}]}}}}"#,
                items.join(",")
            ))
        }
    }

    struct FakeClock(Arc<Mutex<DateTime<Utc>>>);

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }

    struct Fixture {
        dir: PathBuf,
        steam: Arc<FakeSteam>,
        time: Arc<Mutex<DateTime<Utc>>>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("emm-ws-{}", util::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self {
                dir,
                steam: Arc::default(),
                time: Arc::new(Mutex::new(
                    "2026-03-01T12:00:00Z".parse::<DateTime<Utc>>().unwrap(),
                )),
            }
        }
        fn file(&self) -> PathBuf {
            self.dir.join("workshop-names.json")
        }
        fn names(&self) -> WorkshopNames {
            WorkshopNames::with(
                self.file(),
                Box::new(self.steam.clone()),
                Box::new(FakeClock(self.time.clone())),
            )
        }
        fn title(&self, id: &str, title: &str) {
            self.steam
                .titles
                .lock()
                .unwrap()
                .insert(id.into(), title.into());
        }
        fn advance(&self, by: Duration) {
            *self.time.lock().unwrap() += by;
        }
        fn requests(&self) -> Vec<Vec<String>> {
            self.steam.requests.lock().unwrap().clone()
        }
        fn now(&self) -> DateTime<Utc> {
            *self.time.lock().unwrap()
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn two_programs_refreshing_one_cache_keep_both_results() {
        let f = Fixture::new();
        f.title("111", "First");
        f.title("222", "Second");
        let first = f.names();
        let second = f.names();
        assert_eq!(first.refresh(&ids(&["111"])), None);
        assert_eq!(second.refresh(&ids(&["222"])), None);
        let saved = parse_cache(&util::read_text(&f.file()).unwrap());
        assert_eq!(saved.keys().collect::<Vec<_>>(), ["111", "222"]);
        assert_eq!(
            second.lookup("111").unwrap().title,
            "First",
            "merged into memory"
        );
        let reopened = f.names();
        assert_eq!(reopened.lookup("111").unwrap().title, "First");
        assert_eq!(reopened.lookup("222").unwrap().title, "Second");
    }

    #[test]
    fn filters_response() {
        let json = r#"{"response":{"result":1,"resultcount":4,"publishedfiledetails":[
            {"publishedfileid":"123456","result":1,"consumer_app_id":32470,"title":" Steam fleet title ","time_updated":1767355200},
            {"publishedfileid":"222","result":9},
            {"publishedfileid":"333","result":1,"consumer_app_id":440,"title":"Other game"},
            {"publishedfileid":"999","result":1,"consumer_app_id":32470,"title":"Not requested"}]}}"#;
        let f = Fixture::new();
        f.title("123456", "unused");
        *f.steam.body.lock().unwrap() = Some(json.into());
        let names = f.names();
        assert_eq!(names.refresh(&ids(&["123456", "222", "333"])), None);
        let entry = names.lookup("123456").unwrap();
        assert_eq!(entry.title, "Steam fleet title");
        assert_eq!(
            entry.released_at,
            DateTime::from_timestamp(1_767_355_200, 0)
        );
        assert_eq!(entry.checked_at, f.now(), "stamped by the refresh");
        assert!(names.lookup("222").is_none() && names.lookup("333").is_none());
        assert!(names.lookup("999").is_none(), "unrequested IDs are ignored");
        let undated = Fixture::new();
        *undated.steam.body.lock().unwrap() = Some(json.replace("1767355200", "-1"));
        let names = undated.names();
        names.refresh(&ids(&["123456"]));
        assert_eq!(names.lookup("123456").unwrap().released_at, None);
    }

    #[test]
    fn reads_dotnet_cache() {
        let f = Fixture::new();
        std::fs::write(f.file(), r#"{"123":{"Title":"Fleet","CheckedAt":"2026-01-01T10:00:00.1234567+00:00","ReleasedAt":"2026-01-02T12:00:00+00:00","ReleaseChecked":true},"bad":{"Title":"x","CheckedAt":"2026-01-01T10:00:00+00:00"},"5":{"Title":"  "}}"#).unwrap();
        let names = f.names();
        assert_eq!(names.lookup("123").unwrap().title, "Fleet");
        assert!(names.lookup("bad").is_none());
        assert!(
            names.lookup("5").is_none(),
            "blank and incomplete entries are dropped"
        );
    }

    #[test]
    fn warm_entries_are_reused_and_expired_ones_refreshed() {
        let f = Fixture::new();
        f.title("1", "First");
        let names = f.names();
        assert_eq!(names.refresh(&ids(&["1"])), None);
        assert_eq!(f.requests(), [ids(&["1"])]);
        // A warm entry within a day is not requested again, even after a restart.
        f.advance(Duration::hours(23));
        let reloaded = f.names();
        assert_eq!(
            reloaded.lookup("1").unwrap().title,
            "First",
            "round trip through the file"
        );
        assert_eq!(reloaded.refresh(&ids(&["1"])), None);
        assert_eq!(f.requests().len(), 1);
        // After 24 hours it is refreshed and restamped.
        f.advance(Duration::hours(2));
        f.title("1", "Renamed");
        assert_eq!(reloaded.refresh(&ids(&["1"])), None);
        assert_eq!(f.requests().len(), 2);
        let entry = reloaded.lookup("1").unwrap();
        assert_eq!(
            (entry.title.as_str(), entry.checked_at),
            ("Renamed", f.now())
        );
    }

    #[test]
    fn legacy_unchecked_entries_are_refreshed() {
        let f = Fixture::new();
        // Written before release dates were checked: fresh, but without a date.
        std::fs::write(
            f.file(),
            r#"{"7":{"Title":"Old","CheckedAt":"2026-03-01T11:59:00Z"}}"#,
        )
        .unwrap();
        f.title("7", "Old");
        let names = f.names();
        assert!(!names.lookup("7").unwrap().release_checked);
        names.refresh(&ids(&["7"]));
        assert_eq!(f.requests(), [ids(&["7"])]);
        let entry = names.lookup("7").unwrap();
        assert!(entry.release_checked && entry.released_at.is_some());
    }

    #[test]
    fn missing_ids_wait_five_minutes_before_retrying() {
        let f = Fixture::new();
        f.title("1", "Known");
        let names = f.names();
        // "2" is absent from the response (a partial answer).
        assert_eq!(names.refresh(&ids(&["1", "2"])), None);
        assert!(names.lookup("2").is_none());
        assert_eq!(names.lookup("1").unwrap().title, "Known");
        f.advance(Duration::minutes(4));
        names.refresh(&ids(&["1", "2"]));
        assert_eq!(f.requests().len(), 1, "inside the retry window");
        f.advance(Duration::minutes(2));
        names.refresh(&ids(&["1", "2"]));
        assert_eq!(f.requests()[1], ids(&["2"]), "only the missing ID");
    }

    #[test]
    fn requests_are_deduplicated_and_batched() {
        let f = Fixture::new();
        let mut list: Vec<String> = (1..=250).map(|i| i.to_string()).collect();
        list.extend(ids(&["5", "5", "not-an-id", ""]));
        for id in &list {
            f.title(id, &format!("Mod {id}"));
        }
        let names = f.names();
        assert_eq!(names.refresh(&list), None);
        let sizes: Vec<usize> = f.requests().iter().map(Vec::len).collect();
        assert_eq!(sizes, [100, 100, 50]);
        assert_eq!(names.lookup("250").unwrap().title, "Mod 250");
    }

    #[test]
    fn failures_keep_cached_metadata_available() {
        let f = Fixture::new();
        f.title("1", "Cached");
        let names = f.names();
        names.refresh(&ids(&["1"]));
        f.advance(Duration::days(2));
        *f.steam.failing.lock().unwrap() = Some(true);
        let warning = names.refresh(&ids(&["1"])).unwrap();
        assert!(warning.contains("timed out"), "{warning}");
        assert_eq!(names.lookup("1").unwrap().title, "Cached", "offline reuse");
        f.advance(Duration::minutes(6));
        *f.steam.failing.lock().unwrap() = Some(false);
        let warning = names.refresh(&ids(&["1"])).unwrap();
        assert!(warning.contains("offline"), "{warning}");
        f.advance(Duration::minutes(6));
        *f.steam.failing.lock().unwrap() = None;
        *f.steam.body.lock().unwrap() = Some("{\"unexpected\":true}".into());
        let warning = names.refresh(&ids(&["1"])).unwrap();
        assert!(warning.contains("no published file details"), "{warning}");
        assert_eq!(names.lookup("1").unwrap().title, "Cached");
    }

    #[test]
    fn storage_failures_are_reported() {
        let f = Fixture::new();
        std::fs::create_dir_all(f.file().join("in-the-way")).unwrap();
        f.title("1", "Fleet");
        let names = f.names();
        let warning = names.refresh(&ids(&["1"])).unwrap();
        assert!(warning.contains("could not be refreshed"), "{warning}");
        assert_eq!(
            names.lookup("1").unwrap().title,
            "Fleet",
            "kept for this session"
        );
    }
}
