use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{MobiError, Result};

const MAX_HISTORY_ENTRIES: usize = 100;

/// Exact reading spot saved per document in history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingPosition {
    pub page: usize,
    pub y_ratio: f64,
    pub x_ratio: f64,
    pub zoom: f64,
    #[serde(default = "default_fit_mode")]
    pub fit_mode: String,
}

fn default_fit_mode() -> String {
    "none".to_string()
}

/// A previously opened PDF document recorded in MRU order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub canonical_path: PathBuf,
    pub file_name: String,
    pub title: Option<String>,
    pub last_opened_at: u64,
    #[serde(default)]
    pub content_sha256: Option<String>,
    #[serde(default)]
    pub last_position: Option<ReadingPosition>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HistoryDatabase {
    version: u32,
    entries: Vec<HistoryEntry>,
}

/// Persistent recent-documents store ordered with the last opened document first.
#[derive(Debug)]
pub struct HistoryStore {
    storage_path: PathBuf,
    db: HistoryDatabase,
}

impl HistoryStore {
    pub fn load_or_create(storage_path: &Path) -> Result<Self> {
        if !storage_path.exists() {
            return Ok(Self {
                storage_path: storage_path.to_path_buf(),
                db: HistoryDatabase {
                    version: 1,
                    entries: Vec::new(),
                },
            });
        }

        let content = std::fs::read_to_string(storage_path).map_err(|source| MobiError::Io {
            path: storage_path.to_path_buf(),
            source,
        })?;
        if content.trim().is_empty() {
            return Ok(Self {
                storage_path: storage_path.to_path_buf(),
                db: HistoryDatabase {
                    version: 1,
                    entries: Vec::new(),
                },
            });
        }

        let db: HistoryDatabase = serde_json::from_str(&content).map_err(|err| {
            MobiError::BookmarkStorage(format!(
                "corrupt history file {}: {err}",
                storage_path.display()
            ))
        })?;

        Ok(Self {
            storage_path: storage_path.to_path_buf(),
            db,
        })
    }

    /// Record a document open, placing it at the top of the history list while
    /// preserving any previously saved reading position for that document.
    pub fn record_open(&mut self, canonical_path: &Path, title: Option<String>) -> Result<()> {
        self.record_open_with_hash(canonical_path, title, None)
    }

    pub fn record_open_with_hash(
        &mut self,
        canonical_path: &Path,
        title: Option<String>,
        content_sha256: Option<String>,
    ) -> Result<()> {
        let canonical = std::fs::canonicalize(canonical_path)
            .unwrap_or_else(|_| canonical_path.to_path_buf());
        let file_name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document.pdf")
            .to_string();

        let existing_idx = self.find_entry_index(&canonical, content_sha256.as_deref());
        let preserved_pos = existing_idx.and_then(|idx| self.db.entries[idx].last_position.clone());
        let preserved_hash = existing_idx
            .and_then(|idx| self.db.entries[idx].content_sha256.clone());

        if let Some(idx) = existing_idx {
            self.db.entries.remove(idx);
        }
        // Also deduplicate any stale path match.
        self.db.entries.retain(|e| e.canonical_path != canonical);

        self.db.entries.insert(
            0,
            HistoryEntry {
                canonical_path: canonical,
                file_name,
                title: title.filter(|s| !s.trim().is_empty()),
                last_opened_at: unix_now_millis(),
                content_sha256: content_sha256.or(preserved_hash),
                last_position: preserved_pos,
            },
        );
        self.db.entries.truncate(MAX_HISTORY_ENTRIES);
        self.save()
    }

    /// Persist the exact reading position for an opened document.
    pub fn update_position(
        &mut self,
        canonical_path: &Path,
        content_sha256: Option<&str>,
        pos: ReadingPosition,
    ) -> Result<()> {
        let canonical = std::fs::canonicalize(canonical_path)
            .unwrap_or_else(|_| canonical_path.to_path_buf());
        let clean = ReadingPosition {
            page: pos.page,
            y_ratio: pos.y_ratio.clamp(0.0, 1.0),
            x_ratio: pos.x_ratio.clamp(0.0, 1.0),
            zoom: pos.zoom.clamp(0.1, 10.0),
            fit_mode: match pos.fit_mode.as_str() {
                "width" | "height" => pos.fit_mode,
                _ => "none".to_string(),
            },
        };

        if let Some(idx) = self.find_entry_index(&canonical, content_sha256) {
            let entry = &mut self.db.entries[idx];
            entry.canonical_path = canonical;
            if let Some(h) = content_sha256 {
                entry.content_sha256 = Some(h.to_string());
            }
            entry.last_position = Some(clean);
            self.save()?;
        }
        Ok(())
    }

    /// Retrieve the saved reading position for a document (by path, or hash fallback).
    pub fn get_position(
        &self,
        canonical_path: &Path,
        content_sha256: Option<&str>,
    ) -> Option<ReadingPosition> {
        let canonical = std::fs::canonicalize(canonical_path)
            .unwrap_or_else(|_| canonical_path.to_path_buf());
        let idx = self.find_entry_index(&canonical, content_sha256)?;
        self.db.entries[idx].last_position.clone()
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.db.entries
    }

    /// Return the most recently opened document path that still exists on disk.
    pub fn latest_existing_path(&self) -> Option<&PathBuf> {
        self.db
            .entries
            .iter()
            .map(|e| &e.canonical_path)
            .find(|p| p.is_file())
    }

    /// Return the most recently opened document path regardless of current disk presence.
    pub fn latest_path(&self) -> Option<&PathBuf> {
        self.db.entries.first().map(|e| &e.canonical_path)
    }

    fn find_entry_index(&self, canonical_path: &Path, content_sha256: Option<&str>) -> Option<usize> {
        if let Some(pos) = self
            .db
            .entries
            .iter()
            .position(|e| e.canonical_path == canonical_path)
        {
            return Some(pos);
        }
        if let Some(hash) = content_sha256
            && !hash.is_empty()
        {
            return self
                .db
                .entries
                .iter()
                .position(|e| e.content_sha256.as_deref() == Some(hash));
        }
        None
    }

    fn save(&self) -> Result<()> {
        if let Some(parent) = self.storage_path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| MobiError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let json = serde_json::to_string_pretty(&self.db).map_err(|err| {
            MobiError::BookmarkStorage(format!("failed to serialize history: {err}"))
        })?;
        let tmp_path = self.storage_path.with_extension("json.tmp");
        std::fs::write(&tmp_path, json).map_err(|source| MobiError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        std::fs::rename(&tmp_path, &self.storage_path).map_err(|source| MobiError::Io {
            path: self.storage_path.clone(),
            source,
        })?;
        Ok(())
    }
}

fn unix_now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
