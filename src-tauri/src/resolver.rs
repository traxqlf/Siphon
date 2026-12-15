//! Extensible link resolution layer.
//!
//! The queue never calls aria2c with a raw URL: it asks a [`LinkResolver`] for a
//! [`ResolvedLink`]. Future plugins (yt-dlp, AllDebrid, Real-Debrid) only add a
//! new implementation of the trait and register it in [`ResolverRegistry`],
//! without touching the queue or the RPC client.

use std::fmt;

use url::Url;

/// What a resolver hands over to aria2c.
#[derive(Clone, Debug)]
pub struct ResolvedLink {
    /// Final URL aria2c should fetch (direct link, or debrided link).
    pub url: String,
    /// Filename hint (aria2c `out` option). `None` lets aria2c decide.
    pub filename: Option<String>,
    /// Extra HTTP headers (`name`, `value`) for resolvers that need them.
    pub headers: Vec<(String, String)>,
    /// Identifier of the resolver that produced this link (logs / future UI badge).
    #[allow(dead_code)]
    pub resolver: &'static str,
}

#[derive(Debug, Clone)]
pub struct ResolveError {
    pub message: String,
}

impl ResolveError {
    #[allow(dead_code)]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ResolveError {}

/// A resolver turns a captured URL into something aria2c can download.
///
/// Implementations must be cheap and non-blocking for direct links. A resolver
/// that needs network calls (debrid API, yt-dlp metadata) can do so, because
/// `resolve` is called from an async Tauri command on a worker task.
pub trait LinkResolver: Send + Sync {
    /// Stable identifier, used for logs and for the UI badge later.
    fn id(&self) -> &'static str;

    /// Returns `true` if this resolver wants to handle the link.
    fn can_handle(&self, url: &Url) -> bool;

    /// Produce the aria2c-ready link.
    fn resolve(&self, url: &Url) -> Result<ResolvedLink, ResolveError>;
}

/// Pass-through resolver: the URL goes to aria2c untouched.
pub struct DirectLinkResolver;

impl LinkResolver for DirectLinkResolver {
    fn id(&self) -> &'static str {
        "direct"
    }

    fn can_handle(&self, url: &Url) -> bool {
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
    }

    fn resolve(&self, url: &Url) -> Result<ResolvedLink, ResolveError> {
        Ok(ResolvedLink {
            url: url.as_str().to_string(),
            filename: Some(guess_filename(url)),
            headers: Vec::new(),
            resolver: self.id(),
        })
    }
}

/// Ordered list of resolvers, with [`DirectLinkResolver`] as the fallback.
pub struct ResolverRegistry {
    resolvers: Vec<Box<dyn LinkResolver>>,
    fallback: DirectLinkResolver,
}

impl ResolverRegistry {
    pub fn with_defaults() -> Self {
        Self {
            resolvers: Vec::new(),
            fallback: DirectLinkResolver,
        }
    }

    /// Register a plugin resolver. It is tried before the direct fallback, in
    /// registration order.
    #[allow(dead_code)]
    pub fn register(&mut self, resolver: Box<dyn LinkResolver>) {
        self.resolvers.push(resolver);
    }

    pub fn resolve(&self, url: &Url) -> Result<ResolvedLink, ResolveError> {
        for resolver in &self.resolvers {
            if resolver.can_handle(url) {
                return resolver.resolve(url);
            }
        }
        self.fallback.resolve(url)
    }
}

/// Best-effort filename from a URL path, e.g.
/// `https://cdn.site/files/My%20Video.mp4?token=1` -> `My Video.mp4`.
pub fn guess_filename(url: &Url) -> String {
    if let Some(segments) = url.path_segments() {
        let last = segments.filter(|s| !s.is_empty()).next_back();
        if let Some(raw) = last {
            let decoded = percent_decode(raw);
            let name = decoded.trim().trim_matches('/');
            if !name.is_empty() {
                return sanitize(name);
            }
        }
    }

    let host = url
        .host_str()
        .unwrap_or("fichier")
        .trim_start_matches("www.")
        .to_string();
    format!("{host}.bin")
}

fn sanitize(name: &str) -> String {
    name.replace(['/', '\\', '\0'], "_")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(raw: &str) -> ResolvedLink {
        ResolverRegistry::with_defaults()
            .resolve(&Url::parse(raw).unwrap())
            .unwrap()
    }

    #[test]
    fn direct_resolver_keeps_the_url() {
        let link = resolve("https://example.com/a/b.zip?x=1");
        assert_eq!(link.url, "https://example.com/a/b.zip?x=1");
        assert_eq!(link.filename.as_deref(), Some("b.zip"));
        assert_eq!(link.resolver, "direct");
    }

    #[test]
    fn filename_is_decoded_and_host_is_a_fallback() {
        assert_eq!(guess_filename(&Url::parse("https://e.com/a/My%20File.mkv").unwrap()), "My File.mkv");
        assert_eq!(guess_filename(&Url::parse("https://www.e.com/").unwrap()), "e.com.bin");
    }
}
