//! Update check against the GitHub releases API.
//!
//! The Electron original asked its own `/api/update/latest` endpoint and only
//! ever opened an external download page
//! (`public/js/modules/08-account/00-update-preview.js`). The native rewrite
//! has no backend of its own, so it asks GitHub directly for the latest
//! release tag and compares that with the crate version.
//!
//! The repository is private: anonymous requests usually answer `404`, which
//! simply means "no information available". Every non-200 answer is treated
//! that way, logged at debug level and never surfaced as an error toast.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// Latest release endpoint. GitHub requires a User-Agent header on API calls.
pub(crate) const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/md-mingdai/RustRadio/releases/latest";
/// Where the update toast and the FX console send the user.
pub(crate) const RELEASES_URL: &str = "https://github.com/md-mingdai/RustRadio/releases";

const USER_AGENT: &str = concat!("RustRadio/", env!("CARGO_PKG_VERSION"));
/// Whole-request budget for the background check.
const TIMEOUT: Duration = Duration::from_secs(8);

/// The only field of the release payload the shell needs.
#[derive(serde::Deserialize)]
struct LatestRelease {
    tag_name: String,
}

/// Run one check on a background thread.
///
/// The receiver yields `Some(tag_name)` when the API answered with a release
/// and `None` when no information is available (private repo, offline, bad
/// payload, …). `None` is also returned when the worker thread cannot be
/// spawned, so callers never block.
pub(crate) fn spawn_check() -> Option<Receiver<Option<String>>> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("mineradio-update-check".to_string())
        .spawn(move || {
            let tag = fetch_latest_tag();
            // The receiver is gone once the app quits; that is fine.
            let _ = tx.send(tag);
        });
    match spawned {
        Ok(_) => Some(rx),
        Err(err) => {
            tracing::debug!(?err, "update check: could not spawn worker thread");
            None
        }
    }
}

fn fetch_latest_tag() -> Option<String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(TIMEOUT)
        .build()
        .map_err(|err| tracing::debug!(?err, "update check: client build failed"))
        .ok()?;
    let response = client
        .get(LATEST_RELEASE_URL)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .map_err(|err| tracing::debug!(?err, "update check: request failed"))
        .ok()?;
    let status = response.status();
    if !status.is_success() {
        // A private repository answers 404 for anonymous requests; any other
        // non-200 means the same: no information available. Stay silent.
        tracing::debug!(%status, "update check: no release information available");
        return None;
    }
    match response.json::<LatestRelease>() {
        Ok(release) => Some(release.tag_name),
        Err(err) => {
            tracing::debug!(?err, "update check: malformed release payload");
            None
        }
    }
}

/// Strip a leading `v`/`V` from a release tag. Empty tags yield `None`.
pub(crate) fn normalize_tag(tag: &str) -> Option<String> {
    let tag = tag.trim();
    let tag = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag);
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

/// Numeric components of a version, ignoring pre-release and build suffixes
/// (`2.3.0-beta.1+build` -> `[2, 3, 0]`). Non-numeric parts count as `0`.
fn numeric_core(version: &str) -> Vec<u64> {
    version
        .split(|c: char| c == '-' || c == '+')
        .next()
        .unwrap_or(version)
        .split('.')
        .map(|part| part.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

/// Small manual semver comparison: is `latest` newer than `current`?
///
/// Missing components count as `0`, so `2.3` equals `2.3.0`.
pub(crate) fn is_newer(latest: &str, current: &str) -> bool {
    let latest = numeric_core(latest);
    let current = numeric_core(current);
    let len = latest.len().max(current.len());
    for i in 0..len {
        let a = latest.get(i).copied().unwrap_or(0);
        let b = current.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{is_newer, normalize_tag};

    #[test]
    fn strips_leading_v() {
        assert_eq!(normalize_tag("v2.3.0").as_deref(), Some("2.3.0"));
        assert_eq!(normalize_tag(" 2.3.0 ").as_deref(), Some("2.3.0"));
        assert_eq!(normalize_tag("v").as_deref(), None);
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("2.3.0", "2.2.0"));
        assert!(is_newer("2.10.1", "2.9.9"));
        assert!(!is_newer("2.2.0", "2.2.0"));
        assert!(!is_newer("2.1.9", "2.2.0"));
        assert!(!is_newer("2.2", "2.2.0"));
        assert!(is_newer("2.3.0-beta.1", "2.2.0"));
        assert!(!is_newer("2.2.0-rc.1", "2.2.0"));
    }
}
