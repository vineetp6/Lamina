//! Link watching in the bridge core (Req 38.4).
//!
//! `links_sync` points the file watcher at the files the open document links to. `links_poll`
//! reports the files that changed: containers that show them drop their cached image, so the
//! next frame reads the new file, and the UI is told to redraw.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use std::path::PathBuf;
use std::time::Instant;

use lamina_scene::AssetTable;

use super::AppCore;
use crate::dto::NotificationLevel;
use crate::events::BridgeEvent;
use crate::linkwatch::{collect_links, LinkWatcher, DEFAULT_DEBOUNCE};

/// Watcher state of one document.
#[derive(Default)]
pub struct LinkState {
    watcher: Option<LinkWatcher>,
    /// Set when the watcher could not be started, so it is not retried on every call.
    failed: bool,
}

impl AppCore {
    /// Watches the files the document links to. Call after the document or its links change.
    /// Returns the number of watched files.
    pub fn links_sync(&mut self) -> usize {
        let links = collect_links(&self.doc.graph, &AssetTable::default());
        if self.links.watcher.is_none() && !self.links.failed {
            match LinkWatcher::new(DEFAULT_DEBOUNCE) {
                Ok(w) => self.links.watcher = Some(w),
                Err(e) => {
                    self.links.failed = true;
                    self.notice(NotificationLevel::Warning, format!("linked files are not watched: {e}"));
                }
            }
        }
        let Some(w) = self.links.watcher.as_mut() else { return 0 };
        w.set_paths(links.into_keys());
        w.paths().count()
    }

    /// Handles changed linked files. Returns the files whose containers were reloaded.
    pub fn links_poll(&mut self, now: Instant) -> Vec<PathBuf> {
        let Some(w) = self.links.watcher.as_mut() else { return Vec::new() };
        let changed = w.poll(now);
        if changed.is_empty() {
            return changed;
        }
        let links = collect_links(&self.doc.graph, &AssetTable::default());
        let mut reloaded = Vec::new();
        for path in changed {
            let Some(nodes) = links.get(&path) else { continue };
            for id in nodes {
                self.builder.invalidate_mockup(*id);
            }
            self.notice(NotificationLevel::Info, format!("linked file changed: {}", path.display()));
            reloaded.push(path);
        }
        if !reloaded.is_empty() {
            self.events.push(BridgeEvent::LayersChanged);
        }
        reloaded
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::core::smartcontainer::ContentSourceDto;

    #[test]
    fn changed_linked_file_reloads_its_container_after_the_debounce() {
        let path = std::env::temp_dir().join(format!("lamina-app-links-{}.png", std::process::id()));
        let img = |v: u8| {
            let mut out = Vec::new();
            let px = vec![v; 4 * 4 * 4];
            use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
            PngEncoder::new(&mut out).write_image(&px, 4, 4, ExtendedColorType::Rgba8).unwrap();
            out
        };
        std::fs::write(&path, img(10)).unwrap();
        let mut c = AppCore::new();
        c.smart_container_create(ContentSourceDto::Linked(path.to_string_lossy().into_owned())).unwrap();
        assert_eq!(c.links_sync(), 1);
        assert!(c.links_poll(Instant::now()).is_empty());
        c.take_events();

        std::fs::write(&path, img(200)).unwrap();
        let mut got = Vec::new();
        let start = Instant::now();
        while got.is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
            got = c.links_poll(Instant::now());
        }
        assert_eq!(got, vec![path.clone()]);
        assert!(c.take_events().iter().any(|e| matches!(e, BridgeEvent::LayersChanged)));
        let _ = std::fs::remove_file(&path);
    }
}
