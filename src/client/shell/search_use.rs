//! What the user opened and picked, which lifts a search result
//! (openspec sidebar-search D5). The match quality is in `search_rank`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{ClientEndpointId, ClientNavigatorTarget, ClientShellState};

/// The most that opening a target lifts it.
pub(super) const MAX_USE_BOOST: f64 = 2.5;
/// The boost of the target picked for the query: over every use boost, so it
/// comes first among equal matches, and under the gaps of `search_rank`.
pub(super) const PICK_BOOST: f64 = 2.6;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HALF_LIFE: Duration = Duration::from_secs(14 * DAY.as_secs());
const PICK_LIFE: Duration = Duration::from_secs(21 * DAY.as_secs());
/// How long the focus rests on a target before leaving it counts as an open.
const OPEN_AFTER: Duration = Duration::from_secs(3);
/// A shorter query is not taken as the start of a picked one.
const PICK_START_LETTERS: usize = 3;
const MAX_TARGETS: usize = 500;
const MAX_PICKS: usize = 100;

/// A target use is counted for. `endpoint` is `ClientEndpointId::storage_key`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum UseKey {
    Space { endpoint: String, id: String },
    Pane { endpoint: String, id: String },
}

impl UseKey {
    pub(super) fn space(endpoint: &ClientEndpointId, id: &str) -> Self {
        Self::Space {
            endpoint: endpoint.storage_key(),
            id: id.to_owned(),
        }
    }

    pub(super) fn pane(endpoint: &ClientEndpointId, id: &str) -> Self {
        Self::Pane {
            endpoint: endpoint.storage_key(),
            id: id.to_owned(),
        }
    }

    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// The opens of a target, as they counted at the last one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Opens {
    score: f64,
    last: SystemTime,
}

impl Opens {
    fn score_at(self, now: SystemTime) -> f64 {
        self.score * freshness(self.last, now)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pick {
    query: String,
    key: UseKey,
    at: SystemTime,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SearchUse {
    opens: HashMap<UseKey, Opens>,
    /// Oldest first.
    picks: Vec<Pick>,
}

/// The file. Times are whole seconds since 1970.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct SavedUse {
    opens: Vec<SavedOpens>,
    picks: Vec<SavedPick>,
}

#[derive(Deserialize, Serialize)]
struct SavedOpens {
    target: UseKey,
    score: f64,
    last: u64,
}

#[derive(Deserialize, Serialize)]
struct SavedPick {
    query: String,
    target: UseKey,
    at: u64,
}

impl SearchUse {
    /// The use saved at `path`; none when the file is missing or unreadable.
    pub(super) fn load(path: &Path) -> Self {
        let saved = std::fs::read_to_string(path)
            .ok()
            .and_then(|content| serde_json::from_str::<SavedUse>(&content).ok())
            .unwrap_or_default();
        let mut loaded = Self::default();
        for open in saved.opens {
            if let Some(last) = from_unix(open.last).filter(|_| open.score > 0.0) {
                let score = open.score;
                loaded.opens.insert(open.target, Opens { score, last });
            }
        }
        for pick in saved.picks {
            if let Some(at) = from_unix(pick.at) {
                loaded.picks.push(Pick {
                    query: pick.query,
                    key: pick.target,
                    at,
                });
            }
        }
        loaded.picks.sort_by_key(|pick| pick.at);
        loaded
    }

    pub(super) fn store(&self, path: &Path) -> Result<(), String> {
        let saved = SavedUse {
            opens: self
                .opens
                .iter()
                .map(|(target, opens)| SavedOpens {
                    target: target.clone(),
                    score: opens.score,
                    last: unix(opens.last),
                })
                .collect(),
            picks: self
                .picks
                .iter()
                .map(|pick| SavedPick {
                    query: pick.query.clone(),
                    target: pick.key.clone(),
                    at: unix(pick.at),
                })
                .collect(),
        };
        super::preferences::replace_state_file(path, &saved)
    }

    /// Counts an open of `key`.
    pub(super) fn opened(&mut self, key: UseKey, now: SystemTime) {
        let before = self
            .opens
            .get(&key)
            .map_or(0.0, |opens| opens.score_at(now));
        self.opens.insert(
            key,
            Opens {
                score: before + 1.0,
                last: now,
            },
        );
        while self.opens.len() > MAX_TARGETS {
            let lowest = self
                .opens
                .iter()
                .min_by(|(_, left), (_, right)| left.score_at(now).total_cmp(&right.score_at(now)))
                .map(|(key, _)| key.clone());
            let Some(lowest) = lowest else { break };
            self.opens.remove(&lowest);
        }
    }

    /// Remembers that `query` led to `key`, in place of the target of the
    /// same kind it led to before.
    pub(super) fn picked(&mut self, query: &str, key: UseKey, now: SystemTime) {
        let query = normalized(query);
        if query.is_empty() {
            return;
        }
        self.picks.retain(|pick| {
            age(pick.at, now) <= PICK_LIFE && !(pick.query == query && pick.key.same_kind(&key))
        });
        self.picks.push(Pick {
            query,
            key,
            at: now,
        });
        let over = self.picks.len().saturating_sub(MAX_PICKS);
        self.picks.drain(..over);
    }

    /// What use makes of a match of `key`: `PICK_BOOST` for the target last
    /// picked for `query`, else from 1 (never opened) to `MAX_USE_BOOST`.
    pub(super) fn boost(&self, query: &str, key: &UseKey, now: SystemTime) -> f64 {
        if self.pick_for(&normalized(query), key, now) == Some(key) {
            return PICK_BOOST;
        }
        let Some(opens) = self.opens.get(key) else {
            return 1.0;
        };
        let recency = freshness(opens.last, now);
        (1.0 + recency + 0.5 * (1.0 + opens.score_at(now)).log2()).min(MAX_USE_BOOST)
    }

    /// The target of `key`'s kind last picked for `query`, or else for a
    /// query that starts with it.
    fn pick_for(&self, query: &str, key: &UseKey, now: SystemTime) -> Option<&UseKey> {
        let newest = |matches: &dyn Fn(&str) -> bool| {
            self.picks
                .iter()
                .rev()
                .find(|pick| {
                    pick.key.same_kind(key)
                        && age(pick.at, now) <= PICK_LIFE
                        && matches(&pick.query)
                })
                .map(|pick| &pick.key)
        };
        newest(&|picked| picked == query).or_else(|| {
            (query.chars().count() >= PICK_START_LETTERS)
                .then(|| newest(&|picked| picked.starts_with(query)))
                .flatten()
        })
    }
}

/// The use as it was when a search opened: its results keep their order while
/// it is open, and drawing them reads no clock and no file.
#[derive(Clone, Debug)]
pub(super) struct SearchUseAt {
    uses: SearchUse,
    now: SystemTime,
}

impl Default for SearchUseAt {
    fn default() -> Self {
        Self {
            uses: SearchUse::default(),
            now: UNIX_EPOCH,
        }
    }
}

impl SearchUseAt {
    pub(super) fn boost(&self, query: &str, key: &UseKey) -> f64 {
        self.uses.boost(query, key, self.now)
    }
}

/// The space and the pane the focus rests on, and since when.
#[derive(Debug, Default)]
pub(super) struct FocusRest {
    space: Option<Rest>,
    pane: Option<Rest>,
}

#[derive(Debug)]
struct Rest {
    endpoint_id: ClientEndpointId,
    id: String,
    since: SystemTime,
}

impl Rest {
    /// Moves `rest` to the target `id`. Returns the one it left, when the
    /// focus was there long enough to count.
    fn move_to(
        rest: &mut Option<Self>,
        endpoint_id: &ClientEndpointId,
        id: Option<&str>,
        now: SystemTime,
    ) -> Option<Self> {
        let stays = match (rest.as_ref(), id) {
            (Some(rest), Some(id)) => rest.id == id && &rest.endpoint_id == endpoint_id,
            (None, None) => true,
            _ => false,
        };
        if stays {
            return None;
        }
        let next = id.map(|id| Self {
            endpoint_id: endpoint_id.clone(),
            id: id.to_owned(),
            since: now,
        });
        std::mem::replace(rest, next).filter(|left| age(left.since, now) >= OPEN_AFTER)
    }
}

impl ClientShellState {
    pub(super) fn search_use_now(&self) -> SearchUseAt {
        SearchUseAt {
            uses: self.search_use.clone(),
            now: SystemTime::now(),
        }
    }

    /// Follows the focus of the active endpoint, and counts an open of what
    /// it left. Called with every snapshot: it does nothing while the focus
    /// stays, and writes only when it counted.
    pub(super) fn track_focus_use(&mut self, now: SystemTime) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let endpoint_id = &self.active_endpoint_id;
        let rest = &mut self.focus_rest;
        let space = snapshot.focused_workspace_id.as_deref();
        let pane = snapshot.focused_pane_id.as_deref();
        let space = Rest::move_to(&mut rest.space, endpoint_id, space, now)
            .map(|left| UseKey::space(&left.endpoint_id, &left.id));
        let pane = Rest::move_to(&mut rest.pane, endpoint_id, pane, now)
            .map(|left| UseKey::pane(&left.endpoint_id, &left.id));
        if space.is_none() && pane.is_none() {
            return;
        }
        for key in space.into_iter().chain(pane) {
            self.search_use.opened(key, now);
        }
        self.persist_search_use();
    }

    /// Remembers that `query` led to `target`: to a pane and, with it, to the
    /// pane's space, so that a list of spaces learns from it too.
    pub(super) fn record_search_pick(
        &mut self,
        query: &str,
        target: &ClientNavigatorTarget,
        now: SystemTime,
    ) {
        // Who is blocked now says nothing about who will be next time.
        let (_, query) = super::state_words::StateWords::split(query);
        let query = query.as_str();
        if normalized(query).is_empty() {
            return;
        }
        match target {
            ClientNavigatorTarget::Workspace {
                endpoint_id,
                workspace_id,
            } => self
                .search_use
                .picked(query, UseKey::space(endpoint_id, workspace_id), now),
            ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id,
            } => {
                let space = self
                    .endpoints
                    .iter()
                    .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
                    .and_then(|endpoint| endpoint.snapshot.as_deref())
                    .and_then(|snapshot| {
                        snapshot.panes.iter().find(|pane| &pane.pane_id == pane_id)
                    })
                    .map(|pane| UseKey::space(endpoint_id, &pane.workspace_id));
                if let Some(space) = space {
                    self.search_use.picked(query, space, now);
                }
                self.search_use
                    .picked(query, UseKey::pane(endpoint_id, pane_id), now);
            }
            ClientNavigatorTarget::Machine { .. } | ClientNavigatorTarget::ClearLink => return,
        }
        self.persist_search_use();
    }

    fn persist_search_use(&self) {
        let Some(preferences) = self.config.preferences_path.as_deref() else {
            return;
        };
        if let Err(error) = self.search_use.store(&path_beside(preferences)) {
            tracing::warn!(%error, "failed to store the search use");
        }
    }
}

/// The use file that goes with a chrome preferences file. Those are one per
/// server, as ids are: two servers can both have a space `w1`.
pub(super) fn path_beside(preferences: &Path) -> PathBuf {
    preferences.with_extension("search-use.json")
}

fn normalized(query: &str) -> String {
    super::search_rank::folded_words(query).join(" ")
}

/// 1 now, half as much every `HALF_LIFE`.
fn freshness(at: SystemTime, now: SystemTime) -> f64 {
    0.5f64.powf(age(at, now).as_secs_f64() / HALF_LIFE.as_secs_f64())
}

/// Zero when `at` is later: the clock was set back.
fn age(at: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(at).unwrap_or_default()
}

fn unix(at: SystemTime) -> u64 {
    age(UNIX_EPOCH, at).as_secs()
}

fn from_unix(seconds: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Duration = Duration::from_secs(1_000_000_000);

    fn now() -> SystemTime {
        UNIX_EPOCH + START
    }

    fn days(count: u32) -> Duration {
        DAY * count
    }

    fn space(id: &str) -> UseKey {
        UseKey::space(&ClientEndpointId::Local, id)
    }

    fn pane(id: &str) -> UseKey {
        UseKey::pane(&ClientEndpointId::Local, id)
    }

    fn close(left: f64, right: f64) {
        assert!((left - right).abs() < 1e-9, "{left} is not {right}");
    }

    #[test]
    fn the_boost_is_one_plus_recency_plus_half_the_log_of_the_opens() {
        let mut uses = SearchUse::default();
        close(uses.boost("a", &space("w1"), now()), 1.0);
        uses.opened(space("w1"), now());
        // 1 + 1 + 0.5 * log2(2)
        close(uses.boost("a", &space("w1"), now()), 2.5);
        close(uses.boost("a", &space("w2"), now()), 1.0);
        close(uses.boost("a", &pane("w1"), now()), 1.0);
        close(
            uses.boost(
                "a",
                &UseKey::Space {
                    endpoint: "ssh:other".into(),
                    id: "w1".into(),
                },
                now(),
            ),
            1.0,
        );
    }

    #[test]
    fn recency_and_opens_halve_every_14_days() {
        let mut uses = SearchUse::default();
        uses.opened(space("w1"), now());
        close(
            uses.boost("a", &space("w1"), now() + days(14)),
            1.0 + 0.5 + 0.5 * 1.5f64.log2(),
        );
        close(
            uses.boost("a", &space("w1"), now() + days(28)),
            1.0 + 0.25 + 0.5 * 1.25f64.log2(),
        );
        // A second open adds one to what is left of the first.
        uses.opened(space("w1"), now() + days(14));
        close(
            uses.boost("a", &space("w1"), now() + days(28)),
            1.0 + 0.5 + 0.5 * 1.75f64.log2(),
        );
    }

    #[test]
    fn the_boost_of_opens_is_capped() {
        let mut uses = SearchUse::default();
        for _ in 0..200 {
            uses.opened(space("w1"), now());
        }
        close(uses.boost("a", &space("w1"), now()), MAX_USE_BOOST);
        // A clock set back does not lift it over the cap.
        close(uses.boost("a", &space("w1"), now() - days(90)), 2.5);
    }

    #[test]
    fn a_pick_leads_for_21_days_for_its_query_and_its_start() {
        let mut uses = SearchUse::default();
        uses.opened(space("w2"), now());
        uses.picked("  Herdr   Core ", space("w1"), now());
        for (query, leads) in [
            ("herdr core", true),
            ("HERDR CORE", true),
            ("herdr c", true),
            ("her", true),
            ("he", false),
            ("herdr core x", false),
            ("core", false),
            ("", false),
        ] {
            let picked = uses.boost(query, &space("w1"), now());
            let opened = uses.boost(query, &space("w2"), now());
            assert_eq!(picked > opened, leads, "{query:?}");
        }
        close(
            uses.boost("herdr core", &space("w1"), now() + days(21)),
            PICK_BOOST,
        );
        close(
            uses.boost("herdr core", &space("w1"), now() + days(22)),
            1.0,
        );
    }

    #[test]
    fn a_short_query_leads_when_it_was_picked_itself() {
        let mut uses = SearchUse::default();
        uses.picked("h", space("w1"), now());
        close(uses.boost("h", &space("w1"), now()), PICK_BOOST);
    }

    #[test]
    fn the_last_pick_of_a_query_replaces_the_one_before() {
        let mut uses = SearchUse::default();
        uses.picked("core", space("w1"), now());
        uses.picked("core", pane("p1"), now());
        uses.picked("core", space("w2"), now());
        close(uses.boost("core", &space("w1"), now()), 1.0);
        close(uses.boost("core", &space("w2"), now()), PICK_BOOST);
        close(uses.boost("core", &pane("p1"), now()), PICK_BOOST);
        // The query itself goes before a newer one that starts with it.
        uses.picked("core api", space("w3"), now());
        close(uses.boost("core", &space("w2"), now()), PICK_BOOST);
        close(uses.boost("cor", &space("w3"), now()), PICK_BOOST);
        close(uses.boost("cor", &space("w2"), now()), 1.0);
    }

    #[test]
    fn a_query_without_words_is_not_a_pick() {
        let mut uses = SearchUse::default();
        uses.picked("  ", space("w1"), now());
        assert_eq!(uses, SearchUse::default());
    }

    #[test]
    fn the_lowest_scores_go_when_there_are_too_many() {
        let mut uses = SearchUse::default();
        uses.opened(space("old"), now() - days(60));
        uses.opened(space("often"), now() - days(60));
        for _ in 0..200 {
            uses.opened(space("often"), now() - days(60));
        }
        for index in 0..MAX_TARGETS - 1 {
            uses.opened(space(&format!("w{index}")), now());
        }
        assert_eq!(uses.opens.len(), MAX_TARGETS);
        assert!(!uses.opens.contains_key(&space("old")));
        assert!(uses.opens.contains_key(&space("often")));

        for index in 0..=MAX_PICKS {
            uses.picked(&format!("query {index}"), space("w1"), now());
        }
        assert_eq!(uses.picks.len(), MAX_PICKS);
        assert_eq!(uses.picks[0].query, "query 1");
        // Picks past their time go with the next one.
        uses.picked("later", space("w1"), now() + days(30));
        assert_eq!(uses.picks.len(), 1);
    }

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "herdr-search-use-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn the_file_round_trips_and_only_its_user_reads_it() {
        let path = temp_file("round-trip");
        let mut uses = SearchUse::default();
        uses.opened(space("w1"), now());
        uses.opened(pane("p1"), now() + days(1));
        uses.picked("core", pane("p1"), now() + days(2));
        for _ in 0..2 {
            uses.store(&path).expect("store the use");
            assert_eq!(SearchUse::load(&path), uses);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_file(path).expect("remove the use");
    }

    #[test]
    fn a_missing_or_broken_file_is_an_empty_one() {
        let path = temp_file("broken");
        assert_eq!(SearchUse::load(&path), SearchUse::default());
        let entry = r#""target":{"kind":"space","endpoint":"local","id":"w1"}"#;
        for content in [
            String::new(),
            "not json".to_owned(),
            "[]".to_owned(),
            r#"{"opens":[{"target":1}]}"#.to_owned(),
            format!(r#"{{"opens":[{{{entry},"score":-3.0,"last":1}}]}}"#),
            format!(
                r#"{{"opens":[{{{entry},"score":1.0,"last":{}}}]}}"#,
                u64::MAX
            ),
        ] {
            std::fs::write(&path, &content).expect("write the file");
            assert_eq!(SearchUse::load(&path), SearchUse::default(), "{content}");
        }
        std::fs::remove_file(path).expect("remove the file");
    }

    #[test]
    fn each_chrome_preferences_file_has_its_own_use_file() {
        assert_eq!(
            path_beside(Path::new("state/local-1.json")),
            Path::new("state/local-1.search-use.json")
        );
    }
}
