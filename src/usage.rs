//! Incremental, bounded read-only transcript accounting. Cached records contain metrics only.
use crate::{
    analytics::{DAY, Sample, Tokens},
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
const MAX_FILES: usize = 512;
const MAX_SAMPLES: usize = 12_000;
const SAMPLE_BUDGET: usize = 100_000;
const READ_BUDGET: u64 = 128 * 1024 * 1024;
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
    samples: BTreeMap<String, Sample>,
    limits: Vec<Limit>,
    bad: bool,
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
pub struct Scan {
    pub refreshed_at: BTreeMap<String, i64>,
    pub samples: Vec<(String, std::sync::Arc<Vec<String>>, Sample)>,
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
        None => Some(0),
        Some(x) => x.as_u64().filter(|n| *n <= 1_000_000_000_000),
    }
}
fn numbers(v: &Value, keys: [&str; 5]) -> Option<[u64; 5]> {
    if !v.is_object() || !keys.iter().any(|k| v.get(*k).is_some()) {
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
        reset_at: v.get("resets_at").and_then(timestamp),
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
                if !v.to_string().contains("turn_completed") {
                    return;
                }
                let Some(u) = v.pointer("/params/update/usage") else {
                    return;
                };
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
            if usage.get("cache_creation_input_tokens").is_none() {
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
        let fallback_model = (h == "grok").then(|| {
            usage
                .get("modelUsage")
                .and_then(Value::as_object)
                .and_then(|map| {
                    map.iter()
                        .max_by_key(|(_, entry)| {
                            entry
                                .get("totalTokens")
                                .or_else(|| entry.get("inputTokens"))
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                        })
                        .map(|(name, _)| name.as_str())
                })
        });
        self.model = model
            .and_then(Value::as_str)
            .or(fallback_model.flatten())
            .map(|m| clean(m, 64))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "Unreported model".into());
        self.insert(id, at, tokens(n, inclusive), now, h == "claude");
    }
    fn insert(&mut self, key: String, at: i64, tokens: Tokens, now: i64, dedup: bool) {
        if at < now - 7 * DAY || tokens.total() == 0 {
            return;
        }
        if self.samples.len() >= self.capacity && !self.samples.contains_key(&key) {
            self.bad = true;
            return;
        }
        if dedup && let Some(s) = self.samples.get_mut(&key) {
            s.at = s.at.max(at);
            s.tokens.max(&tokens);
            return;
        }
        self.samples.insert(
            key,
            Sample {
                at,
                model: if self.model.is_empty() {
                    "Unreported model".into()
                } else {
                    self.model.clone()
                },
                session: self.session.clone(),
                tokens,
            },
        );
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
                    for entry in rd {
                        entries += 1;
                        if entries > 20_000 {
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
                                pending.push((e.path(), depth + 1));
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
                            "grok" => name == "updates.jsonl",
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
                        if ms < now - 7 * DAY {
                            continue;
                        }
                        let f = files
                            .entry(path)
                            .or_insert_with(|| (source.harness.clone(), BTreeSet::new(), modified));
                        f.1.extend(source.accounts.iter().cloned());
                    }
                    if entries > 20_000 {
                        break;
                    }
                }
            }
            let mut files: Vec<_> = files.into_iter().collect();
            files.sort_by_key(|(_, (_, _, mtime))| std::cmp::Reverse(*mtime));
            let mut per_provider: BTreeMap<String, usize> = BTreeMap::new();
            files.retain(|(_, (h, _, _))| {
                let n = per_provider.entry(h.clone()).or_default();
                *n += 1;
                if *n > 128 {
                    out.partial.insert(h.clone());
                    false
                } else {
                    true
                }
            });
            for (_, (h, _, _)) in files.iter().skip(MAX_FILES) {
                out.partial.insert(h.clone());
            }
            files.truncate(MAX_FILES);
            self.inventory = files;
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
        let mut budget = READ_BUDGET;
        let mut sample_budget = SAMPLE_BUDGET;
        for (path, (h, owners, modified)) in files {
            let result = (|| -> Result<()> {
                if due.contains(&h) {
                    let mut file = profiles::read_file(&path)?;
                    let meta = file.metadata()?;
                    let len = meta.len();
                    let identity = identity(&meta);
                    let modified = meta.modified().unwrap_or(modified);
                    let p = self.files.entry(path.clone()).or_default();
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
                        if matches!(h.as_str(), "grok" | "antigravity") {
                            p.session = path
                                .parent()
                                .map(|x| x.to_string_lossy().into_owned())
                                .unwrap_or_default();
                        }
                    }
                    p.limit_samples(sample_budget);
                    p.identity = identity;
                    p.modified = Some(modified);
                    p.len = len;
                    p.samples.retain(|_, s| s.at >= now - 7 * DAY);
                    if h == "gemini" && p.offset < len {
                        if len <= 8 * 1024 * 1024 && len <= budget {
                            let mut raw = vec![];
                            file.take(len).read_to_end(&mut raw)?;
                            budget -= len;
                            out.bytes_read += len;
                            let v: Value = serde_json::from_slice(&raw)?;
                            p.samples.clear();
                            if let Some(s) = v.get("sessionId").and_then(Value::as_str) {
                                p.session = clean(s, 160);
                            }
                            if let Some(messages) = v.get("messages").and_then(Value::as_array) {
                                for (i, m) in messages.iter().take(MAX_SAMPLES).enumerate() {
                                    p.line(&h, m, i.to_string(), now);
                                }
                                if messages.len() > MAX_SAMPLES {
                                    p.bad = true;
                                }
                            }
                            p.offset = len;
                        }
                    } else if p.offset < len && budget > 0 {
                        file.seek(SeekFrom::Start(p.offset))?;
                        let mut reader = BufReader::new(file.take((len - p.offset).min(budget)));
                        loop {
                            let mut line = vec![];
                            let n = reader
                                .by_ref()
                                .take((MAX_LINE + 1) as u64)
                                .read_until(b'\n', &mut line)?;
                            if n == 0 {
                                break;
                            }
                            budget = budget.saturating_sub(n as u64);
                            out.bytes_read += n as u64;
                            if n > MAX_LINE {
                                p.bad = true;
                                let mut skipped = n as u64;
                                while line.last() != Some(&b'\n') {
                                    line.clear();
                                    let n = reader
                                        .by_ref()
                                        .take((MAX_LINE + 1) as u64)
                                        .read_until(b'\n', &mut line)?;
                                    budget = budget.saturating_sub(n as u64);
                                    out.bytes_read += n as u64;
                                    skipped += n as u64;
                                    if n == 0 {
                                        break;
                                    }
                                }
                                if line.last() == Some(&b'\n') {
                                    p.offset += skipped;
                                } else {
                                    break;
                                }
                                continue;
                            }
                            if line.last() != Some(&b'\n') {
                                break;
                            }
                            let key = p.offset.to_string();
                            p.offset += n as u64;
                            let relevant = [
                                b"token_count".as_slice(),
                                b"turn_context",
                                b"session_meta",
                                b"usage",
                                b"PLANNER_RESPONSE",
                                b"turn_completed",
                            ]
                            .iter()
                            .any(|needle| line.windows(needle.len()).any(|w| w == *needle));
                            if relevant {
                                match serde_json::from_slice::<Value>(&line) {
                                    Ok(v) => p.line(&h, &v, key, now),
                                    Err(_) => p.bad = true,
                                }
                            }
                        }
                    }
                    if p.offset < len || p.bad {
                        out.partial.insert(h.clone());
                    }
                }
                let Some(p) = self.files.get_mut(&path) else {
                    return Ok(());
                };
                // A faster provider can grow ahead of cached, non-due files in
                // inventory order. Those files still share the same memory bound.
                p.limit_samples(sample_budget);
                if p.bad {
                    out.partial.insert(h.clone());
                }
                let owners = std::sync::Arc::new(owners.into_iter().collect::<Vec<_>>());
                sample_budget = sample_budget.saturating_sub(p.samples.len());
                for s in p.samples.values() {
                    out.samples.push((h.clone(), owners.clone(), s.clone()));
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
                Ok(())
            })();
            if result.is_err() {
                out.partial.insert(h);
            }
        }
        ensure!(
            out.samples.len() <= SAMPLE_BUDGET,
            "Usage sample bound exceeded."
        );
        self.last_partial = out.partial.clone();
        self.checked
            .retain(|h, _| sources.iter().any(|s| &s.harness == h));
        Ok(out)
    }
}
