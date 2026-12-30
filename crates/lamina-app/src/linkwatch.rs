//! Link watching (Req 38.4): watches the files that the document links to (Smart Container
//! files and linked assets) and reports the ones that changed, once their writes have settled.
//!
//! The watcher observes the parent folder of each linked file, because many editors save by
//! replacing the file, which removes a watch placed on the file itself. Events for other files
//! in the folder are ignored.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use lamina_scene::{AssetTable, ContentRef, NodeId, NodeKind, SceneGraph};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Default quiet time after the last event before a change is reported.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(250);

/// Linked files and the nodes that show them.
pub type LinkMap = BTreeMap<PathBuf, Vec<NodeId>>;

/// Linked file paths used by the document: Smart Container links, and linked assets with the
/// raster layers that use them. Assets nothing uses appear with no nodes.
pub fn collect_links(graph: &SceneGraph, assets: &AssetTable) -> LinkMap {
    let mut map = LinkMap::new();
    for n in graph.iter() {
        match &n.kind {
            NodeKind::SmartContainer { content: ContentRef::Linked(p), .. } if !p.is_empty() => {
                map.entry(PathBuf::from(p)).or_default().push(n.id);
            }
            NodeKind::RasterLayer { image, .. } => {
                let linked = assets.assets.iter().find(|a| &a.blob == image).and_then(|a| a.link_path.as_deref());
                if let Some(p) = linked.filter(|p| !p.is_empty()) {
                    map.entry(PathBuf::from(p)).or_default().push(n.id);
                }
            }
            _ => {}
        }
    }
    for a in &assets.assets {
        if let Some(p) = a.link_path.as_deref().filter(|p| !p.is_empty()) {
            map.entry(PathBuf::from(p)).or_default();
        }
    }
    for nodes in map.values_mut() {
        nodes.sort();
    }
    map
}

/// Collapses bursts of events: a path is ready once `delay` has passed since its last event.
#[derive(Debug)]
pub struct Debouncer {
    delay: Duration,
    last: HashMap<PathBuf, Instant>,
}

impl Debouncer {
    pub fn new(delay: Duration) -> Self {
        Self { delay, last: HashMap::new() }
    }

    /// Records an event for `path` at `now`.
    pub fn note(&mut self, path: PathBuf, now: Instant) {
        self.last.insert(path, now);
    }

    /// Paths whose last event is at least `delay` old. They are removed from the pending set.
    pub fn take_ready(&mut self, now: Instant) -> Vec<PathBuf> {
        let delay = self.delay;
        let mut ready: Vec<PathBuf> =
            self.last.iter().filter(|(_, t)| now.saturating_duration_since(**t) >= delay).map(|(p, _)| p.clone()).collect();
        ready.sort();
        for p in &ready {
            self.last.remove(p);
        }
        ready
    }

    pub fn pending(&self) -> usize {
        self.last.len()
    }
}

/// File watcher for linked assets.
pub struct LinkWatcher {
    watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<Event>>,
    /// Linked file paths being watched.
    files: BTreeSet<PathBuf>,
    /// Folders with an active watch and how many linked files each serves.
    dirs: BTreeMap<PathBuf, usize>,
    debounce: Debouncer,
}

fn parent_of(p: &Path) -> PathBuf {
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn relevant(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) | EventKind::Any)
}

impl LinkWatcher {
    pub fn new(debounce: Duration) -> notify::Result<Self> {
        let (tx, rx) = channel();
        let watcher = notify::recommended_watcher(move |res| {
            // The receiver is gone only when the watcher is being dropped.
            let _ = tx.send(res);
        })?;
        Ok(Self { watcher, rx, files: BTreeSet::new(), dirs: BTreeMap::new(), debounce: Debouncer::new(debounce) })
    }

    /// Paths currently watched.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(PathBuf::as_path)
    }

    /// Makes `paths` the watched set. Files in folders that do not exist are skipped and
    /// picked up by a later call once the folder appears.
    pub fn set_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let wanted: BTreeSet<PathBuf> = paths.into_iter().collect();
        for gone in self.files.difference(&wanted).cloned().collect::<Vec<_>>() {
            self.files.remove(&gone);
            let dir = parent_of(&gone);
            if let Some(n) = self.dirs.get_mut(&dir) {
                *n -= 1;
                if *n == 0 {
                    self.dirs.remove(&dir);
                    // A folder that vanished has no watch left to remove.
                    let _ = self.watcher.unwatch(&dir);
                }
            }
        }
        for new in wanted.difference(&self.files.clone()) {
            let dir = parent_of(new);
            if !self.dirs.contains_key(&dir) {
                if self.watcher.watch(&dir, RecursiveMode::NonRecursive).is_err() {
                    continue;
                }
                self.dirs.insert(dir.clone(), 0);
            }
            if let Some(n) = self.dirs.get_mut(&dir) {
                *n += 1;
            }
            self.files.insert(new.clone());
        }
    }

    fn matching(&self, event_path: &Path) -> Option<PathBuf> {
        self.files.iter().find(|f| same_file(f, event_path)).cloned()
    }

    /// Reads pending events and returns the linked files whose changes have settled at `now`.
    pub fn poll(&mut self, now: Instant) -> Vec<PathBuf> {
        while let Ok(res) = self.rx.try_recv() {
            let Ok(ev) = res else { continue };
            if !relevant(&ev.kind) {
                continue;
            }
            for p in &ev.paths {
                if let Some(f) = self.matching(p) {
                    self.debounce.note(f, now);
                }
            }
        }
        self.debounce.take_ready(now)
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        // A removed file cannot be canonicalised: compare its folder and name instead.
        _ => a.file_name() == b.file_name() && match (parent_of(a).canonicalize(), parent_of(b).canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{AssetMeta, BlobRef, Node, TileMeta};

    #[test]
    fn debouncer_waits_for_quiet_and_merges_bursts() {
        let mut d = Debouncer::new(Duration::from_millis(100));
        let t0 = Instant::now();
        d.note("a".into(), t0);
        d.note("a".into(), t0 + Duration::from_millis(60));
        d.note("b".into(), t0 + Duration::from_millis(10));
        assert!(d.take_ready(t0 + Duration::from_millis(90)).is_empty());
        assert_eq!(d.take_ready(t0 + Duration::from_millis(115)), vec![PathBuf::from("b")]);
        assert_eq!(d.take_ready(t0 + Duration::from_millis(165)), vec![PathBuf::from("a")]);
        assert_eq!(d.pending(), 0);
    }

    #[test]
    fn links_come_from_containers_and_linked_assets() {
        let mut g = SceneGraph::new();
        let root = g.root();
        let ab = g.insert(root, 0, Node::artboard("A", Size::new(10.0, 10.0))).unwrap();
        let sc = g
            .insert(ab, 0, Node::new("c", NodeKind::SmartContainer { content: ContentRef::Linked("x/a.png".into()), filters: vec![], warp: None }))
            .unwrap();
        let blob = BlobRef("b1".into());
        let rl = g
            .insert(ab, 1, Node::new("r", NodeKind::RasterLayer { image: blob.clone(), tiles: TileMeta::default(), alpha_lock: false }))
            .unwrap();
        let assets = AssetTable {
            assets: vec![
                AssetMeta { blob, link_path: Some("x/b.png".into()), hash: String::new() },
                AssetMeta { blob: BlobRef("b2".into()), link_path: Some("x/c.png".into()), hash: String::new() },
                AssetMeta { blob: BlobRef("b3".into()), link_path: None, hash: String::new() },
            ],
        };
        let m = collect_links(&g, &assets);
        assert_eq!(m.get(Path::new("x/a.png")), Some(&vec![sc]));
        assert_eq!(m.get(Path::new("x/b.png")), Some(&vec![rl]));
        assert_eq!(m.get(Path::new("x/c.png")), Some(&vec![]));
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn watcher_reports_a_changed_linked_file_once_after_the_delay() {
        let dir = std::env::temp_dir().join(format!("lamina-linkwatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let linked = dir.join("linked.png");
        let other = dir.join("other.png");
        std::fs::write(&linked, b"1").unwrap();
        std::fs::write(&other, b"1").unwrap();

        let mut w = LinkWatcher::new(Duration::from_millis(50)).unwrap();
        w.set_paths([linked.clone()]);
        assert_eq!(w.paths().count(), 1);
        std::fs::write(&other, b"changed").unwrap();
        std::fs::write(&linked, b"2").unwrap();
        std::fs::write(&linked, b"3").unwrap();

        let mut got = Vec::new();
        let start = Instant::now();
        while got.is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(60));
            got = w.poll(Instant::now());
        }
        assert_eq!(got, vec![linked.clone()]);
        // The burst was merged and the other file was ignored.
        std::thread::sleep(Duration::from_millis(200));
        assert!(w.poll(Instant::now()).is_empty());

        w.set_paths([]);
        assert_eq!(w.paths().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
