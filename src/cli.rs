use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Parser;

use crate::config::AppPaths;
use crate::error::{MobiError, Result};
use crate::history::HistoryStore;

/// Minimal, keyboard-driven PDF viewer.
#[derive(Debug, Parser)]
#[command(name = "mobi", version, about = "A minimal, keyboard-driven PDF viewer")]
pub struct CliArgs {
    /// Path to the PDF file to open (defaults to the last opened document if omitted).
    #[arg(value_name = "PDF_FILE")]
    pub file: Option<PathBuf>,

    /// Optional 1-indexed initial page to open.
    #[arg(short, long, value_name = "PAGE")]
    pub page: Option<usize>,

    /// Stay attached to the launching terminal instead of detaching.
    #[arg(long)]
    pub foreground: bool,

    /// Internal flag indicating this process is already detached.
    #[arg(long, hide = true)]
    pub detached: bool,

    /// Internal pipe file descriptor used to signal startup readiness.
    #[arg(long, hide = true, value_name = "FD")]
    pub startup_fd: Option<i32>,
}

/// Resolved launch options after validating the input PDF path.
#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub pdf_path: PathBuf,
    pub initial_page: Option<usize>,
    pub foreground: bool,
    pub detached: bool,
    pub startup_fd: Option<i32>,
}

/// Parse CLI arguments and validate the target PDF path before starting the GUI.
/// When no file argument is provided, resolves the most recently opened document from history.
pub fn parse_and_validate() -> Result<LaunchConfig> {
    let args = CliArgs::parse();
    let target_path = match args.file {
        Some(path) => path,
        None => {
            let paths = AppPaths::resolve_and_ensure()?;
            resolve_last_opened_from_history(&paths.history_file)?
        }
    };
    let mut cfg = validate_pdf_path(&target_path, args.page)?;
    cfg.foreground = args.foreground;
    cfg.detached = args.detached;
    cfg.startup_fd = args.startup_fd;
    Ok(cfg)
}

/// Resolve the most recently opened valid PDF from a history file.
pub fn resolve_last_opened_from_history(history_file: &Path) -> Result<PathBuf> {
    let store = HistoryStore::load_or_create(history_file)?;
    if let Some(existing) = store.latest_existing_path() {
        return Ok(existing.clone());
    }
    if let Some(missing) = store.latest_path() {
        return Err(MobiError::FileNotFound(missing.clone()));
    }
    Err(MobiError::Startup(
        "no PDF file specified and no previously opened document in history (usage: mobi <PDF_FILE>)"
            .into(),
    ))
}

/// Resolve and validate a PDF file path (supports relative paths, spaces, and `~/`).
pub fn validate_pdf_path(raw_path: &Path, initial_page: Option<usize>) -> Result<LaunchConfig> {
    let expanded = expand_tilde(raw_path);
    if !expanded.exists() {
        return Err(MobiError::FileNotFound(expanded));
    }
    let metadata = std::fs::metadata(&expanded).map_err(|source| MobiError::Io {
        path: expanded.clone(),
        source,
    })?;
    if !metadata.is_file() {
        return Err(MobiError::NotAFile(expanded));
    }

    // Verify readability and PDF header magic before starting the desktop window.
    let mut file = File::open(&expanded).map_err(|source| MobiError::Io {
        path: expanded.clone(),
        source,
    })?;
    let mut header = [0u8; 5];
    let n = file.read(&mut header).map_err(|source| MobiError::Io {
        path: expanded.clone(),
        source,
    })?;
    if n < 5 || &header != b"%PDF-" {
        return Err(MobiError::PdfOpen {
            path: expanded,
            message: "file is not a valid PDF (missing %PDF- header)".to_string(),
        });
    }

    let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
    Ok(LaunchConfig {
        pdf_path: canonical,
        initial_page: initial_page.map(|p| p.saturating_sub(1)),
        foreground: false,
        detached: false,
        startup_fd: None,
    })
}

fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if s == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    path.to_path_buf()
}
