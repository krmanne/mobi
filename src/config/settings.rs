use std::path::PathBuf;

use crate::error::{MobiError, Result};

/// Standard filesystem paths used by mobi.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub keybinds_file: PathBuf,
    pub data_dir: PathBuf,
    pub bookmarks_file: PathBuf,
    pub history_file: PathBuf,
}

impl AppPaths {
    /// Resolve XDG-compliant config and data paths, creating directories if missing.
    pub fn resolve_and_ensure() -> Result<Self> {
        let base_config = dirs::config_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
            .ok_or_else(|| MobiError::Internal("unable to determine config directory".into()))?;
        let config_dir = base_config.join("mobi");

        let base_data = dirs::data_local_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            .ok_or_else(|| MobiError::Internal("unable to determine data directory".into()))?;
        let data_dir = base_data.join("mobi");

        std::fs::create_dir_all(&config_dir).map_err(|source| MobiError::Io {
            path: config_dir.clone(),
            source,
        })?;
        std::fs::create_dir_all(&data_dir).map_err(|source| MobiError::Io {
            path: data_dir.clone(),
            source,
        })?;

        Ok(Self {
            keybinds_file: config_dir.join("keybinds.conf"),
            config_dir,
            bookmarks_file: data_dir.join("bookmarks.json"),
            history_file: data_dir.join("history.json"),
            data_dir,
        })
    }

    /// Construct paths rooted at a custom directory (useful in tests).
    pub fn from_root(root: PathBuf) -> Self {
        let config_dir = root.join("config");
        let data_dir = root.join("data");
        Self {
            keybinds_file: config_dir.join("keybinds.conf"),
            config_dir,
            bookmarks_file: data_dir.join("bookmarks.json"),
            history_file: data_dir.join("history.json"),
            data_dir,
        }
    }
}

/// Runtime viewer settings.
#[derive(Debug, Clone)]
pub struct AppSettings {
    pub default_zoom: f64,
    pub min_zoom: f64,
    pub max_zoom: f64,
    pub zoom_step: f64,
    pub render_cache_pages: usize,
    pub render_cache_max_bytes: usize,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            default_zoom: 1.0,
            min_zoom: 0.25,
            max_zoom: 5.0,
            zoom_step: 0.15,
            render_cache_pages: 40,
            render_cache_max_bytes: 48 * 1024 * 1024,
        }
    }
}
