//! The one startup release check (ADR-029).
//!
//! This is a read-only `GET` to GitHub's `releases/latest` endpoint. It never
//! downloads an asset, follows an asset link, installs anything or reports
//! anything about the user. Offline and failed checks are silent: callers only
//! ever see `Ok(None)` or an error they are free to ignore.
//!
//! The URL, headers and timeout live here so the network surface is one
//! function. Parsing and version comparison are pure helpers, exercised by unit
//! tests without any I/O.

use std::time::Duration;

use serde::Deserialize;

/// The only automatic network destination of the application.
pub const LATEST_URL: &str = "https://api.github.com/repos/LeandroMarceddu/lmdv-rs/releases/latest";
/// A stalled server must never hold a startup hostage.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(4);

/// Only the two fields the notice needs; GitHub's other fields are ignored.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
}

/// Extracts `(tag_name, html_url)` from a release response body.
///
/// Pure and testable: the HTTP layer hands it the raw text. A response that is
/// not a release object (an error body, an HTML captive portal, truncated JSON)
/// is an error, never a popup.
fn parse_release(body: &str) -> Result<(String, String), String> {
    let release: Release =
        serde_json::from_str(body).map_err(|error| format!("the release response could not be read: {error}"))?;
    if release.tag_name.is_empty() || release.html_url.is_empty() {
        return Err("the release response is missing its tag or page".to_owned());
    }
    Ok((release.tag_name, release.html_url))
}

/// The leading numeric components of a version tag, without an optional `v`.
///
/// A suffix such as `-beta.1` or `+build` ends the numeric part: `1.2.0-beta`
/// compares equal to `1.2.0`, so a prerelease of the running version is not
/// announced as an update. Missing components are zero when compared, so `v1.2`
/// and `1.2.0` are the same release. Garbage yields `None` and never triggers a
/// notice.
fn numeric_parts(tag: &str) -> Option<Vec<u64>> {
    let tag = tag.strip_prefix('v').or_else(|| tag.strip_prefix('V')).unwrap_or(tag);
    let mut parts = Vec::new();
    for component in tag.split('.') {
        let digits: String = component.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        parts.push(digits.parse::<u64>().ok()?);
        // A suffix ends the version: `-beta.1` must not add a fourth number.
        if digits.len() != component.len() {
            break;
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// Whether `latest` is a strictly newer version than `current`.
fn is_newer(latest: &str, current: &str) -> bool {
    let (Some(latest), Some(current)) = (numeric_parts(latest), numeric_parts(current)) else {
        return false;
    };
    for index in 0..latest.len().max(current.len()) {
        let left = latest.get(index).copied().unwrap_or(0);
        let right = current.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

/// Checks GitHub once for a release newer than `current`.
///
/// Returns `Some((tag_name, html_url))` only when a valid newer tag was found.
/// A failed request, an unparsable body and an equal/older tag are all normal
/// outcomes that callers must handle silently. The `html_url` is the release
/// page for a human to open; it is never fetched by this module.
pub fn check_latest(current: &str) -> Result<Option<(String, String)>, String> {
    let user_agent = format!("lmdv/{current}");
    let response = ureq::get(LATEST_URL)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &user_agent)
        .timeout(CHECK_TIMEOUT)
        .call()
        .map_err(|error| format!("the release check could not reach GitHub: {error}"))?;
    let body = response.into_string().map_err(|error| format!("the release response could not be read: {error}"))?;
    let (tag, url) = parse_release(&body)?;
    Ok(is_newer(&tag, current).then_some((tag, url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_tag_wins_with_or_without_a_v_prefix() {
        assert!(is_newer("v1.2.3", "1.2.2"));
        assert!(is_newer("1.2.3", "v1.2.2"));
        assert!(is_newer("v1.3.0", "v1.2.9"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(is_newer("1.2.2.1", "1.2.2"));
    }

    #[test]
    fn equal_and_older_tags_are_not_announced() {
        assert!(!is_newer("1.2.2", "1.2.2"));
        assert!(!is_newer("v1.2.2", "1.2.2"));
        assert!(!is_newer("1.2", "1.2.0"));
        assert!(!is_newer("1.2.1", "1.2.2"));
        assert!(!is_newer("2.0.0", "2.0.1"));
    }

    #[test]
    fn prereleases_of_the_running_version_are_not_newer() {
        assert!(!is_newer("v1.2.2-beta.1", "1.2.2"));
        assert!(!is_newer("1.2.2+build.7", "v1.2.2"));
        // A prerelease of a genuinely newer version still counts.
        assert!(is_newer("1.3.0-rc.1", "1.2.2"));
    }

    #[test]
    fn unparsable_tags_are_ignored() {
        assert!(!is_newer("nightly", "1.2.2"));
        assert!(!is_newer("", "1.2.2"));
        assert!(!is_newer("v1.2.3", "unknown"));
    }

    #[test]
    fn the_release_body_yields_only_the_tag_and_page() {
        let body = r#"{
            "url": "https://api.github.com/repos/LeandroMarceddu/lmdv-rs/releases/1",
            "tag_name": "v1.2.3",
            "name": "v1.2.3",
            "html_url": "https://github.com/LeandroMarceddu/lmdv-rs/releases/tag/v1.2.3",
            "assets": [{"name": "lmdv.tar.gz", "browser_download_url": "https://example.invalid/lmdv.tar.gz"}]
        }"#;
        assert_eq!(
            parse_release(body).unwrap(),
            ("v1.2.3".to_owned(), "https://github.com/LeandroMarceddu/lmdv-rs/releases/tag/v1.2.3".to_owned())
        );
    }

    #[test]
    fn a_bad_release_body_is_an_error_not_a_notice() {
        assert!(parse_release("{}").is_err());
        assert!(parse_release("not json").is_err());
        assert!(parse_release(r#"{"tag_name":"v1.2.3","html_url":""}"#).is_err());
        assert!(parse_release(r#"{"tag_name":"","html_url":"https://example.invalid"}"#).is_err());
    }
}
