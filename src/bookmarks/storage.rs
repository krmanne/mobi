use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{MobiError, Result};

/// Saved reading position for a single bookmark letter within a PDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkPosition {
    pub page: usize,
    pub y_ratio: f64,
    pub x_ratio: f64,
    pub zoom: f64,
    pub updated_at: u64,
}

/// DTO sent to the frontend for UI status / quick feedback.
#[derive(Debug, Clone, Serialize)]
pub struct BookmarkEntryDto {
    pub letter: char,
    pub page: usize,
    pub y_ratio: f64,
    pub x_ratio: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentBookmarks {
    pub canonical_path: PathBuf,
    pub content_sha256: String,
    pub slots: BTreeMap<char, BookmarkPosition>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BookmarkDatabase {
    version: u32,
    documents: Vec<DocumentBookmarks>,
}

/// Persistent per-document positional bookmark store.
/// Associates bookmarks by canonical path and content SHA-256 so bookmarks
/// survive both live recompilation (same path, new hash) and file renames/moves
/// (same hash, new path).
#[derive(Debug)]
pub struct BookmarkStore {
    storage_path: PathBuf,
    db: BookmarkDatabase,
}

impl BookmarkStore {
    pub fn load_or_create(storage_path: &Path) -> Result<Self> {
        if !storage_path.exists() {
            return Ok(Self {
                storage_path: storage_path.to_path_buf(),
                db: BookmarkDatabase {
                    version: 1,
                    documents: Vec::new(),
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
                db: BookmarkDatabase {
                    version: 1,
                    documents: Vec::new(),
                },
            });
        }

        let db: BookmarkDatabase = serde_json::from_str(&content).map_err(|err| {
            MobiError::BookmarkStorage(format!(
                "corrupt bookmark file {}: {err}",
                storage_path.display()
            ))
        })?;

        Ok(Self {
            storage_path: storage_path.to_path_buf(),
            db,
        })
    }

    /// Reconcile path/hash for a newly opened or reloaded document (migrating path on rename/move).
    pub fn register_document(&mut self, canonical_path: &Path, content_sha256: &str) -> Result<()> {
        if let Some(idx) = self.find_doc_index(canonical_path, content_sha256) {
            let doc = &mut self.db.documents[idx];
            let mut changed = false;
            if doc.canonical_path != canonical_path {
                doc.canonical_path = canonical_path.to_path_buf();
                changed = true;
            }
            if !content_sha256.is_empty() && doc.content_sha256 != content_sha256 {
                doc.content_sha256 = content_sha256.to_string();
                changed = true;
            }
            if changed {
                self.save()?;
            }
        }
        Ok(())
    }

    pub fn set_bookmark(
        &mut self,
        canonical_path: &Path,
        content_sha256: &str,
        letter: char,
        pos: BookmarkPosition,
    ) -> Result<BookmarkPosition> {
        if !letter.is_ascii_alphabetic() {
            return Err(MobiError::BookmarkStorage(format!(
                "bookmark slot '{letter}' must be an alphabetic letter"
            )));
        }

        let pos = BookmarkPosition {
            page: pos.page,
            y_ratio: pos.y_ratio.clamp(0.0, 1.0),
            x_ratio: pos.x_ratio.clamp(0.0, 1.0),
            zoom: pos.zoom,
            updated_at: if pos.updated_at == 0 {
                unix_now()
            } else {
                pos.updated_at
            },
        };

        if let Some(idx) = self.find_doc_index(canonical_path, content_sha256) {
            let doc = &mut self.db.documents[idx];
            doc.canonical_path = canonical_path.to_path_buf();
            if !content_sha256.is_empty() {
                doc.content_sha256 = content_sha256.to_string();
            }
            doc.slots.insert(letter, pos.clone());
        } else {
            let mut slots = BTreeMap::new();
            slots.insert(letter, pos.clone());
            self.db.documents.push(DocumentBookmarks {
                canonical_path: canonical_path.to_path_buf(),
                content_sha256: content_sha256.to_string(),
                slots,
            });
        }

        self.save()?;
        Ok(pos)
    }

    pub fn get_bookmark(
        &mut self,
        canonical_path: &Path,
        content_sha256: &str,
        letter: char,
    ) -> Result<Option<BookmarkPosition>> {
        let Some(idx) = self.find_doc_index(canonical_path, content_sha256) else {
            return Ok(None);
        };
        let doc = &mut self.db.documents[idx];
        let mut migrated = false;
        if doc.canonical_path != canonical_path {
            doc.canonical_path = canonical_path.to_path_buf();
            migrated = true;
        }
        if doc.content_sha256 != content_sha256 {
            doc.content_sha256 = content_sha256.to_string();
            migrated = true;
        }
        let result = doc.slots.get(&letter).cloned();
        if migrated {
            self.save()?;
        }
        Ok(result)
    }

    pub fn list_bookmarks(
        &self,
        canonical_path: &Path,
        content_sha256: &str,
    ) -> Vec<BookmarkEntryDto> {
        let Some(idx) = self.find_doc_index(canonical_path, content_sha256) else {
            return Vec::new();
        };
        self.db.documents[idx]
            .slots
            .iter()
            .map(|(letter, pos)| BookmarkEntryDto {
                letter: *letter,
                page: pos.page,
                y_ratio: pos.y_ratio,
                x_ratio: pos.x_ratio,
                zoom: pos.zoom,
            })
            .collect()
    }

    pub fn delete_bookmark(
        &mut self,
        canonical_path: &Path,
        content_sha256: &str,
        letter: char,
    ) -> Result<bool> {
        let Some(idx) = self.find_doc_index(canonical_path, content_sha256) else {
            return Ok(false);
        };
        let removed = self.db.documents[idx].slots.remove(&letter).is_some();
        if removed {
            if self.db.documents[idx].slots.is_empty() {
                self.db.documents.remove(idx);
            }
            self.save()?;
        }
        Ok(removed)
    }

    fn find_doc_index(&self, canonical_path: &Path, content_sha256: &str) -> Option<usize> {
        if let Some(pos) = self
            .db
            .documents
            .iter()
            .position(|d| d.canonical_path == canonical_path)
        {
            return Some(pos);
        }
        if !content_sha256.is_empty() {
            return self
                .db
                .documents
                .iter()
                .position(|d| d.content_sha256 == content_sha256);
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
            MobiError::BookmarkStorage(format!("failed to serialize bookmarks: {err}"))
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

/// Compute SHA-256 hex digest of a file using buffered streaming I/O.
pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let file = File::open(path).map_err(|source| MobiError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|source| MobiError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
