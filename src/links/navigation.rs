use std::process::{Command, Stdio};

use url::Url;

use crate::error::{MobiError, Result};

const ALLOWED_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// Validate an external PDF URI against an explicit allowlist of safe schemes.
/// Rejects `javascript:`, `data:`, `vbscript:`, `file:`, and malformed URIs.
pub fn validate_external_uri(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(MobiError::Pdf("empty or malformed external URI".into()));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|e| MobiError::Pdf(format!("invalid external URI '{trimmed}': {e}")))?;
    let scheme = parsed.scheme().to_ascii_lowercase();

    if !ALLOWED_SCHEMES.contains(&scheme.as_str()) {
        return Err(MobiError::Pdf(format!(
            "blocked disallowed URI scheme '{scheme}'"
        )));
    }

    match scheme.as_str() {
        "http" | "https" => {
            if !parsed.has_host() {
                return Err(MobiError::Pdf(format!(
                    "external URL missing host: '{trimmed}'"
                )));
            }
        }
        "mailto" => {
            if parsed.path().trim().is_empty() {
                return Err(MobiError::Pdf("mailto URI missing recipient".into()));
            }
        }
        _ => unreachable!(),
    }

    Ok(parsed.to_string())
}

/// Open a validated external URL in the operating system's default handler (`xdg-open` on Linux).
pub fn open_external_url(raw: &str) -> Result<()> {
    let safe_url = validate_external_uri(raw)?;
    Command::new("xdg-open")
        .arg(&safe_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| MobiError::Internal(format!("failed to launch external URL handler: {e}")))?;
    Ok(())
}
