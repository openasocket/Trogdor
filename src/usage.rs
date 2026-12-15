//! Incremental, bounded read-only transcript accounting. Cached records contain metrics only.
use crate::{
    analytics::{DAY, DailyRollup, MAX_HISTORY_DAYS, Sample, Tokens},
    profiles,
};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::PathBuf,
    time::SystemTime,
};
const MAX_LINE: usize = 1024 * 1024;
const MAX_FILES: usize = 12_288;
const MAX_FILES_PER_PROVIDER: usize = 4_096;
const MAX_DIR_ENTRIES_PER_SOURCE: usize = 50_000;
const MAX_SAMPLES: usize = 12_000;
const MAX_ROLLED_SESSIONS: usize = 1_024;
const MAX_COLD_DEDUP: usize = 2_048;
const SAMPLE_BUDGET: usize = 100_000;
const READ_BUDGET: u64 = 128 * 1024 * 1024;
const MIN_REDIST_CHUNK: u64 = 64 * 1024;

/// Fast zero-dependency byte-slice containment using first-byte jump.
#[inline]
fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let Some(&first) = needle.first() else {
        return true;
    };
    let nlen = needle.len();
    if haystack.len() < nlen {
        return false;
    }
    let last = haystack.len() - nlen;
    let mut i = 0;
    while i <= last {
        let Some(rel) = haystack[i..=last].iter().position(|&b| b == first) else {
            return false;
        };
        let pos = i + rel;
        if &haystack[pos..pos + nlen] == needle {
            return true;
        }
        i = pos + 1;
    }
    false
}

/// Provider-scoped fast byte pre-filter so irrelevant JSONL lines skip serde_json parsing.
#[inline]
fn line_relevant_for_provider(harness: &str, line: &[u8]) -> bool {
    match harness {
        "claude" => contains_bytes(line, b"usage") || contains_bytes(line, b"accountUuid"),
        "codex" => {
            contains_bytes(line, b"token_count")
                || contains_bytes(line, b"turn_context")
                || contains_bytes(line, b"session_meta")
        }
        "grok" => contains_bytes(line, b"turn_completed") && contains_bytes(line, b"usage"),
        "antigravity" => contains_bytes(line, b"PLANNER_RESPONSE"),
        _ => {
            contains_bytes(line, b"usage")
                || contains_bytes(line, b"token_count")
                || contains_bytes(line, b"turn_context")
                || contains_bytes(line, b"session_meta")
        }
    }
}

/// Depth-bounded zero-allocation check for a string marker inside a parsed JSON Value.
fn value_contains_str(v: &Value, needle: &str, depth: u8) -> bool {
    if depth > 8 {
        return false;
    }
    match v {
        Value::String(s) => s.contains(needle),
        Value::Array(arr) => arr.iter().any(|x| value_contains_str(x, needle, depth + 1)),
        Value::Object(map) => map
            .iter()
            .any(|(k, val)| k.contains(needle) || value_contains_str(val, needle, depth + 1)),
        _ => false,
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Limit {
    pub label: String,
    pub used_pct: f64,
    pub reset_at: Option<i64>,
    pub observed_at: i64,
    #[serde(default)]
    pub local_budget: bool,
    /// A failed refresh may retain a previous percentage, but cannot renew its freshness.
    #[serde(default)]
    pub unconfirmed: bool,
}
impl Limit {
    pub fn fresh(&self, now: i64) -> bool {
        !self.unconfirmed
            && self.observed_at > 0
            && self.observed_at <= now
            && now.saturating_sub(self.observed_at) <= 120_000
            && self.reset_at.is_none_or(|reset| reset > now)
    }
}
#[derive(Default)]
struct Parsed {
    offset: u64,
    len: u64,
    modified: Option<SystemTime>,
    identity: u64,
    prior: [u64; 5],
    model: String,
    session: String,
    account_uuid: Option<String>,
    samples: BTreeMap<String, Sample>,
    daily_rollups: BTreeMap<i64, DailyRollup>,
    rolled_sessions: BTreeSet<(i64, String)>,
    cold_dedup: BTreeMap<String, Tokens>,
    limits: Vec<Limit>,
    bad: bool,
    partial_line: Vec<u8>,
    partial_line_offset: u64,
    skipping_oversized_line: bool,
    capacity: usize,
}
type Inventory = Vec<(PathBuf, (String, BTreeSet<String>, SystemTime))>;
#[derive(Default)]
pub struct Scanner {
    checked: BTreeMap<String, i64>,
    last_partial: BTreeSet<String>,
    files: BTreeMap<PathBuf, Parsed>,
    inventory: Inventory,
    inventory_sources: Vec<Source>,
    inventory_partial: BTreeSet<String>,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    pub root: PathBuf,
    pub harness: String,
    pub accounts: Vec<String>,
}
pub type AccountUuidRollup = (
    String,
    std::sync::Arc<Vec<String>>,
    String,
    i64,
    DailyRollup,
);

pub struct Scan {
    pub refreshed_at: BTreeMap<String, i64>,
    pub samples: Vec<(String, std::sync::Arc<Vec<String>>, Sample)>,
    pub daily_rollups: Vec<(String, std::sync::Arc<Vec<String>>, i64, DailyRollup)>,
    pub session_account_uuids: BTreeMap<String, BTreeSet<String>>,
    pub daily_rollups_by_account_uuid: Vec<AccountUuidRollup>,
    pub limits: BTreeMap<String, Vec<Limit>>,
    pub partial: BTreeSet<String>,
    pub files: usize,
    pub bytes_read: u64,
}
fn clean(s: &str, limit: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(limit).collect()
}
fn timestamp(v: &Value) -> Option<i64> {
    if let Some(s) = v.as_str() {
        return chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp_millis());
    }
    let n = v.as_i64()?;
    Some(if n > 10_000_000_000_000 {
        n / 1000
    } else if n < 10_000_000_000 {
        n.checked_mul(1000)?
    } else {
        n
    })
}
fn number(v: &Value, k: &str) -> Option<u64> {
    match v.get(k) {
        None | Some(Value::Null) => Some(0),
        Some(x) => x.as_u64().filter(|n| *n <= 1_000_000_000_000),
    }
}
fn numbers(v: &Value, keys: [&str; 5]) -> Option<[u64; 5]> {
    if !v.is_object() || !keys.iter().any(|k| v.get(*k).is_some_and(|x| !x.is_null())) {
        return None;
    }
    Some([
        number(v, keys[0])?,
        number(v, keys[1])?,
        number(v, keys[2])?,
        number(v, keys[3])?,
        number(v, keys[4])?,
    ])
}

fn grok_model_from_usage(usage: &Value) -> Option<&str> {
    usage
        .get("primaryModelId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            usage
                .get("model")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            usage
                .get("modelUsage")
                .and_then(Value::as_object)
                .and_then(|map| {
                    map.iter()
                        .max_by_key(|(_, entry)| {
                            entry
                                .get("totalTokens")
                                .and_then(Value::as_u64)
                                .or_else(|| entry.get("inputTokens").and_then(Value::as_u64))
                                .unwrap_or(0)
                        })
                        .map(|(name, _)| name.as_str())
                })
                .filter(|s| !s.is_empty())
        })
}
fn tokens(n: [u64; 5], includes_cache: bool) -> Tokens {
    Tokens {
        input: if includes_cache {
            n[0].saturating_sub(n[2])
        } else {
            n[0]
        },
        output: n[1],
        cache_read: n[2],
        cache_write: n[3],
        reasoning: n[4].min(n[1]),
    }
}
fn limit(v: &Value, at: i64) -> Option<Limit> {
    let pct = v.get("used_percent")?.as_f64()?;
    if !pct.is_finite() || pct < 0. {
        return None;
    }
    let mins = v.get("window_minutes")?.as_u64()?;
    if !(1..=525600).contains(&mins) {
        return None;
    }
    Some(Limit {
        label: match mins {
            300 => "5-hour allowance".into(),
            10080 => "Weekly allowance".into(),
            1440 => "Daily allowance".into(),
            _ => format!("{mins}-minute allowance"),
        },
        used_pct: pct.min(100.),
        reset_at: v
            .get("resets_at")
            .and_then(crate::quota::parse_timestamp_ms),
        observed_at: at,
        local_budget: false,
        unconfirmed: false,
    })
}
impl Parsed {
    fn limit_samples(&mut self, remaining: usize) {
        self.capacity = MAX_SAMPLES.min(remaining);
        if self.samples.len() > self.capacity {
            let mut retained = 0;
            self.samples.retain(|_, _| {
                retained += 1;
                retained <= self.capacity
            });
            self.bad = true;
        }
    }
    fn line(&mut self, h: &str, v: &Value, key: String, now: i64) {
        if h == "codex" {
            if matches!(
                v.get("type").and_then(Value::as_str),
                Some("session_meta" | "turn_context")
            ) {
                if let Some(m) = v.pointer("/payload/model").and_then(Value::as_str) {
                    self.model = clean(m, 64);
                }
                if v.get("type").and_then(Value::as_str) == Some("session_meta")
                    && let Some(s) = v.pointer("/payload/id").and_then(Value::as_str)
                {
                    self.session = clean(s, 160);
                }
                return;
            }
            if v.pointer("/payload/type").and_then(Value::as_str) != Some("token_count") {
                return;
            }
            let Some(at) = v.get("timestamp").and_then(timestamp) else {
                self.bad = true;
                return;
            };
            if at > now.saturating_add(5_000) {
                self.bad = true;
                return;
            }
            if let Some(rl) = v.pointer("/payload/rate_limits") {
                let limits: Vec<_> = ["primary", "secondary"]
                    .iter()
                    .filter_map(|k| rl.get(*k).and_then(|x| limit(x, at)))
                    .collect();
                if !limits.is_empty() && self.limits.first().is_none_or(|l| l.observed_at <= at) {
                    self.limits = limits;
                }
            }
            let Some(u) = v.pointer("/payload/info/total_token_usage") else {
                return;
            };
            let Some(n) = numbers(
                u,
                [
                    "input_tokens",
                    "output_tokens",
                    "cached_input_tokens",
                    "cache_write_input_tokens",
                    "reasoning_output_tokens",
                ],
            ) else {
                self.bad = true;
                return;
            };
            // A reset is a new cumulative segment, not negative consumption.
            let reset = n[0] < self.prior[0] || n[1] < self.prior[1];
            let delta = std::array::from_fn(|i| {
                if reset {
                    n[i]
                } else {
                    n[i].saturating_sub(self.prior[i])
                }
            });
            self.prior = n;
            self.insert(key, at, tokens(delta, true), now, false);
            return;
        }
        let (ts, model, usage, names, inclusive, id) = match h {
            "claude" => {
                if let Some(s) = v.get("sessionId").and_then(Value::as_str) {
                    let cleaned = clean(s, 160);
                    if !cleaned.is_empty() {
                        self.session = cleaned;
                    }
                }
                if let Some(au) = v.get("accountUuid").and_then(Value::as_str) {
                    let cleaned = clean(au, 80);
                    if !cleaned.is_empty() {
                        self.account_uuid = Some(cleaned);
                    }
                }
                let Some(u) = v.pointer("/message/usage") else {
                    return;
                };
                let Some(id) = v.pointer("/message/id").and_then(Value::as_str) else {
                    self.bad = true;
                    return;
                };
                (
                    v.get("timestamp"),
                    v.pointer("/message/model"),
                    u,
                    [
                        "input_tokens",
                        "output_tokens",
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                        "reasoning_tokens",
                    ],
                    false,
                    id.to_string(),
                )
            }
            "grok" => {
                let Some(u) = v.pointer("/params/update/usage") else {
                    return;
                };
                if !value_contains_str(v, "turn_completed", 0) {
                    return;
                }
                (
                    v.get("timestamp_us").or_else(|| v.get("timestamp")),
                    v.pointer("/params/update/model"),
                    u,
                    [
                        "inputTokens",
                        "outputTokens",
                        "cachedReadTokens",
                        "cacheCreationTokens",
                        "reasoningTokens",
                    ],
                    true,
                    key,
                )
            }
            "antigravity" => {
                if v.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
                    return;
                }
                (
                    v.get("created_at"),
                    v.get("model"),
                    v,
                    [
                        "input_tokens",
                        "output_tokens",
                        "cache_read_tokens",
                        "cache_write_tokens",
                        "reasoning_tokens",
                    ],
                    false,
                    key,
                )
            }
            "gemini" => {
                let Some(u) = v.get("tokens") else {
                    return;
                };
                (
                    v.get("timestamp"),
                    v.get("model"),
                    u,
                    ["input", "output", "cached", "cache_write", "thoughts"],
                    true,
                    key,
                )
            }
            _ => return,
        };
        let Some(at) = ts.and_then(timestamp) else {
            self.bad = true;
            return;
        };
        if at > now.saturating_add(5_000) {
            self.bad = true;
            return;
        }
        let Some(mut n) = numbers(usage, names) else {
            self.bad = true;
            return;
        };
        if h == "claude" {
            if let Some(s) = v.get("sessionId").and_then(Value::as_str) {
                self.session = clean(s, 160);
            }
            if usage
                .get("cache_creation_input_tokens")
                .is_none_or(Value::is_null)
            {
                n[3] = usage
                    .pointer("/cache_creation/ephemeral_5m_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .saturating_add(
                        usage
                            .pointer("/cache_creation/ephemeral_1h_input_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    );
            }
            n[4] = usage
                .pointer("/output_tokens_details/thinking_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
        }
        let fallback_model = (h == "grok").then(|| grok_model_from_usage(usage));
        self.model = model
            .and_then(Value::as_str)
            .or(fallback_model.flatten())
            .map(|m| clean(m, 64))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "Unreported model".into());
        self.insert(id, at, tokens(n, inclusive), now, h == "claude");
    }
    fn grok_usage_json(&mut self, v: &Value, now: i64) {
        const GROK_KEYS: [&str; 5] = [
            "inputTokens",
            "outputTokens",
            "cachedReadTokens",
            "cacheCreationTokens",
            "reasoningTokens",
        ];
        if let Some(s) = v.get("sessionId").and_then(Value::as_str) {
            let cleaned = clean(s, 160);
            if !cleaned.is_empty() {
                self.session = cleaned;
            }
        }
        let session_model = v.get("session").and_then(grok_model_from_usage);
        let top_ts = v.get("updatedAt");
        if let Some(turns) = v.get("turns").and_then(Value::as_array)
            && !turns.is_empty()
        {
            for (i, turn) in turns.iter().take(MAX_SAMPLES).enumerate() {
                let Some(at) = turn
                    .get("endedAt")
                    .or_else(|| turn.get("updatedAt"))
                    .or(top_ts)
                    .and_then(timestamp)
                else {
                    self.bad = true;
                    continue;
                };
                if at > now.saturating_add(5_000) {
                    self.bad = true;
                    continue;
                }
                let Some(n) = numbers(turn, GROK_KEYS) else {
                    self.bad = true;
                    continue;
                };
                self.model = grok_model_from_usage(turn)
                    .or(session_model)
                    .map(|m| clean(m, 64))
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "Unreported model".into());
                let key = turn
                    .get("turnId")
                    .and_then(Value::as_str)
                    .map(|s| clean(s, 160))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("turn-{i}"));
                self.insert(key, at, tokens(n, true), now, false);
            }
            if turns.len() > MAX_SAMPLES {
                self.bad = true;
            }
            return;
        }
        if let Some(session) = v.get("session").filter(|s| s.is_object()) {
            let Some(at) = top_ts
                .or_else(|| session.get("updatedAt"))
                .and_then(timestamp)
            else {
                self.bad = true;
                return;
            };
            if at > now.saturating_add(5_000) {
                self.bad = true;
                return;
            }
            let Some(n) = numbers(session, GROK_KEYS) else {
                self.bad = true;
                return;
            };
            self.model = grok_model_from_usage(session)
                .map(|m| clean(m, 64))
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Unreported model".into());
            self.insert("session".into(), at, tokens(n, true), now, false);
        }
    }
    fn fold_into_rollup(&mut self, s: &Sample, now: i64) {
        let min_bucket = now
            .saturating_sub(MAX_HISTORY_DAYS as i64 * DAY)
            .div_euclid(DAY);
        let bucket = s.at.div_euclid(DAY);
        if bucket < min_bucket {
            return;
        }
        let new_session = if s.session.is_empty() {
            false
        } else {
            let entry = (bucket, s.session.clone());
            if self.rolled_sessions.contains(&entry) {
                false
            } else if self.rolled_sessions.len() >= MAX_ROLLED_SESSIONS {
                self.bad = true;
                false
            } else {
                self.rolled_sessions.insert(entry)
            }
        };
        self.daily_rollups
            .entry(bucket)
            .or_default()
            .fold_sample(s, new_session);
    }

    fn fold_cold_sample(&mut self, key: String, s: &Sample, now: i64, dedup: bool) {
        if !dedup {
            self.fold_into_rollup(s, now);
            return;
        }
        let min_bucket = now
            .saturating_sub(MAX_HISTORY_DAYS as i64 * DAY)
            .div_euclid(DAY);
        let bucket = s.at.div_euclid(DAY);
        if bucket < min_bucket {
            return;
        }
        if let Some(prev) = self.cold_dedup.get_mut(&key) {
            let delta = Tokens {
                input: s.tokens.input.saturating_sub(prev.input),
                output: s.tokens.output.saturating_sub(prev.output),
                cache_read: s.tokens.cache_read.saturating_sub(prev.cache_read),
                cache_write: s.tokens.cache_write.saturating_sub(prev.cache_write),
                reasoning: s.tokens.reasoning.saturating_sub(prev.reasoning),
            };
            prev.max(&s.tokens);
            if delta.total() == 0 {
                return;
            }
            self.daily_rollups
                .entry(bucket)
                .or_default()
                .fold_delta_at(s.at, &s.model, &delta, false, false);
            return;
        }
        if self.cold_dedup.len() >= MAX_COLD_DEDUP {
            self.bad = true;
            return;
        }
        self.cold_dedup.insert(key, s.tokens.clone());
        self.fold_into_rollup(s, now);
    }

    fn insert(&mut self, key: String, at: i64, tokens: Tokens, now: i64, dedup: bool) {
        if at < now.saturating_sub(MAX_HISTORY_DAYS as i64 * DAY) || tokens.total() == 0 {
            return;
        }
        let sample = Sample {
            at,
            model: if self.model.is_empty() {
                "Unreported model".into()
            } else {
                self.model.clone()
            },
            session: self.session.clone(),
            tokens,
        };
        if at < now.saturating_sub(7 * DAY) {
            // Cold tier (8d..=365d): fold directly into bounded daily rollup, zero hot sample cost.
            self.fold_cold_sample(key, &sample, now, dedup);
            return;
        }
        if self.samples.len() >= self.capacity && !self.samples.contains_key(&key) {
            self.bad = true;
            return;
        }
        if dedup && let Some(s) = self.samples.get_mut(&key) {
            s.at = s.at.max(at);
            s.tokens.max(&sample.tokens);
            return;
        }
        self.samples.insert(key, sample);
    }
}
fn identity(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ino() ^ meta.dev().rotate_left(32)
    }
    #[cfg(not(unix))]
    {
        meta.created()
            .ok()
            .and_then(|x| x.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |x| x.as_nanos() as u64)
    }
}
/// Exact O(m log m) max-min water-filling allocation of `budget` across provider sample counts.
/// Guarantees every provider receives at least `min(count, budget / m)` while summing to `<= budget`.
fn water_fill_caps(counts: &BTreeMap<String, usize>, budget: usize) -> BTreeMap<String, usize> {
    let mut ordered: Vec<(&String, usize)> = counts.iter().map(|(h, &c)| (h, c)).collect();
    ordered.sort_by_key(|&(h, c)| (c, h.as_str()));
    let total_providers = ordered.len();
    let mut rem = budget;
    let mut caps = BTreeMap::new();
    for (idx, (h, cnt)) in ordered.into_iter().enumerate() {
        let left = total_providers - idx;
        let fair = rem / left;
        let alloc = cnt.min(fair);
        caps.insert(h.clone(), alloc);
        rem = rem.saturating_sub(alloc);
    }
    caps
}

/// Round-robin interleave a provider's files across distinct account-owner buckets (each sorted
/// newest-first) so a busy account with hundreds of logs cannot evict or starve sibling accounts.
fn interleave_by_owner(mut list: Inventory) -> Inventory {
    let mut buckets: BTreeMap<BTreeSet<String>, Inventory> = BTreeMap::new();
    for entry in list.drain(..) {
        buckets.entry(entry.1.1.clone()).or_default().push(entry);
    }
    if buckets.len() <= 1 {
        let mut only = buckets.into_values().next().unwrap_or_default();
        only.sort_by(|a, b| b.1.2.cmp(&a.1.2).then_with(|| a.0.cmp(&b.0)));
        return only;
    }
    let mut queues: Vec<(SystemTime, BTreeSet<String>, std::collections::VecDeque<_>)> = buckets
        .into_iter()
        .map(|(owners, mut items)| {
            items.sort_by(|a, b| b.1.2.cmp(&a.1.2).then_with(|| a.0.cmp(&b.0)));
            let newest = items.first().map_or(SystemTime::UNIX_EPOCH, |e| e.1.2);
            (newest, owners, std::collections::VecDeque::from(items))
        })
        .collect();
    queues.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total: usize = queues.iter().map(|(_, _, q)| q.len()).sum();
    let mut out = Vec::with_capacity(total);
    while !queues.is_empty() {
        for (_, _, q) in &mut queues {
            if let Some(entry) = q.pop_front() {
                out.push(entry);
            }
        }
        queues.retain(|(_, _, q)| !q.is_empty());
    }
    out
}

/// Apply per-provider `MAX_FILES_PER_PROVIDER` caps and fair max-min water-filling across
/// providers before enforcing the global `MAX_FILES` ceiling so alphabetically earlier providers
/// can never starve later providers (`gemini`, `grok`, etc.).
fn cap_and_flatten_inventory(
    by_provider: BTreeMap<String, Inventory>,
    partial: &mut BTreeSet<String>,
) -> Inventory {
    let mut per_provider: BTreeMap<String, Inventory> = BTreeMap::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (h, list) in by_provider {
        let mut list = interleave_by_owner(list);
        if list.len() > MAX_FILES_PER_PROVIDER {
            partial.insert(h.clone());
            list.truncate(MAX_FILES_PER_PROVIDER);
        }
        counts.insert(h.clone(), list.len());
        per_provider.insert(h, list);
    }
    let caps = water_fill_caps(&counts, MAX_FILES);
    let total: usize = caps.values().sum();
    let mut flat: Inventory = Vec::with_capacity(total);
    for (h, mut list) in per_provider {
        let cap = caps.get(&h).copied().unwrap_or(0);
        if list.len() > cap {
            partial.insert(h);
            list.truncate(cap);
        }
        flat.extend(list);
    }
    flat
}

struct SliceCtx<'a> {
    now: i64,
    sample_cap: usize,
    line_buf: &'a mut Vec<u8>,
    out: &'a mut Scan,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileSlice {
    Done,
    DeferredPartialLine,
    SkippedOversized,
    BudgetExhausted,
}

impl Scanner {
    pub fn scan(&mut self, sources: &[Source], now: i64) -> Result<Scan> {
        self.scan_scheduled(sources, now, &Default::default(), true)
    }
    pub fn scan_scheduled(
        &mut self,
        sources: &[Source],
        now: i64,
        settings: &crate::refresh::Settings,
        force: bool,
    ) -> Result<Scan> {
        self.scan_with_budgets(sources, now, settings, force, READ_BUDGET, SAMPLE_BUDGET)
    }

    fn scan_file_slice(
        &mut self,
        path: &std::path::Path,
        h: &str,
        modified: SystemTime,
        slice_budget: &mut u64,
        ctx: &mut SliceCtx<'_>,
    ) -> Result<(FileSlice, u64)> {
        let now = ctx.now;
        let sample_cap = ctx.sample_cap;
        let line_buf = &mut *ctx.line_buf;
        let out = &mut *ctx.out;
        let mut file = profiles::read_file(path)?;
        let meta = file.metadata()?;
        let len = meta.len();
        let identity = identity(&meta);
        let modified = meta.modified().unwrap_or(modified);
        let p = self.files.entry(path.to_path_buf()).or_default();
        if identity != p.identity
            || len < p.offset
            || (p.modified != Some(modified) && len == p.len)
        {
            *p = Parsed::default();
        }
        if p.session.is_empty() {
            p.session = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("session")
                .into();
            if matches!(h, "grok" | "antigravity") {
                p.session = path
                    .parent()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
        }
        p.limit_samples(sample_cap);
        p.identity = identity;
        p.modified = Some(modified);
        p.len = len;
        let hot_cutoff = now.saturating_sub(7 * DAY);
        let aged: Vec<(String, Sample)> = p
            .samples
            .iter()
            .filter(|(_, s)| s.at < hot_cutoff)
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        p.samples.retain(|_, s| s.at >= hot_cutoff);
        for (k, s) in aged {
            if h == "claude" && p.cold_dedup.len() < MAX_COLD_DEDUP {
                p.cold_dedup.entry(k).or_insert_with(|| s.tokens.clone());
            }
            p.fold_into_rollup(&s, now);
        }
        let min_bucket = now
            .saturating_sub(MAX_HISTORY_DAYS as i64 * DAY)
            .div_euclid(DAY);
        p.daily_rollups.retain(|&b, _| b >= min_bucket);
        p.rolled_sessions.retain(|&(b, _)| b >= min_bucket);

        let start_offset = p.offset;
        let whole_json = h == "gemini"
            || (h == "grok" && path.file_name().and_then(|s| s.to_str()) == Some("usage.json"));
        if whole_json && p.offset < len {
            if len > 8 * 1024 * 1024 {
                p.bad = true;
                return Ok((FileSlice::SkippedOversized, 0));
            }
            if len > *slice_budget {
                return Ok((FileSlice::BudgetExhausted, 0));
            }
            let mut raw = vec![];
            file.take(len).read_to_end(&mut raw)?;
            *slice_budget -= len;
            out.bytes_read += len;
            let v: Value = serde_json::from_slice(&raw)?;
            p.bad = false;
            p.samples.clear();
            p.daily_rollups.clear();
            p.rolled_sessions.clear();
            p.cold_dedup.clear();
            if h == "grok" {
                p.grok_usage_json(&v, now);
            } else {
                if let Some(s) = v.get("sessionId").and_then(Value::as_str) {
                    p.session = clean(s, 160);
                }
                if let Some(messages) = v.get("messages").and_then(Value::as_array) {
                    for (i, m) in messages.iter().take(MAX_SAMPLES).enumerate() {
                        p.line(h, m, i.to_string(), now);
                    }
                    if messages.len() > MAX_SAMPLES {
                        p.bad = true;
                    }
                }
            }
            p.offset = len;
            return Ok((FileSlice::Done, p.offset.saturating_sub(start_offset)));
        }

        let remaining_file = len.saturating_sub(p.offset);
        let budget_limited = remaining_file > *slice_budget;
        let mut saw_unterminated = false;
        if p.offset < len && *slice_budget > 0 {
            file.seek(SeekFrom::Start(p.offset))?;
            let mut reader = BufReader::new(file.take(remaining_file.min(*slice_budget)));
            loop {
                line_buf.clear();
                if line_buf.capacity() > 128 * 1024 {
                    line_buf.shrink_to(4096);
                }
                let n = reader
                    .by_ref()
                    .take((MAX_LINE + 1) as u64)
                    .read_until(b'\n', line_buf)?;
                if n == 0 {
                    break;
                }
                *slice_budget = slice_budget.saturating_sub(n as u64);
                out.bytes_read = out.bytes_read.saturating_add(n as u64);
                let ended_with_newline = line_buf.last() == Some(&b'\n');

                if p.skipping_oversized_line {
                    p.offset = p.offset.saturating_add(n as u64);
                    if ended_with_newline {
                        p.skipping_oversized_line = false;
                    } else {
                        saw_unterminated = true;
                        if *slice_budget == 0 {
                            break;
                        }
                    }
                    continue;
                }

                if !p.partial_line.is_empty() {
                    if p.partial_line.len().saturating_add(n) > MAX_LINE {
                        p.bad = true;
                        p.partial_line = Vec::new();
                        p.offset = p.offset.saturating_add(n as u64);
                        if !ended_with_newline {
                            p.skipping_oversized_line = true;
                            saw_unterminated = true;
                            if *slice_budget == 0 {
                                break;
                            }
                        }
                        continue;
                    }
                    p.partial_line.extend_from_slice(line_buf);
                    p.offset = p.offset.saturating_add(n as u64);
                    if !ended_with_newline {
                        saw_unterminated = true;
                        break;
                    }
                    let full_line = std::mem::take(&mut p.partial_line);
                    let key = p.partial_line_offset.to_string();
                    if line_relevant_for_provider(h, &full_line) {
                        match serde_json::from_slice::<Value>(&full_line) {
                            Ok(v) => p.line(h, &v, key, now),
                            Err(_) => p.bad = true,
                        }
                    }
                    continue;
                }

                if n > MAX_LINE {
                    p.bad = true;
                    p.offset = p.offset.saturating_add(n as u64);
                    if !ended_with_newline {
                        p.skipping_oversized_line = true;
                        saw_unterminated = true;
                        if *slice_budget == 0 {
                            break;
                        }
                    }
                    continue;
                }

                if !ended_with_newline {
                    p.partial_line_offset = p.offset;
                    p.partial_line.extend_from_slice(line_buf);
                    p.offset = p.offset.saturating_add(n as u64);
                    saw_unterminated = true;
                    break;
                }

                let key = p.offset.to_string();
                p.offset = p.offset.saturating_add(n as u64);
                if line_relevant_for_provider(h, line_buf) {
                    match serde_json::from_slice::<Value>(line_buf) {
                        Ok(v) => p.line(h, &v, key, now),
                        Err(_) => p.bad = true,
                    }
                }
            }
        }
        let advanced = p.offset.saturating_sub(start_offset);
        let status = if !budget_limited && saw_unterminated && !p.bad {
            FileSlice::DeferredPartialLine
        } else if p.offset >= len {
            FileSlice::Done
        } else {
            FileSlice::BudgetExhausted
        };
        Ok((status, advanced))
    }

    fn scan_with_budgets(
        &mut self,
        sources: &[Source],
        now: i64,
        settings: &crate::refresh::Settings,
        force: bool,
        read_budget: u64,
        sample_budget: usize,
    ) -> Result<Scan> {
        let changed = self.inventory_sources != sources;
        let due: BTreeSet<_> = sources
            .iter()
            .chain(self.inventory_sources.iter())
            .filter(|s| {
                force
                    || changed
                    || crate::refresh::due(
                        self.checked.get(&s.harness).copied(),
                        settings.get(&s.harness).usage_secs,
                        now,
                    )
            })
            .map(|s| s.harness.clone())
            .collect();
        for h in &due {
            self.checked.insert(h.clone(), now);
        }
        let mut out = Scan {
            refreshed_at: self.checked.clone(),
            samples: vec![],
            daily_rollups: vec![],
            session_account_uuids: BTreeMap::new(),
            daily_rollups_by_account_uuid: vec![],
            limits: BTreeMap::new(),
            partial: BTreeSet::new(),
            files: 0,
            bytes_read: 0,
        };
        let mut files: BTreeMap<PathBuf, (String, BTreeSet<String>, SystemTime)> = BTreeMap::new();
        let refresh_inventory = changed || !due.is_empty();
        if refresh_inventory {
            // Preserve cached inventory for providers that are not due. Discovery
            // and file contents follow the same per-provider interval.
            files.extend(
                self.inventory
                    .iter()
                    .filter(|(_, (h, _, _))| !due.contains(h))
                    .cloned(),
            );
            out.partial.extend(
                self.inventory_partial
                    .iter()
                    .filter(|h| !due.contains(*h))
                    .cloned(),
            );
            for source in sources.iter().filter(|s| due.contains(&s.harness)) {
                let mut entries = 0;
                if !source.root.is_dir()
                    || fs::symlink_metadata(&source.root).is_ok_and(|m| profiles::is_link(&m))
                {
                    out.partial.insert(source.harness.clone());
                    continue;
                }
                let mut pending = vec![(source.root.clone(), 0)];
                while let Some((dir, depth)) = pending.pop() {
                    let Ok(rd) = fs::read_dir(&dir) else {
                        out.partial.insert(source.harness.clone());
                        continue;
                    };
                    let mut subdirs: Vec<PathBuf> = Vec::new();
                    for entry in rd {
                        entries += 1;
                        if entries > MAX_DIR_ENTRIES_PER_SOURCE {
                            out.partial.insert(source.harness.clone());
                            break;
                        }
                        let Ok(e) = entry else {
                            out.partial.insert(source.harness.clone());
                            continue;
                        };
                        let Ok(meta) = fs::symlink_metadata(e.path()) else {
                            continue;
                        };
                        if profiles::is_link(&meta) {
                            out.partial.insert(source.harness.clone());
                            continue;
                        }
                        if meta.is_dir() {
                            if source.harness == "antigravity"
                                && matches!(
                                    e.file_name().to_str(),
                                    Some("steps" | "scratch" | "browser_recordings" | "artifacts")
                                )
                            {
                                continue;
                            }
                            if depth < 8 {
                                subdirs.push(e.path());
                            } else {
                                out.partial.insert(source.harness.clone());
                            }
                            continue;
                        }
                        if !meta.is_file() {
                            continue;
                        }
                        let path = e.path();
                        let name = path.file_name().and_then(|x| x.to_str()).unwrap_or("");
                        let relevant = match source.harness.as_str() {
                            "gemini" => name.starts_with("session-") && name.ends_with(".json"),
                            "grok" => name == "updates.jsonl" || name == "usage.json",
                            "antigravity" => name == "transcript.jsonl",
                            _ => name.ends_with(".jsonl"),
                        };
                        if !relevant {
                            continue;
                        }
                        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        let ms = modified
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as i64;
                        if ms < now.saturating_sub(MAX_HISTORY_DAYS as i64 * DAY) {
                            continue;
                        }
                        let f = files
                            .entry(path)
                            .or_insert_with(|| (source.harness.clone(), BTreeSet::new(), modified));
                        f.1.extend(source.accounts.iter().cloned());
                    }
                    // Sort child directories ascending so LIFO pop visits newest date-named dirs first.
                    subdirs.sort();
                    for sub in subdirs {
                        pending.push((sub, depth + 1));
                    }
                    if entries > MAX_DIR_ENTRIES_PER_SOURCE {
                        break;
                    }
                }
            }
            // Grok sessions under `~/.grok/sessions/` can contain both canonical `usage.json`
            // and streaming `updates.jsonl` with identical turn counts; prefer `usage.json`
            // per session directory so turns are never 2x double-counted, while preserving
            // `updates.jsonl` fallback for legacy sessions without `usage.json`.
            let grok_usage_dirs: BTreeSet<PathBuf> = files
                .iter()
                .filter(|(p, (h, _, _))| {
                    h == "grok" && p.file_name().and_then(|x| x.to_str()) == Some("usage.json")
                })
                .filter_map(|(p, _)| p.parent().map(PathBuf::from))
                .collect();
            if !grok_usage_dirs.is_empty() {
                files.retain(|p, (h, _, _)| {
                    !(h == "grok"
                        && p.file_name().and_then(|x| x.to_str()) == Some("updates.jsonl")
                        && p.parent().is_some_and(|dir| grok_usage_dirs.contains(dir)))
                });
            }
            // Enforce per-provider file caps and global `MAX_FILES` via max-min water-filling
            // so alphabetically earlier providers never evict or starve later ones.
            let mut by_provider: BTreeMap<String, Inventory> = BTreeMap::new();
            for entry in files {
                by_provider
                    .entry(entry.1.0.clone())
                    .or_default()
                    .push(entry);
            }
            let flat = cap_and_flatten_inventory(by_provider, &mut out.partial);
            self.inventory = flat;
            self.inventory_sources = sources.to_vec();
            self.inventory_partial = out.partial.clone();
        }
        let files = self.inventory.clone();
        out.partial.extend(self.inventory_partial.iter().cloned());
        out.partial.extend(
            self.last_partial
                .iter()
                .filter(|h| !due.contains(*h))
                .cloned(),
        );
        let seen: BTreeSet<_> = files.iter().map(|(p, _)| p.clone()).collect();
        self.files.retain(|p, _| seen.contains(p));

        // Group newest-first file lists by provider for fair-share scanning and sample allocation.
        let mut by_provider: BTreeMap<String, Inventory> = BTreeMap::new();
        for entry in files {
            by_provider
                .entry(entry.1.0.clone())
                .or_default()
                .push(entry);
        }
        let due_providers: Vec<String> = by_provider
            .keys()
            .filter(|h| due.contains(*h))
            .cloned()
            .collect();

        if !due_providers.is_empty() && read_budget > 0 {
            let mut cursors: BTreeMap<String, usize> =
                due_providers.iter().map(|h| (h.clone(), 0usize)).collect();
            let mut line_buf = Vec::with_capacity(4096);
            let live_file_cap = sample_budget.min(MAX_SAMPLES);

            // Phase 1: guaranteed equal read-budget floor per due provider (Cycle-1 anti-starvation).
            let floor = (read_budget / due_providers.len() as u64).max(1);
            for h in &due_providers {
                let remaining_global = read_budget.saturating_sub(out.bytes_read);
                if remaining_global == 0 {
                    break;
                }
                let mut slice = floor.min(remaining_global);
                let Some(list) = by_provider.get(h) else {
                    continue;
                };
                let cursor = cursors.get_mut(h).expect("cursor initialized");
                while *cursor < list.len() && slice > 0 {
                    let (ref path, (_, _, modified)) = list[*cursor];
                    let mut ctx = SliceCtx {
                        now,
                        sample_cap: live_file_cap,
                        line_buf: &mut line_buf,
                        out: &mut out,
                    };
                    match self.scan_file_slice(path, h, modified, &mut slice, &mut ctx) {
                        Ok((FileSlice::Done | FileSlice::DeferredPartialLine, _)) => {
                            *cursor += 1;
                        }
                        Ok((FileSlice::SkippedOversized, _)) => {
                            out.partial.insert(h.clone());
                            *cursor += 1;
                        }
                        Ok((FileSlice::BudgetExhausted, _)) => break,
                        Err(_) => {
                            out.partial.insert(h.clone());
                            *cursor += 1;
                        }
                    }
                }
            }

            // Phase 2: work-conserving round-robin redistribution of unused bytes.
            loop {
                let remaining_global = read_budget.saturating_sub(out.bytes_read);
                if remaining_global == 0 {
                    break;
                }
                let unfinished: Vec<String> = due_providers
                    .iter()
                    .filter(|h| {
                        let c = cursors.get(*h).copied().unwrap_or(0);
                        by_provider.get(*h).is_some_and(|list| c < list.len())
                    })
                    .cloned()
                    .collect();
                if unfinished.is_empty() {
                    break;
                }
                let share = (remaining_global / unfinished.len() as u64)
                    .max(MIN_REDIST_CHUNK)
                    .min(remaining_global);
                let mut round_advanced = 0u64;
                for h in unfinished {
                    let rem = read_budget.saturating_sub(out.bytes_read);
                    if rem == 0 {
                        break;
                    }
                    let mut slice = share.min(rem);
                    let Some(list) = by_provider.get(&h) else {
                        continue;
                    };
                    let cursor = cursors.get_mut(&h).expect("cursor initialized");
                    while *cursor < list.len() && slice > 0 {
                        let (ref path, (_, _, modified)) = list[*cursor];
                        let mut ctx = SliceCtx {
                            now,
                            sample_cap: live_file_cap,
                            line_buf: &mut line_buf,
                            out: &mut out,
                        };
                        match self.scan_file_slice(path, &h, modified, &mut slice, &mut ctx) {
                            Ok((FileSlice::Done | FileSlice::DeferredPartialLine, adv)) => {
                                round_advanced = round_advanced.saturating_add(adv);
                                *cursor += 1;
                            }
                            Ok((FileSlice::SkippedOversized, _)) => {
                                out.partial.insert(h.clone());
                                *cursor += 1;
                            }
                            Ok((FileSlice::BudgetExhausted, adv)) => {
                                round_advanced = round_advanced.saturating_add(adv);
                                break;
                            }
                            Err(_) => {
                                out.partial.insert(h.clone());
                                *cursor += 1;
                            }
                        }
                    }
                }
                if round_advanced == 0 {
                    break;
                }
            }

            // Mark partial strictly for due providers that still have unread bytes or files.
            for h in &due_providers {
                let c = cursors.get(h).copied().unwrap_or(0);
                if by_provider.get(h).is_some_and(|list| c < list.len()) {
                    out.partial.insert(h.clone());
                }
            }
        }

        // Exact max-min fair-share water-filling over SAMPLE_BUDGET across ALL providers.
        let mut provider_sample_counts: BTreeMap<String, usize> = BTreeMap::new();
        for (h, list) in &by_provider {
            let total: usize = list
                .iter()
                .filter_map(|(path, _)| self.files.get(path))
                .map(|p| p.samples.len())
                .sum();
            provider_sample_counts.insert(h.clone(), total);
        }
        let provider_caps = water_fill_caps(&provider_sample_counts, sample_budget);

        let mut merged_rollups: BTreeMap<(String, Vec<String>, i64), DailyRollup> = BTreeMap::new();
        let mut merged_uuid_rollups: BTreeMap<(String, Vec<String>, String, i64), DailyRollup> =
            BTreeMap::new();
        for (h, list) in by_provider {
            let mut rem_samples = provider_caps.get(&h).copied().unwrap_or(0);
            for (path, (_, owners, _)) in list {
                let Some(p) = self.files.get_mut(&path) else {
                    continue;
                };
                if p.samples.len() > rem_samples {
                    out.partial.insert(h.clone());
                }
                p.limit_samples(rem_samples);
                if p.bad {
                    out.partial.insert(h.clone());
                }
                let owners_vec: Vec<String> = owners.into_iter().collect();
                let owners = std::sync::Arc::new(owners_vec.clone());
                rem_samples = rem_samples.saturating_sub(p.samples.len());
                let routed_rollups_by_uuid = if let Some(au) = &p.account_uuid {
                    if !p.session.is_empty() {
                        out.session_account_uuids
                            .entry(p.session.clone())
                            .or_default()
                            .insert(au.clone());
                    }
                    for s in p.samples.values() {
                        if !s.session.is_empty() {
                            out.session_account_uuids
                                .entry(s.session.clone())
                                .or_default()
                                .insert(au.clone());
                        }
                    }
                    if h == "claude" {
                        for (&day_bucket, rollup) in &p.daily_rollups {
                            merged_uuid_rollups
                                .entry((h.clone(), owners_vec.clone(), au.clone(), day_bucket))
                                .or_default()
                                .merge(rollup);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                for s in p.samples.values() {
                    out.samples.push((h.clone(), owners.clone(), s.clone()));
                }
                if !routed_rollups_by_uuid {
                    for (&day_bucket, rollup) in &p.daily_rollups {
                        merged_rollups
                            .entry((h.clone(), owners_vec.clone(), day_bucket))
                            .or_default()
                            .merge(rollup);
                    }
                }
                // Provider quotas in shared logs cannot be assigned to the current account.
                if owners.len() == 1 && !p.limits.is_empty() {
                    let target = out.limits.entry(owners[0].clone()).or_default();
                    if target
                        .first()
                        .is_none_or(|x| x.observed_at < p.limits[0].observed_at)
                    {
                        *target = p.limits.clone();
                    }
                }
                out.files += 1;
            }
        }
        let mut owners_cache: BTreeMap<Vec<String>, std::sync::Arc<Vec<String>>> = BTreeMap::new();
        for ((h, owners_vec, day_bucket), rollup) in merged_rollups {
            let owners = owners_cache
                .entry(owners_vec.clone())
                .or_insert_with(|| std::sync::Arc::new(owners_vec))
                .clone();
            out.daily_rollups.push((h, owners, day_bucket, rollup));
        }
        for ((h, owners_vec, au, day_bucket), rollup) in merged_uuid_rollups {
            let owners = owners_cache
                .entry(owners_vec.clone())
                .or_insert_with(|| std::sync::Arc::new(owners_vec))
                .clone();
            out.daily_rollups_by_account_uuid
                .push((h, owners, au, day_bucket, rollup));
        }
        ensure!(
            out.samples.len() <= sample_budget,
            "Usage sample bound exceeded."
        );
        self.last_partial = out.partial.clone();
        self.checked
            .retain(|h, _| sources.iter().any(|s| &s.harness == h));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_log_reset_timestamps_reject_epoch_defaults_and_preserve_units() {
        for (value, expected) in [
            (serde_json::json!(1_796_112_000), Some(1_796_112_000_000)),
            (
                serde_json::json!(1_796_112_000_000_i64),
                Some(1_796_112_000_000),
            ),
            (
                serde_json::json!("2026-12-01T03:00:00-05:00"),
                Some(1_796_112_000_000),
            ),
            (serde_json::json!(0), None),
            (serde_json::json!(-1), None),
            (serde_json::json!("1970-01-01T00:00:00Z"), None),
            (serde_json::json!(i64::MAX), None),
        ] {
            let v = serde_json::json!({"used_percent":50,"window_minutes":300,"resets_at":value});
            assert_eq!(limit(&v, 1_796_108_400_000).unwrap().reset_at, expected);
        }
    }
    use crate::analytics::{DAY, HOUR};

    #[test]
    fn cold_tier_claude_streaming_dedup_matches_hot_tier_totals() {
        let now = 1_800_000_000_000_i64;
        let cold_at = now - 20 * DAY;
        let hot_at = now - 2 * HOUR;
        let mut hot = Parsed {
            capacity: MAX_SAMPLES,
            ..Default::default()
        };
        let mut cold = Parsed {
            capacity: MAX_SAMPLES,
            ..Default::default()
        };
        let chunks = [
            (100, 10, 50, 20),
            (100, 45, 50, 20),
            (100, 120, 50, 20),
            (100, 120, 50, 20),
        ];
        for (i, (inp, out, cr, cw)) in chunks.iter().enumerate() {
            let make = |at: i64| {
                serde_json::json!({
                    "timestamp": at,
                    "sessionId": "sess-stream",
                    "message": {
                        "id": "msg_dedup_01",
                        "model": "claude-sonnet-4-5",
                        "usage": {
                            "input_tokens": inp,
                            "output_tokens": out,
                            "cache_read_input_tokens": cr,
                            "cache_creation_input_tokens": cw
                        }
                    }
                })
            };
            hot.line("claude", &make(hot_at + i as i64 * 100), i.to_string(), now);
            cold.line(
                "claude",
                &make(cold_at + i as i64 * 100),
                i.to_string(),
                now,
            );
        }
        let hot_sample = hot.samples.get("msg_dedup_01").unwrap();
        let cold_rollup = cold.daily_rollups.values().next().unwrap();
        assert_eq!(cold_rollup.tokens.input, hot_sample.tokens.input);
        assert_eq!(cold_rollup.tokens.output, hot_sample.tokens.output);
        assert_eq!(cold_rollup.tokens.cache_read, hot_sample.tokens.cache_read);
        assert_eq!(
            cold_rollup.tokens.cache_write,
            hot_sample.tokens.cache_write
        );
        assert_eq!(cold_rollup.turns, 1);
        assert_eq!(cold_rollup.sessions, 1);
    }

    #[test]
    fn gemini_cold_tier_reread_is_idempotent_without_double_counting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session-old.json");
        let now = crate::now_ms();
        let old_ts = now - 30 * DAY;
        let initial = serde_json::json!({
            "sessionId": "gem-1",
            "messages": [
                {
                    "timestamp": old_ts,
                    "model": "gemini-2.5-pro",
                    "tokens": { "input": 1000, "output": 200, "cached": 100, "cache_write": 0, "thoughts": 0 }
                }
            ]
        });
        fs::write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
        let sources = vec![Source {
            root: dir.path().to_path_buf(),
            harness: "gemini".into(),
            accounts: vec!["gemini:local".into()],
        }];
        let mut scanner = Scanner::default();
        let scan1 = scanner.scan(&sources, now).unwrap();
        let total1: u64 = scan1
            .daily_rollups
            .iter()
            .map(|(_, _, _, r)| r.tokens.total())
            .sum();
        assert_eq!(total1, 1200);

        // Append a second message so file grows and triggers full Gemini re-parse.
        let updated = serde_json::json!({
            "sessionId": "gem-1",
            "messages": [
                {
                    "timestamp": old_ts,
                    "model": "gemini-2.5-pro",
                    "tokens": { "input": 1000, "output": 200, "cached": 100, "cache_write": 0, "thoughts": 0 }
                },
                {
                    "timestamp": old_ts + 1000,
                    "model": "gemini-2.5-pro",
                    "tokens": { "input": 500, "output": 100, "cached": 0, "cache_write": 0, "thoughts": 0 }
                }
            ]
        });
        fs::write(&path, serde_json::to_vec(&updated).unwrap()).unwrap();
        let scan2 = scanner.scan(&sources, now).unwrap();
        let total2: u64 = scan2
            .daily_rollups
            .iter()
            .map(|(_, _, _, r)| r.tokens.total())
            .sum();
        assert_eq!(
            total2, 1800,
            "re-reading Gemini file must not double-count cold rollups"
        );
    }

    #[test]
    fn hostile_cold_sessions_are_bounded_and_extreme_now_never_panics() {
        let now = 1_800_000_000_000_i64;
        let cold_at = now - 40 * DAY;
        let mut p = Parsed {
            capacity: MAX_SAMPLES,
            ..Default::default()
        };
        for i in 0..(MAX_ROLLED_SESSIONS + 50) {
            p.session = format!("sess-{i}");
            p.model = "codex-model".into();
            p.insert(
                format!("k-{i}"),
                cold_at,
                Tokens {
                    input: 10,
                    output: 5,
                    ..Default::default()
                },
                now,
                false,
            );
        }
        assert!(p.rolled_sessions.len() <= MAX_ROLLED_SESSIONS);
        assert!(p.bad);

        // Extreme negative `now` must never panic on subtraction.
        let mut extreme = Parsed {
            capacity: MAX_SAMPLES,
            ..Default::default()
        };
        extreme.insert(
            "k".into(),
            i64::MIN,
            Tokens {
                input: 10,
                ..Default::default()
            },
            i64::MIN,
            false,
        );
    }

    #[test]
    fn fair_share_read_budget_indexes_grok_on_first_cycle_despite_heavy_claude_and_codex() {
        let dir = tempfile::tempdir().unwrap();
        let claude_dir = dir.path().join("claude");
        let codex_dir = dir.path().join("codex");
        let grok_sess = dir.path().join("grok").join("sess-1");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(&codex_dir).unwrap();
        fs::create_dir_all(&grok_sess).unwrap();

        let now = crate::now_ms();
        // Write Grok first (older mtime), then write huge newer Claude & Codex logs exceeding read_budget.
        let grok_line = format!(
            "{{\"timestamp\":{},\"params\":{{\"update\":{{\"sessionUpdate\":\"turn_completed\",\"model\":\"grok-4\",\"usage\":{{\"inputTokens\":1200,\"outputTokens\":300,\"cachedReadTokens\":100,\"cacheCreationTokens\":0,\"reasoningTokens\":50}}}}}}}}\n",
            now - 13 * HOUR
        );
        fs::write(grok_sess.join("updates.jsonl"), &grok_line).unwrap();

        let pad = "x".repeat(4_000);
        let claude_line = format!(
            "{{\"timestamp\":{},\"sessionId\":\"c1\",\"message\":{{\"id\":\"m1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":20,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}},\"pad\":\"{pad}\"}}\n",
            now - 60_000
        );
        let mut big_claude = String::new();
        for i in 0..80 {
            big_claude.push_str(&claude_line.replace("\"m1\"", &format!("\"m{i}\"")));
        }
        fs::write(claude_dir.join("big.jsonl"), &big_claude).unwrap();

        let codex_line = format!(
            "{{\"timestamp\":{},\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"input_tokens\":100,\"output_tokens\":20,\"cached_input_tokens\":0,\"reasoning_output_tokens\":0}}}}}},\"pad\":\"{pad}\"}}\n",
            now - 30_000
        );
        let mut big_codex = String::new();
        for _ in 0..80 {
            big_codex.push_str(&codex_line);
        }
        fs::write(codex_dir.join("big.jsonl"), &big_codex).unwrap();

        let sources = vec![
            Source {
                root: claude_dir,
                harness: "claude".into(),
                accounts: vec!["claude:work".into()],
            },
            Source {
                root: codex_dir,
                harness: "codex".into(),
                accounts: vec!["codex:work".into()],
            },
            Source {
                root: dir.path().join("grok"),
                harness: "grok".into(),
                accounts: vec!["grok:local".into()],
            },
        ];

        // Total Claude+Codex is ~660 KiB, far above read_budget (120 KiB), yet Grok MUST index on Cycle 1!
        let mut scanner = Scanner::default();
        let read_cap = 120 * 1024;
        let scan1 = scanner
            .scan_with_budgets(&sources, now, &Default::default(), true, read_cap, 10_000)
            .unwrap();
        assert!(scan1.bytes_read <= read_cap);
        let grok_samples: Vec<_> = scan1
            .samples
            .iter()
            .filter(|(h, _, _)| h == "grok")
            .collect();
        assert_eq!(grok_samples.len(), 1, "Grok must appear on Cycle 1");
        assert_eq!(grok_samples[0].2.model, "grok-4");
        assert!(
            !scan1.partial.contains("grok"),
            "Small Grok log must finish completely on Cycle 1"
        );
        assert!(
            scan1.partial.contains("claude") || scan1.partial.contains("codex"),
            "Oversized providers stay truthfully marked partial until caught up"
        );
    }

    #[test]
    fn fair_share_sample_budget_water_filling_protects_smaller_providers() {
        let mut counts = BTreeMap::new();
        counts.insert("claude".into(), 90_000);
        counts.insert("codex".into(), 90_000);
        counts.insert("grok".into(), 1_500);
        let caps = water_fill_caps(&counts, 100_000);
        assert_eq!(caps["grok"], 1_500);
        assert_eq!(caps["claude"], 49_250);
        assert_eq!(caps["codex"], 49_250);
        assert!(caps.values().sum::<usize>() <= 100_000);

        // End-to-end scanner anti-eviction with tight sample_budget = 30.
        let dir = tempfile::tempdir().unwrap();
        let claude_dir = dir.path().join("claude");
        let grok_sess = dir.path().join("grok").join("sess-1");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(&grok_sess).unwrap();
        let now = crate::now_ms();

        let mut claude_buf = String::new();
        for i in 0..50 {
            claude_buf.push_str(&format!(
                "{{\"timestamp\":{},\"sessionId\":\"c1\",\"message\":{{\"id\":\"m{i}\",\"model\":\"claude-opus-4\",\"usage\":{{\"input_tokens\":50,\"output_tokens\":10,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}}}}\n",
                now - (i as i64) * 1_000
            ));
        }
        fs::write(claude_dir.join("many.jsonl"), &claude_buf).unwrap();

        let mut grok_buf = String::new();
        for i in 0..8 {
            grok_buf.push_str(&format!(
                "{{\"timestamp\":{},\"params\":{{\"update\":{{\"sessionUpdate\":\"turn_completed\",\"model\":\"grok-4\",\"usage\":{{\"inputTokens\":100,\"outputTokens\":20,\"cachedReadTokens\":0,\"cacheCreationTokens\":0,\"reasoningTokens\":0}}}}}}}}\n",
                now - 5 * HOUR + (i as i64) * 1_000
            ));
        }
        fs::write(grok_sess.join("updates.jsonl"), &grok_buf).unwrap();

        let sources = vec![
            Source {
                root: claude_dir,
                harness: "claude".into(),
                accounts: vec!["claude:work".into()],
            },
            Source {
                root: dir.path().join("grok"),
                harness: "grok".into(),
                accounts: vec!["grok:local".into()],
            },
        ];
        let mut scanner = Scanner::default();
        let scan = scanner
            .scan_with_budgets(&sources, now, &Default::default(), true, READ_BUDGET, 30)
            .unwrap();
        assert!(scan.samples.len() <= 30);
        let grok_n = scan.samples.iter().filter(|(h, _, _)| h == "grok").count();
        let claude_n = scan
            .samples
            .iter()
            .filter(|(h, _, _)| h == "claude")
            .count();
        assert_eq!(
            grok_n, 8,
            "Grok must keep all 8 samples under water-filling"
        );
        assert_eq!(claude_n, 22, "Claude receives remaining 22 samples");
    }

    #[test]
    fn newest_partial_jsonl_line_and_oversized_gemini_do_not_starve_older_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let claude_dir = dir.path().join("claude");
        let gemini_dir = dir.path().join("gemini");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(&gemini_dir).unwrap();
        let now = crate::now_ms();

        let older_path = claude_dir.join("older.jsonl");
        fs::write(
            &older_path,
            format!(
                "{{\"timestamp\":{},\"sessionId\":\"c-old\",\"message\":{{\"id\":\"m-old\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":500,\"output_tokens\":100,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}}}}\n",
                now - 120_000
            ),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let newest_path = claude_dir.join("newest.jsonl");
        fs::write(
            &newest_path,
            format!(
                "{{\"timestamp\":{},\"sessionId\":\"c-new\",\"message\":{{\"id\":\"m-new\",\"model\":\"claude-opus-4\",\"usage\":{{\"input_tokens\":200,\"output_tokens\":50,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0}}}}}}\n{{\"timestamp\":{},\"partial_in_flight\":",
                now - 10_000,
                now - 1_000
            ),
        )
        .unwrap();

        let gem_old = gemini_dir.join("session-old.json");
        let gem_valid = serde_json::json!({
            "sessionId": "gem-ok",
            "messages": [{
                "timestamp": now - 60_000,
                "model": "gemini-2.5-pro",
                "tokens": { "input": 300, "output": 80, "cached": 0, "cache_write": 0, "thoughts": 0 }
            }]
        });
        fs::write(&gem_old, serde_json::to_vec(&gem_valid).unwrap()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let gem_big = gemini_dir.join("session-big.json");
        {
            let f = fs::File::create(&gem_big).unwrap();
            f.set_len(8 * 1024 * 1024 + 64).unwrap();
        }

        let sources = vec![
            Source {
                root: claude_dir,
                harness: "claude".into(),
                accounts: vec!["claude:work".into()],
            },
            Source {
                root: gemini_dir,
                harness: "gemini".into(),
                accounts: vec!["gemini:work".into()],
            },
        ];
        let mut scanner = Scanner::default();
        let scan = scanner.scan(&sources, now).unwrap();

        let claude_models: BTreeSet<&str> = scan
            .samples
            .iter()
            .filter(|(h, _, _)| h == "claude")
            .map(|(_, _, s)| s.model.as_str())
            .collect();
        assert!(
            claude_models.contains("claude-sonnet-4-5") && claude_models.contains("claude-opus-4"),
            "Trailing partial line in newest.jsonl must not starve older.jsonl: {claude_models:?}"
        );
        assert!(
            !scan.partial.contains("claude"),
            "EOF partial line with ample budget must not falsely mark provider partial"
        );

        let gem_models: BTreeSet<&str> = scan
            .samples
            .iter()
            .filter(|(h, _, _)| h == "gemini")
            .map(|(_, _, s)| s.model.as_str())
            .collect();
        assert!(
            gem_models.contains("gemini-2.5-pro"),
            "Oversized >8 MiB Gemini file must not starve older valid Gemini session"
        );
        assert!(
            scan.partial.contains("gemini"),
            "Oversized >8 MiB Gemini file must still truthfully mark gemini partial"
        );
    }

    #[test]
    fn five_providers_with_4096_files_each_retain_fair_quotas_under_global_max_files() {
        let providers = ["antigravity", "claude", "codex", "gemini", "grok"];
        let mut by_provider: BTreeMap<String, Inventory> = BTreeMap::new();
        for h in providers {
            let mut list = Vec::with_capacity(MAX_FILES_PER_PROVIDER);
            let mut owners = BTreeSet::new();
            owners.insert(format!("{h}:main"));
            for i in 0..MAX_FILES_PER_PROVIDER {
                let ts = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(i as u64 + 1);
                list.push((
                    PathBuf::from(format!("/logs/{h}/file-{i:04}.jsonl")),
                    (h.to_string(), owners.clone(), ts),
                ));
            }
            by_provider.insert(h.to_string(), list);
        }

        let mut partial = BTreeSet::new();
        let flat = cap_and_flatten_inventory(by_provider, &mut partial);
        assert_eq!(flat.len(), MAX_FILES);

        let min_fair_share = MAX_FILES / providers.len(); // 12_288 / 5 = 2_457
        for h in providers {
            let retained = flat.iter().filter(|(_, (prov, _, _))| prov == h).count();
            assert!(
                retained >= min_fair_share && retained <= min_fair_share + 1,
                "provider {h} must retain fair share ({min_fair_share}..={}), got {retained}",
                min_fair_share + 1
            );
            assert!(
                partial.contains(h),
                "provider {h} truncated from 4096 -> {retained} must be marked partial"
            );
            // Retained entries must be the newest files (`file-4095.jsonl` first).
            let first = flat
                .iter()
                .find(|(_, (prov, _, _))| prov == h)
                .map(|(p, _)| p)
                .unwrap();
            assert!(
                first.to_string_lossy().ends_with("file-4095.jsonl"),
                "newest files must survive truncation for {h}, got {first:?}"
            );
        }
    }

    #[test]
    fn scan_file_slice_advances_past_128kib_and_multi_mib_lines_under_64kib_slice_budget() {
        let dir = tempfile::tempdir().unwrap();
        let claude_dir = dir.path().join("claude");
        fs::create_dir_all(&claude_dir).unwrap();
        let path = claude_dir.join("oversized-lines.jsonl");
        let now = 1_800_000_000_000_i64;

        // Line 1: 128 KiB valid JSONL record (exceeds 64 KiB slice_budget, <= MAX_LINE).
        let pad_128k = "x".repeat(131_072);
        let line1 = format!(
            "{}\n",
            serde_json::json!({
                "timestamp": now - 30_000,
                "sessionId": "s-oversized",
                "blob": pad_128k,
                "message": {
                    "id": "m-128k",
                    "model": "claude-sonnet-5-5",
                    "usage": {
                        "input_tokens": 1_200,
                        "output_tokens": 300,
                        "cache_read_input_tokens": 0,
                        "cache_creation_input_tokens": 0
                    }
                }
            })
        );
        // Line 2: valid record immediately after the 128 KiB line.
        let line2 = format!(
            "{}\n",
            serde_json::json!({
                "timestamp": now - 20_000,
                "sessionId": "s-oversized",
                "message": {
                    "id": "m-after-128k",
                    "model": "claude-opus-5-5",
                    "usage": {
                        "input_tokens": 2_000,
                        "output_tokens": 500,
                        "cache_read_input_tokens": 0,
                        "cache_creation_input_tokens": 0
                    }
                }
            })
        );
        // Line 3: > MAX_LINE (1.25 MiB) corrupted line followed by Line 4 valid record.
        let line3 = format!(
            "{{\"corrupt\":\"{}\"}}\n",
            "z".repeat(MAX_LINE + 256 * 1024)
        );
        let line4 = format!(
            "{}\n",
            serde_json::json!({
                "timestamp": now - 10_000,
                "sessionId": "s-oversized",
                "message": {
                    "id": "m-after-megaline",
                    "model": "claude-haiku-5-5",
                    "usage": {
                        "input_tokens": 700,
                        "output_tokens": 100,
                        "cache_read_input_tokens": 0,
                        "cache_creation_input_tokens": 0
                    }
                }
            })
        );
        let full_contents = format!("{line1}{line2}{line3}{line4}");
        let expected_len = full_contents.len() as u64;
        fs::write(&path, full_contents).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();

        // Drive `scan_file_slice` directly with strict 64 KiB (`MIN_REDIST_CHUNK`) slice budgets
        // until `FileSlice::Done`, proving `p.offset` never wedges and `bytes_read` is exact.
        let mut scanner = Scanner::default();
        let mut line_buf = Vec::with_capacity(4096);
        let mut out = Scan {
            refreshed_at: BTreeMap::new(),
            samples: vec![],
            daily_rollups: vec![],
            session_account_uuids: BTreeMap::new(),
            daily_rollups_by_account_uuid: vec![],
            limits: BTreeMap::new(),
            partial: BTreeSet::new(),
            files: 0,
            bytes_read: 0,
        };
        let mut slices = 0usize;
        loop {
            slices += 1;
            assert!(slices <= 32, "scan_file_slice wedged on oversized line");
            let mut slice_budget = 64 * 1024_u64;
            let mut ctx = SliceCtx {
                now,
                sample_cap: MAX_SAMPLES,
                line_buf: &mut line_buf,
                out: &mut out,
            };
            let (status, advanced) = scanner
                .scan_file_slice(&path, "claude", modified, &mut slice_budget, &mut ctx)
                .unwrap();
            assert!(
                advanced > 0,
                "every 64 KiB slice on unread bytes must advance p.offset"
            );
            if status == FileSlice::Done {
                break;
            }
        }
        assert_eq!(
            out.bytes_read, expected_len,
            "bytes_read must equal exact file length with zero re-read overhead"
        );
        let parsed = &scanner.files[&path];
        assert_eq!(parsed.offset, expected_len);
        assert!(!parsed.skipping_oversized_line);
        assert!(parsed.bad, ">MAX_LINE line must flag bad=true");
        assert!(parsed.samples.contains_key("m-128k"));
        assert!(parsed.samples.contains_key("m-after-128k"));
        assert!(parsed.samples.contains_key("m-after-megaline"));
        let total_tokens: u64 = parsed.samples.values().map(|s| s.tokens.total()).sum();
        assert_eq!(total_tokens, 1_500 + 2_500 + 800);
    }
}
