//! A fleet: nodes that share `storage.url` find each other there and query all their data. No
//! coordinator and no shared catalog: each node publishes a gzipped copy of its catalog and a
//! manifest, and attaches the others' copies read-only. Copies are untrusted: they are checked
//! before any view reads them. A copy leaves the views before its publisher may delete the files it
//! names. Design: docs/deep-dive/architecture.md (Several nodes: a fleet) and security.md (Nodes of
//! a fleet). Like Prometheus external labels, senders label their region: no label is added here.

use crate::config::check_id;
use crate::node::{Node, now_ms, sql_str};
use crate::tables::Table;
use anyhow::{Context, Result, anyhow, bail};
use duckdb::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Version of the manifest and catalog copy; a node skips manifests of another format.
pub const FORMAT: u32 = 2;
/// DuckLake's internal name; `tests/fleet.rs` fails if an upgrade renames it.
pub const METADATA_DB: &str = "__ducklake_metadata_lake";
pub const CATALOG_KEY: &str = "_fleet/catalog.ducklake.gz";
/// A manifest is a few hundred bytes: a larger object is not read.
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub format: u32,
    pub node_id: String,
    pub region: String,
    /// Start time (ms) of the publishing process: tells two processes using one node id apart.
    pub epoch: i64,
    pub snapshot_id: i64,
    pub published_at_ms: i64,
    /// The publisher's `coordinator.snapshot_grace`: how long files outlive their last snapshot.
    pub snapshot_grace_ms: i64,
    pub catalog_key: String,
}

/// Read first, so a manifest of another format is skipped by its number.
#[derive(Deserialize)]
struct Head {
    format: u32,
    #[serde(default)]
    epoch: i64,
}

pub fn manifest_key(node_id: &str) -> String {
    format!("_fleet/{node_id}.json")
}

pub fn catalog_key(region: &str, node_id: &str) -> String {
    format!("{region}/{node_id}/{CATALOG_KEY}")
}

/// Refused for what it holds: a copy is not downloaded again for the same (node, epoch, snapshot).
#[derive(Debug)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

fn rejected(why: String) -> anyhow::Error {
    anyhow::Error::new(Rejected(why))
}

fn is_rejected(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Rejected>().is_some()
}

fn same_copy(a: &Manifest, b: &Manifest) -> bool {
    a.epoch == b.epoch && a.snapshot_id == b.snapshot_id && a.catalog_key == b.catalog_key
}

/// The copy of another node that this node's stored materialized points already include.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seen {
    /// The uuid of the publisher's `main` schema: a new catalog has a new one.
    pub catalog: String,
    pub snapshot_id: i64,
    pub published_at_ms: i64,
    pub grace_ms: i64,
}

#[derive(Clone, Debug)]
struct Attached {
    /// Its `published_at_ms` is the earlier of the manifest's and the storage's time.
    m: Manifest,
    alias: String,
    path: PathBuf,
    seen: Seen,
}

struct Copied {
    earliest_new_sample: Option<i64>,
    seen: Seen,
}

const WHY_STALE: &str = "its catalog copy is older than coordinator.snapshot_grace";
const WHY_CAPPED: &str = "fleet.max_nodes is reached";
const WHY_REJECTED: &str = "its catalog copy was rejected";

#[derive(Default)]
pub(crate) struct State {
    next_alias: u64,
    attached: Vec<Attached>,
    retired: Vec<Retired>,
    /// Last problem logged per name. Unlisted names are dropped, so storage writers cannot grow it.
    warned: HashMap<String, String>,
    /// The refused copy per manifest key: (epoch, snapshot id). Bounded the same way.
    rejected: HashMap<String, (i64, i64)>,
    seen: HashMap<String, Seen>,
    seen_loaded: bool,
}

struct Retired {
    alias: String,
    path: PathBuf,
    detach_after: Instant,
}

impl Attached {
    fn retire(self, detach_after: Instant) -> Retired {
        Retired { alias: self.alias, path: self.path, detach_after }
    }
}

struct Refreshed {
    nodes: usize,
    left_out: bool,
}

/// One line when another node's data starts or stops showing here, not on every refresh.
fn log_joined_and_left(attached: &[Attached], old_nodes: &[String], drop_reason: &HashMap<String, &str>, now: i64) {
    for c in attached.iter().filter(|c| !old_nodes.contains(&c.m.node_id)) {
        let kb = std::fs::metadata(&c.path).map(|f| f.len().div_ceil(1024)).unwrap_or(0);
        let age_s = (now - c.m.published_at_ms).max(0) / 1000;
        tracing::info!("fleet: attached {} (region {}, copy {kb} KB, age {age_s}s)", c.m.node_id, c.m.region);
    }
    for n in old_nodes.iter().filter(|n| !attached.iter().any(|c| &c.m.node_id == *n)) {
        tracing::info!("fleet: dropped {n} ({})", drop_reason.get(n).copied().unwrap_or("it no longer publishes a manifest"));
    }
}

impl Node {
    /// Local directory of this node's downloaded copies.
    pub(crate) fn fleet_dir(&self) -> PathBuf {
        Path::new(&self.cfg.fleet.dir).join(&self.cfg.node.id)
    }

    /// Publishes the catalog copy (only when the snapshot changed), then the manifest naming it.
    pub async fn publish(&self) -> Result<Manifest> {
        let r = self.publish_copy().await;
        if r.is_err() {
            self.metrics.fleet_errors.fetch_add(1, Ordering::Relaxed);
        }
        r
    }

    async fn publish_copy(&self) -> Result<Manifest> {
        let _g = self.catalog_lock.lock().await;
        let id = &self.cfg.node.id;
        let mkey = manifest_key(id);
        let mut last_published = *self.published.lock().map_err(|_| anyhow!("publish lock poisoned"))?;
        if self.must_reupload(&mkey).await? {
            last_published = None; // an older process may have replaced our copy
        }
        let conn = self.lake_conn()?;
        let path = self.fleet_dir().join(format!("publish-{}.duckdb", ulid::Ulid::generate()));
        let (snapshot_id, gz) = tokio::task::spawn_blocking(move || -> Result<(i64, Option<Vec<u8>>)> {
            let snap: i64 = conn.query_row("SELECT max(snapshot_id) FROM ducklake_snapshots('lake')", [], |r| r.get(0))?;
            if last_published == Some(snap) {
                return Ok((snap, None));
            }
            let res = conn.execute_batch(&format!(
                "ATTACH {} AS fleet_publish; COPY FROM DATABASE {METADATA_DB} TO fleet_publish; DETACH fleet_publish;",
                sql_str(&path.display().to_string())
            ));
            if res.is_err() {
                let _ = conn.execute_batch("DETACH DATABASE IF EXISTS fleet_publish");
            }
            let bytes = res.context("copying the catalog metadata").and_then(|_| Ok(std::fs::read(&path)?));
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(format!("{}.wal", path.display()));
            let bytes = bytes?;
            // The file is mostly empty blocks: ~5 MB gzips to ~50 KB.
            let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(bytes.len() / 64), flate2::Compression::fast());
            gz.write_all(&bytes)?;
            Ok((snap, Some(gz.finish()?)))
        })
        .await??;
        if let Some(gz) = gz {
            self.store.put(CATALOG_KEY, gz.into()).await?;
        }
        let m = Manifest {
            format: FORMAT,
            node_id: id.clone(),
            region: self.cfg.node.region.clone(),
            epoch: self.epoch,
            snapshot_id,
            published_at_ms: now_ms(),
            snapshot_grace_ms: self.cfg.coordinator.snapshot_grace.ms(),
            catalog_key: catalog_key(&self.cfg.node.region, id),
        };
        self.shared.put(&mkey, serde_json::to_vec(&m)?.into()).await?;
        *self.published.lock().map_err(|_| anyhow!("publish lock poisoned"))? = Some(snapshot_id);
        self.metrics.fleet_publishes.fetch_add(1, Ordering::Relaxed);
        Ok(m)
    }

    /// Another epoch in our manifest means another process uses our node id: the newest one wins,
    /// so this fails for the older one. A manifest not written for the grace is a stopped process's,
    /// whatever its epoch says (its clock may have stepped back).
    async fn must_reupload(&self, mkey: &str) -> Result<bool> {
        let Ok(Some((b, modified))) = self.shared.get_at_most(mkey, MAX_MANIFEST_BYTES).await else { return Ok(false) };
        let Ok(m) = serde_json::from_slice::<Head>(&b) else { return Ok(false) };
        if m.epoch == self.epoch {
            return Ok(false);
        }
        let stopped = now_ms() - modified > self.cfg.coordinator.snapshot_grace.ms();
        if m.epoch > self.epoch && !stopped {
            let id = &self.cfg.node.id;
            bail!(
                "node.id {id:?} is used by another node too: {mkey} was written by a process started later (at {}, this one \
                 started at {}), so that one publishes and this one does not; every node sharing storage.url needs its own node.id",
                m.epoch,
                self.epoch
            );
        }
        Ok(true)
    }

    /// `query.timeout` serves a refresh run by hand while `fleet.refresh_interval` is off.
    fn refresh_limit(&self) -> std::time::Duration {
        let f = &self.cfg.fleet.refresh_interval;
        if f.is_off() { self.cfg.query.timeout.0 } else { f.0 }
    }

    /// Past this age (ms) a copy may name files its publisher has deleted. A copy stays in the views
    /// until the next swap (up to two refresh intervals later), and a query that started before
    /// that swap runs up to `query.timeout`: both come off the smaller grace.
    fn stale_after(&self, m: &Manifest) -> i64 {
        m.snapshot_grace_ms.min(self.cfg.coordinator.snapshot_grace.ms())
            - 2 * self.cfg.fleet.refresh_interval.0.as_millis() as i64
            - self.cfg.query.timeout.ms()
    }

    fn fresh(&self, m: &Manifest, now: i64) -> bool {
        now - m.published_at_ms <= self.stale_after(m)
    }

    /// Returns how many other nodes queries now read. A failure or a copy left out counts once.
    pub async fn refresh_fleet(&self, now: i64) -> Result<usize> {
        let r = self.refresh(now).await;
        if !matches!(r, Ok(Refreshed { left_out: false, .. })) {
            self.metrics.fleet_errors.fetch_add(1, Ordering::Relaxed);
        }
        r.map(|r| r.nodes)
    }

    async fn refresh(&self, now: i64) -> Result<Refreshed> {
        let started = Instant::now();
        let limit = self.refresh_limit();
        let deadline = tokio::time::Instant::now() + limit;
        let past_limit = || anyhow!("the refresh took longer than {} ms (fleet.refresh_interval)", limit.as_millis());
        let mut st = self.fleet.lock().await;
        if !st.seen_loaded {
            match self.load_seen().await {
                Ok(seen) => {
                    st.seen = seen;
                    st.seen_loaded = true;
                }
                Err(e) => tracing::warn!(error = %format!("{e:#}"), "reading mat.fleet_seen failed; other nodes' rows count as new"),
            }
        }
        let own = self.cfg.node.id.as_str();
        let grace = self.cfg.coordinator.snapshot_grace.ms();
        let mut left_out = false;
        let mut found: Vec<Manifest> = vec![];
        let mut drop_reason: HashMap<String, &'static str> = HashMap::new();
        let listed = tokio::time::timeout_at(deadline, self.shared.list_modified("_fleet/")).await.unwrap_or_else(|_| Err(past_limit()));
        let list_failed = match listed {
            // Nothing is known about the others: keep what is attached.
            Err(e) => {
                found.extend(st.attached.iter().map(|c| c.m.clone()));
                Some(e.context("listing the fleet's manifests"))
            }
            Ok(list) => {
                let listed: HashSet<&str> =
                    list.iter().flat_map(|(k, _)| [k.as_str(), k.trim_start_matches("_fleet/").trim_end_matches(".json")]).collect();
                st.warned.retain(|k, _| listed.contains(k.as_str()));
                st.rejected.retain(|k, _| listed.contains(k.as_str()));
                for (key, modified) in list {
                    let Some(name) = key.strip_prefix("_fleet/").and_then(|k| k.strip_suffix(".json")) else { continue };
                    let stopped = now - modified > grace;
                    if name.contains('/') || name == own || stopped {
                        continue;
                    }
                    let prev = st.attached.iter().find(|c| c.m.node_id == name).map(|c| c.m.clone());
                    let read = tokio::time::timeout_at(deadline, self.read_manifest(&key)).await.unwrap_or_else(|_| Err(past_limit()));
                    let mut m = match read.and_then(|m| check_manifest(name, &m).map_err(|e| rejected(format!("{e:#}"))).map(|_| m)) {
                        Ok(m) => m,
                        Err(e) => {
                            let refused_for_content = is_rejected(&e);
                            let e = format!("{e:#}");
                            let first_time = st.warned.insert(key.clone(), e.clone()).as_ref() != Some(&e);
                            if first_time {
                                tracing::warn!(key, error = %e, "skipping a fleet manifest; its node's attached copy is kept while fresh");
                            }
                            // Bad content counts once; a passing failure counts every time.
                            left_out |= first_time || !refused_for_content;
                            found.extend(prev);
                            continue;
                        }
                    };
                    m.published_at_ms = m.published_at_ms.min(modified);
                    found.push(m);
                }
                None
            }
        };
        found.retain(|m| {
            let fresh = self.fresh(m, now);
            let stale = format!("stale {}", m.published_at_ms);
            if !fresh && st.warned.insert(m.node_id.clone(), stale.clone()).as_ref() != Some(&stale) {
                tracing::warn!(
                    node = %m.node_id, age_s = (now - m.published_at_ms) / 1000,
                    "skipping a fleet catalog copy too old to read safely: files it names may be deleted (see coordinator.snapshot_grace)"
                );
            }
            if !fresh {
                drop_reason.insert(m.node_id.clone(), WHY_STALE);
            }
            fresh
        });
        found.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        let cap = self.cfg.fleet.max_nodes as usize;
        if found.len() > cap {
            // Attached nodes keep their place, then the rest by id. A rejected copy goes last,
            // so it cannot hold a place a working node needs.
            let attached = |m: &Manifest| st.attached.iter().any(|c| c.m.node_id == m.node_id);
            let rejected = |m: &Manifest| st.rejected.get(&manifest_key(&m.node_id)) == Some(&(m.epoch, m.snapshot_id));
            found.sort_by_key(|m| (!attached(m), rejected(m)));
            for m in found.drain(cap..) {
                if st.warned.insert(m.node_id.clone(), WHY_CAPPED.into()).as_deref() != Some(WHY_CAPPED) {
                    tracing::warn!(node = %m.node_id, max_nodes = cap, "not attaching a fleet node: fleet.max_nodes is reached");
                    left_out = true;
                }
                drop_reason.insert(m.node_id, WHY_CAPPED);
            }
            found.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        }

        let mut next: Vec<Attached> = vec![];
        let mut earliest_new_sample: Vec<(String, i64)> = vec![];
        for m in found {
            let prev = st.attached.iter().find(|c| c.m.node_id == m.node_id).cloned();
            if let Some(c) = &prev
                && same_copy(&c.m, &m)
            {
                let seen = Seen { published_at_ms: m.published_at_ms.max(c.seen.published_at_ms), ..c.seen.clone() };
                next.push(Attached { m, seen, ..c.clone() });
                continue;
            }
            let fresh_prev = prev.filter(|c| self.fresh(&c.m, now));
            let rkey = (manifest_key(&m.node_id), m.epoch, m.snapshot_id);
            if st.rejected.get(&rkey.0) == Some(&(rkey.1, rkey.2)) {
                drop_reason.insert(m.node_id.clone(), WHY_REJECTED);
                next.extend(fresh_prev);
                continue;
            }
            if tokio::time::Instant::now() >= deadline {
                left_out = true;
                tracing::warn!(node = %m.node_id, error = %past_limit(), "not downloading a fleet catalog copy; keeping the previous one");
                next.extend(fresh_prev);
                continue;
            }
            // Past the grace, files added since may no longer be listed.
            let included = st.seen.get(&m.node_id).filter(|s| now - s.published_at_ms < s.grace_ms).cloned();
            st.next_alias += 1;
            let alias = format!("fleet_{}", st.next_alias);
            let path = self.fleet_dir().join(format!("{alias}.ducklake"));
            match self.attach_copy(&m, &alias, &path, included, deadline).await {
                Ok(c) => {
                    earliest_new_sample.extend(c.earliest_new_sample.map(|t| (alias.clone(), t)));
                    next.push(Attached { m, alias, path, seen: c.seen });
                }
                Err(e) => {
                    left_out = true;
                    st.retired.push(Retired { alias, path, detach_after: Instant::now() });
                    if is_rejected(&e) {
                        drop_reason.insert(m.node_id.clone(), WHY_REJECTED);
                        st.rejected.insert(rkey.0, (rkey.1, rkey.2));
                        tracing::error!(node = %m.node_id, snapshot = m.snapshot_id, error = %format!("{e:#}"), "rejecting another node's catalog copy");
                    } else {
                        drop_reason.insert(m.node_id.clone(), "attaching its catalog copy failed");
                        tracing::warn!(node = %m.node_id, error = %format!("{e:#}"), "attaching a fleet catalog copy failed; keeping the previous one");
                    }
                    next.extend(fresh_prev);
                }
            }
        }

        let now_at_swap = now + started.elapsed().as_millis() as i64;
        for c in next.iter().filter(|c| !self.fresh(&c.m, now_at_swap)) {
            drop_reason.insert(c.m.node_id.clone(), WHY_STALE);
        }
        let mut kept: Vec<Attached> = next.iter().filter(|c| self.fresh(&c.m, now_at_swap)).cloned().collect();
        let aliases = |v: &[Attached]| v.iter().map(|c| c.alias.clone()).collect::<Vec<_>>();
        let old = aliases(&st.attached);
        let old_nodes: Vec<String> = st.attached.iter().map(|c| c.m.node_id.clone()).collect();
        let (right_away, after_running_queries) = (Instant::now(), Instant::now() + self.cfg.query.timeout.0);
        if old != aliases(&kept) {
            let mut res = self.swap_views(aliases(&kept)).await;
            if let Err(e) = &res {
                // One broken copy must not keep the views on stale or dropped ones: rebuild them
                // from the copies that still answer, else from this node's own data alone.
                left_out = true;
                tracing::warn!(error = %format!("{e:#}"), "swapping the query views failed; rebuilding them from the copies that answer");
                let answering = self.aliases_that_answer(aliases(&kept)).await;
                for c in kept.iter().filter(|c| !answering.contains(&c.alias)) {
                    drop_reason.insert(c.m.node_id.clone(), "its catalog copy does not answer queries");
                }
                kept.retain(|c| answering.contains(&c.alias));
                res = self.swap_views(aliases(&kept)).await;
                if res.is_err() && !kept.is_empty() {
                    for c in &kept {
                        drop_reason.insert(c.m.node_id.clone(), "rebuilding the query views with its copy failed");
                    }
                    kept.clear();
                    res = self.swap_views(vec![]).await;
                }
            }
            if let Err(e) = res {
                // The views still name the previous copies: keep those, give up the new ones.
                st.retired.extend(next.into_iter().filter(|c| !old.contains(&c.alias)).map(|c| c.retire(right_away)));
                return Err(e.context("swapping the query views to the fleet's catalogs"));
            }
        }
        let in_views = aliases(&kept);
        let gone: Vec<Attached> = st.attached.drain(..).filter(|c| !in_views.contains(&c.alias)).collect();
        st.retired.extend(gone.into_iter().map(|c| c.retire(after_running_queries)));
        let never_read = next.into_iter().filter(|c| !in_views.contains(&c.alias) && !old.contains(&c.alias));
        st.retired.extend(never_read.map(|c| c.retire(right_away)));
        st.attached = kept;
        log_joined_and_left(&st.attached, &old_nodes, &drop_reason, now);
        self.detach_retired(&mut st).await?;
        self.note_late_rows(&mut st, &earliest_new_sample);
        let oldest = st.attached.iter().map(|c| c.m.published_at_ms).min().unwrap_or(0);
        self.metrics.fleet_nodes.store(st.attached.len() as u64, Ordering::Relaxed);
        self.metrics.fleet_oldest_published_ms.store(oldest.max(0) as u64, Ordering::Relaxed);
        match list_failed {
            Some(e) => Err(e),
            None => Ok(Refreshed { nodes: st.attached.len(), left_out }),
        }
    }

    async fn detach_retired(&self, st: &mut State) -> Result<()> {
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut st.retired).into_iter().partition(|r| r.detach_after <= now);
        st.retired = waiting;
        if due.is_empty() {
            return Ok(());
        }
        let conn = self.lake_conn()?;
        let still_attached = tokio::task::spawn_blocking(move || {
            due.into_iter()
                .filter(|r| match conn.execute_batch(&format!("DETACH DATABASE IF EXISTS {}", r.alias)) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&r.path);
                        let _ = std::fs::remove_file(format!("{}.wal", r.path.display()));
                        false
                    }
                    Err(e) => {
                        tracing::warn!(alias = r.alias.as_str(), error = %e, "detaching a replaced fleet catalog failed; will retry");
                        true
                    }
                })
                .collect::<Vec<_>>()
        })
        .await?;
        st.retired.extend(still_attached);
        Ok(())
    }

    /// Only once the rows are visible, against a fresh clock, as for a late local sample. The copies
    /// now in the views count as included from the tick that rewinds for them.
    fn note_late_rows(&self, st: &mut State, earliest_new_sample: &[(String, i64)]) {
        let settled = now_ms() - self.cfg.materialize.settle.ms();
        let in_views = |alias: &String| st.attached.iter().any(|c| &c.alias == alias);
        let late = earliest_new_sample.iter().filter(|(alias, t)| *t <= settled && in_views(alias)).map(|(_, t)| *t).min();
        let changed: Vec<(String, Seen)> = st
            .attached
            .iter()
            .filter(|c| st.seen.get(&c.m.node_id) != Some(&c.seen))
            .map(|c| (c.m.node_id.clone(), c.seen.clone()))
            .collect();
        for (node, s) in &changed {
            st.seen.insert(node.clone(), s.clone());
        }
        if late.is_some() || !changed.is_empty() {
            self.mat.note_fleet(late, changed);
        }
    }

    async fn load_seen(&self) -> Result<HashMap<String, Seen>> {
        let conn = self.lake_conn()?;
        tokio::task::spawn_blocking(move || -> Result<HashMap<String, Seen>> {
            let mut s = conn.prepare("SELECT node_id, catalog, snapshot_id, published_at_ms, grace_ms FROM mat.fleet_seen")?;
            let rows = s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Seen { catalog: r.get(1)?, snapshot_id: r.get(2)?, published_at_ms: r.get(3)?, grace_ms: r.get(4)? },
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?
    }

    /// What a manifest holds is [`Rejected`]; a failed GET is a passing failure.
    async fn read_manifest(&self, key: &str) -> Result<Manifest> {
        let (b, _) = self
            .shared
            .get_at_most(key, MAX_MANIFEST_BYTES)
            .await?
            .ok_or_else(|| rejected(format!("it is larger than {MAX_MANIFEST_BYTES} bytes")))?;
        let head: Head = serde_json::from_slice(&b).map_err(|e| rejected(format!("parsing: {e}")))?;
        if head.format != FORMAT {
            return Err(rejected(format!("manifest format {} (this build reads format {FORMAT})", head.format)));
        }
        serde_json::from_slice(&b).map_err(|e| rejected(format!("parsing: {e}")))
    }

    async fn swap_views(&self, aliases: Vec<String>) -> Result<()> {
        let conn = self.lake_conn()?;
        let (id, epoch) = (self.cfg.node.id.clone(), self.epoch);
        tokio::task::spawn_blocking(move || Node::create_views(&conn, &id, epoch, &aliases)).await?
    }

    async fn aliases_that_answer(&self, aliases: Vec<String>) -> HashSet<String> {
        let Ok(conn) = self.lake_conn() else { return HashSet::new() };
        tokio::task::spawn_blocking(move || aliases.into_iter().filter(|a| probe(&conn, a).is_ok()).collect()).await.unwrap_or_default()
    }

    /// After the download, every failure but writing the local file is [`Rejected`].
    async fn attach_copy(
        &self,
        m: &Manifest,
        alias: &str,
        path: &Path,
        included: Option<Seen>,
        deadline: tokio::time::Instant,
    ) -> Result<Copied> {
        let max = self.cfg.fleet.max_copy_bytes.0;
        let got = tokio::time::timeout_at(deadline, self.shared.get_at_most(&m.catalog_key, max))
            .await
            .map_err(|_| anyhow!("downloading {} took past the refresh's time limit (fleet.refresh_interval)", m.catalog_key))??;
        let (gz, _) = got.ok_or_else(|| too_big(max))?;
        let conn = self.lake_conn()?;
        let prefix = format!("{}/{}/{}/", self.shared.url_prefix, m.region, m.node_id);
        let (alias, path) = (alias.to_string(), path.to_path_buf());
        let (published_at_ms, grace_ms) = (m.published_at_ms, m.snapshot_grace_ms.min(self.cfg.coordinator.snapshot_grace.ms()));
        tokio::task::spawn_blocking(move || -> Result<Copied> {
            unpack(&gz, &path, max)?;
            inspect(&conn, &alias, &path, &prefix, included)
                .map(|(earliest_new_sample, catalog, snapshot_id)| Copied {
                    earliest_new_sample,
                    seen: Seen { catalog, snapshot_id, published_at_ms, grace_ms },
                })
                .map_err(|e| if is_rejected(&e) { e } else { rejected(format!("{e:#}")) })
        })
        .await?
    }

    /// Age in seconds of the oldest other-node catalog copy queries read (0 when alone).
    pub fn fleet_freshness_s(&self, now: i64) -> f64 {
        match self.metrics.fleet_oldest_published_ms.load(Ordering::Relaxed) as i64 {
            0 => 0.0,
            t => (now - t).max(0) as f64 / 1000.0,
        }
    }
}

/// A broken or oversized stream is [`Rejected`]; failing to write the local file is not.
fn unpack(gz: &[u8], path: &Path, max: u64) -> Result<()> {
    let mut out = std::fs::File::create(path).with_context(|| format!("writing {}", path.display()))?;
    let mut dec = flate2::read::GzDecoder::new(gz);
    let (mut buf, mut n) = (vec![0u8; 1 << 16], 0u64);
    loop {
        let k = match dec.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(rejected(format!("unpacking the catalog copy: {e}"))),
        };
        n += k as u64;
        if n > max {
            return Err(too_big(max));
        }
        out.write_all(&buf[..k]).with_context(|| format!("writing {}", path.display()))?;
    }
}

/// Checks the copy, then attaches it as `alias`. Returns the earliest sample time of rows not in
/// `included`, the publisher's catalog id and the copy's snapshot.
fn inspect(conn: &Connection, alias: &str, path: &Path, prefix: &str, included: Option<Seen>) -> Result<(Option<i64>, String, i64)> {
    let raw = format!("{alias}_raw");
    conn.execute_batch(&format!("ATTACH {} AS {raw} (TYPE duckdb, READ_ONLY)", sql_str(&path.display().to_string())))
        .context("opening the catalog copy")?;
    let checked = check_metadata(conn, &raw);
    conn.execute_batch(&format!("DETACH {raw}"))?;
    checked?;
    conn.execute_batch(&format!("ATTACH {} AS {alias} (READ_ONLY)", sql_str(&format!("ducklake:{}", path.display()))))
        .context("attaching the catalog copy")?;
    check_catalog(conn, alias, prefix)?;
    probe(conn, alias)?;
    let md = format!("__ducklake_metadata_{alias}");
    let (catalog, snapshot): (Option<String>, i64) = conn.query_row(
        &format!(
            "SELECT (SELECT min(schema_uuid)::VARCHAR FROM {md}.ducklake_schema WHERE schema_name = 'main' AND end_snapshot IS NULL),
                    (SELECT max(snapshot_id) FROM {md}.ducklake_snapshot)"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let catalog = catalog.unwrap_or_default();
    let since = included.filter(|b| !catalog.is_empty() && b.catalog == catalog && snapshot >= b.snapshot_id).map(|b| b.snapshot_id);
    Ok((earliest_sample(conn, alias, since)?, catalog, snapshot))
}

fn too_big(max: u64) -> anyhow::Error {
    rejected(format!("the catalog copy is larger than fleet.max_copy_bytes ({max} bytes)"))
}

/// A manifest must name itself: `_fleet/<node_id>.json`, valid ids, its copy under its own prefix.
fn check_manifest(name: &str, m: &Manifest) -> Result<()> {
    check_id("node_id", &m.node_id)?;
    check_id("region", &m.region)?;
    if m.node_id != name {
        bail!("it names node {:?} but is _fleet/{name}.json", m.node_id);
    }
    let want = catalog_key(&m.region, &m.node_id);
    if m.catalog_key != want {
        bail!("its catalog_key {:?} is not {want:?}", m.catalog_key);
    }
    if m.snapshot_grace_ms <= 0 {
        bail!("its snapshot_grace_ms {} is not positive", m.snapshot_grace_ms);
    }
    Ok(())
}

/// Only what DuckLake writes: DuckDB would run a view, macro or generated column when DuckLake
/// reads the catalog. DuckLake reads an inlined-data table that does not exist as a file.
fn check_metadata(conn: &Connection, db: &str) -> Result<()> {
    let counts: Vec<(&str, i64)> = conn.query_row(
        "SELECT (SELECT count(*) FROM duckdb_views() WHERE database_name = $1),
                (SELECT count(*) FROM duckdb_functions() WHERE database_name = $1),
                (SELECT count(*) FROM duckdb_sequences() WHERE database_name = $1),
                (SELECT count(*) FROM (SELECT type_name, logical_type FROM duckdb_types() WHERE database_name = $1
                    EXCEPT ALL SELECT type_name, logical_type FROM duckdb_types() WHERE database_name = 'system')),
                (SELECT count(*) FROM duckdb_indexes() WHERE database_name = $1),
                (SELECT count(*) FROM duckdb_columns() WHERE database_name = $1 AND is_generated),
                (SELECT count(*) FROM duckdb_schemas() WHERE database_name = $1 AND schema_name <> 'main'),
                (SELECT count(*) FROM duckdb_tables() WHERE database_name = $1 AND (schema_name <> 'main' OR NOT starts_with(table_name, 'ducklake_')))",
        [db],
        |r| {
            Ok(vec![
                ("views", r.get(0)?),
                ("functions or macros", r.get(1)?),
                ("sequences", r.get(2)?),
                ("types", r.get(3)?),
                ("indexes", r.get(4)?),
                ("generated columns", r.get(5)?),
                ("schemas other than main", r.get(6)?),
                ("tables not named ducklake_* in main", r.get(7)?),
            ])
        },
    )?;
    let found: Vec<String> = counts.iter().filter(|(_, n)| *n > 0).map(|(what, n)| format!("{n} {what}")).collect();
    if !found.is_empty() {
        return Err(rejected(format!("its metadata database holds {} (DuckLake writes only its own tables)", found.join(", "))));
    }
    let tables: BTreeSet<String> = conn
        .prepare("SELECT table_name FROM duckdb_tables() WHERE database_name = ?")?
        .query_map([db], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if tables.contains("ducklake_inlined_data_tables") {
        let named: Vec<String> = conn
            .prepare(&format!("SELECT DISTINCT table_name FROM {db}.main.ducklake_inlined_data_tables"))?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if let Some(t) = named.iter().find(|t| !tables.contains(*t)) {
            return Err(rejected(format!("its catalog names the inlined-data table {t:?}, which it does not hold")));
        }
    }
    for t in ["ducklake_view", "ducklake_macro"].into_iter().filter(|t| tables.contains(*t)) {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {db}.main.{t}"), [], |r| r.get(0))?;
        if n > 0 {
            return Err(rejected(format!("its catalog defines {n} {} (a node's catalog has none)", t.replace("ducklake_", "DuckLake "))));
        }
    }
    Ok(())
}

/// No views or macros, exactly this node's tables and columns, and every data and delete file
/// under the publisher's own `prefix`.
fn check_catalog(conn: &Connection, alias: &str, prefix: &str) -> Result<()> {
    let (views, macros): (i64, i64) = conn.query_row(
        "SELECT (SELECT count(*) FROM duckdb_views() WHERE database_name = $1),
                (SELECT count(*) FROM duckdb_functions() WHERE database_name = $1 AND function_type IN ('macro', 'table_macro'))",
        [alias],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if views + macros > 0 {
        return Err(rejected(format!("its catalog defines {views} views and {macros} macros (a node's catalog has none)")));
    }
    let columns = |db: &str| -> Result<BTreeSet<(String, String, String, String)>> {
        let mut s = conn.prepare("SELECT schema_name, table_name, column_name, data_type FROM duckdb_columns() WHERE database_name = ?")?;
        Ok(s.query_map([db], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?)
    };
    let (theirs, ours) = (columns(alias)?, columns("lake")?);
    if theirs != ours {
        let diff: Vec<String> = theirs.symmetric_difference(&ours).take(3).map(|(s, t, c, ty)| format!("{s}.{t}.{c} {ty}")).collect();
        return Err(rejected(format!("its tables and columns differ from this node's (e.g. {})", diff.join(", "))));
    }
    let tables: BTreeSet<&str> = ours.iter().map(|(_, t, _, _)| t.as_str()).collect();
    for t in tables {
        let mut s = conn.prepare(&format!("SELECT data_file, delete_file FROM ducklake_list_files({}, {})", sql_str(alias), sql_str(t)))?;
        let files: Vec<(String, Option<String>)> = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        for f in files.iter().flat_map(|(d, del)| std::iter::once(d).chain(del)) {
            if !f.starts_with(prefix) || f.split('/').any(|seg| seg == "..") {
                return Err(rejected(format!("its table {t} names the file {f}, outside the publisher's prefix {prefix}")));
            }
        }
    }
    Ok(())
}

/// Every table the views read binds with the columns they read.
fn probe(conn: &Connection, alias: &str) -> Result<()> {
    for t in Table::ALL {
        conn.execute_batch(&format!("SELECT {} FROM {alias}.{} LIMIT 0", t.column_names().join(", "), t.name()))
            .with_context(|| format!("reading {alias}.{}", t.name()))?;
    }
    Ok(())
}

/// From file statistics: of the L0 files added after snapshot `since` (compaction only rewrites
/// rows already counted), else of every current file. A file without statistics counts as
/// `i64::MIN`, so the stored points rewind to their earliest step.
fn earliest_sample(conn: &Connection, alias: &str, since: Option<i64>) -> Result<Option<i64>> {
    let md = format!("__ducklake_metadata_{alias}");
    let files = match since {
        Some(_) => "f.begin_snapshot > ? AND regexp_matches(f.path, '(^|/)l0-[^/]*$')",
        None => "f.end_snapshot IS NULL",
    };
    let sql = format!(
        "SELECT min(coalesce(TRY_CAST(s.min_value AS BIGINT), {min})) FROM {md}.ducklake_data_file f
         JOIN {md}.ducklake_table t ON t.table_id = f.table_id AND t.table_name = 'metrics_points' AND t.end_snapshot IS NULL
         LEFT JOIN {md}.ducklake_column c ON c.table_id = f.table_id AND c.column_name = 'timestamp_ms' AND c.end_snapshot IS NULL
         LEFT JOIN {md}.ducklake_file_column_stats s ON s.data_file_id = f.data_file_id AND s.column_id = c.column_id
         WHERE {files}",
        min = i64::MIN
    );
    let mut stmt = conn.prepare(&sql)?;
    let t: Option<i64> = match since {
        Some(s) => stmt.query_row([s], |r| r.get(0))?,
        None => stmt.query_row([], |r| r.get(0))?,
    };
    Ok(t)
}
