//! Lightweight clipboard watcher.
//!
//! One detached thread polls the clipboard every 350 ms, extracts HTTP(S) URLs
//! and emits `links-captured` with the new links. It can be switched on and off
//! at runtime from the UI. It keeps no memory of past links: the engine decides
//! whether a link is a duplicate, and says why it refuses it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use regex::Regex;
use tauri::{AppHandle, Emitter};
use url::Url;

use crate::models::CapturedLink;
use crate::resolver::guess_filename;

const POLL_INTERVAL: Duration = Duration::from_millis(350);
pub const EVENT_NAME: &str = "links-captured";

pub struct ClipboardWatcher {
    enabled: Arc<AtomicBool>,
    /// Set when the watcher turns on: the current clipboard is used as a
    /// baseline, so old text is not re-captured.
    seed: Arc<AtomicBool>,
}

impl ClipboardWatcher {
    pub fn start(app: AppHandle, enabled: bool) -> Self {
        let enabled_flag = Arc::new(AtomicBool::new(enabled));
        // When the watcher starts enabled, the first read only seeds the baseline
        // so whatever is already in the clipboard is not captured.
        let seed_flag = Arc::new(AtomicBool::new(enabled));

        let thread_enabled = enabled_flag.clone();
        let thread_seed = seed_flag.clone();

        std::thread::Builder::new()
            .name("siphon-clipboard".to_string())
            .spawn(move || {
                let mut clipboard = arboard::Clipboard::new().ok();
                let mut last_text = String::new();

                loop {
                    if !thread_enabled.load(Ordering::Relaxed) {
                        last_text.clear();
                        std::thread::sleep(POLL_INTERVAL);
                        continue;
                    }

                    if clipboard.is_none() {
                        clipboard = arboard::Clipboard::new().ok();
                    }

                    let text = match clipboard.as_mut().and_then(|c| c.get_text().ok()) {
                        Some(text) => text,
                        None => {
                            std::thread::sleep(POLL_INTERVAL);
                            continue;
                        }
                    };

                    let seeding = thread_seed.swap(false, Ordering::Relaxed);
                    if text == last_text && !seeding {
                        std::thread::sleep(POLL_INTERVAL);
                        continue;
                    }
                    last_text = text.clone();

                    let fresh: Vec<CapturedLink> = extract_links(&text);
                    if !seeding && !fresh.is_empty() {
                        let _ = app.emit(EVENT_NAME, fresh);
                    }

                    std::thread::sleep(POLL_INTERVAL);
                }
            })
            .ok();

        Self {
            enabled: enabled_flag,
            seed: seed_flag,
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if enabled {
            self.seed.store(true, Ordering::Relaxed);
        }
    }

    #[allow(dead_code)]
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)https?://[^\s<>“”"'`{}\[\]|\\^]+"#).expect("valid url regex")
    })
}

/// Extracts unique, valid HTTP(S) links from arbitrary text.
pub fn extract_links(text: &str) -> Vec<CapturedLink> {
    let mut unique: HashSet<String> = HashSet::new();
    let mut links = Vec::new();

    for found in url_regex().find_iter(text) {
        let raw = found
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"', '*']);

        let Ok(url) = Url::parse(raw) else { continue };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let Some(host) = url.host_str() else { continue };
        if host.is_empty() {
            continue;
        }

        let normalized = url.as_str().to_string();
        if !unique.insert(normalized.clone()) {
            continue;
        }

        links.push(CapturedLink {
            filename: guess_filename(&url),
            host: host.to_string(),
            url: normalized,
        });
    }

    links
}

#[cfg(test)]
mod tests {
    use super::extract_links;

    #[test]
    fn extracts_links_and_ignores_duplicates() {
        let text = "voici https://a.com/file.zip, et http://b.com/x/y.mkv. \
                    Encore https://a.com/file.zip et mailto:x@y.z";
        let links = extract_links(text);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].url, "https://a.com/file.zip");
        assert_eq!(links[0].filename, "file.zip");
        assert_eq!(links[1].host, "b.com");
    }

    #[test]
    fn strips_trailing_punctuation() {
        let links = extract_links("(https://c.com/a.zip)");
        assert_eq!(links[0].url, "https://c.com/a.zip");
    }
}
