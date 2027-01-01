use std::path::{Path, PathBuf};

use crate::error::{MobiError, Result};

/// Standard filesystem paths used by mobi.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub keybinds_file: PathBuf,
    pub settings_file: PathBuf,
    pub data_dir: PathBuf,
    pub bookmarks_file: PathBuf,
    pub history_file: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    /// Resolve XDG-compliant config, data, and cache paths, creating directories if missing.
    pub fn resolve_and_ensure() -> Result<Self> {
        let base_config = dirs::config_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
            .ok_or_else(|| MobiError::Internal("unable to determine config directory".into()))?;
        let config_dir = base_config.join("mobi");

        let base_data = dirs::data_local_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            .ok_or_else(|| MobiError::Internal("unable to determine data directory".into()))?;
        let data_dir = base_data.join("mobi");

        let base_cache = dirs::cache_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
            .ok_or_else(|| MobiError::Internal("unable to determine cache directory".into()))?;
        let cache_dir = base_cache.join("mobi");

        std::fs::create_dir_all(&config_dir).map_err(|source| MobiError::Io {
            path: config_dir.clone(),
            source,
        })?;
        std::fs::create_dir_all(&data_dir).map_err(|source| MobiError::Io {
            path: data_dir.clone(),
            source,
        })?;
        std::fs::create_dir_all(&cache_dir).map_err(|source| MobiError::Io {
            path: cache_dir.clone(),
            source,
        })?;

        Ok(Self {
            keybinds_file: config_dir.join("keybinds.conf"),
            settings_file: config_dir.join("settings.conf"),
            config_dir,
            bookmarks_file: data_dir.join("bookmarks.json"),
            history_file: data_dir.join("history.json"),
            data_dir,
            cache_dir,
        })
    }

    /// Construct paths rooted at a custom directory (useful in tests).
    pub fn from_root(root: PathBuf) -> Self {
        let config_dir = root.join("config");
        let data_dir = root.join("data");
        let cache_dir = root.join("cache");
        Self {
            keybinds_file: config_dir.join("keybinds.conf"),
            settings_file: config_dir.join("settings.conf"),
            config_dir,
            bookmarks_file: data_dir.join("bookmarks.json"),
            history_file: data_dir.join("history.json"),
            data_dir,
            cache_dir,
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
    pub persistent_cache_enabled: bool,
    pub persistent_cache_max_documents: usize,
    pub persistent_cache_max_bytes: u64,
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
            persistent_cache_enabled: true,
            persistent_cache_max_documents: 5,
            persistent_cache_max_bytes: 64 * 1024 * 1024,
        }
    }
}

impl AppSettings {
    /// Load optional overrides from `~/.config/mobi/settings.conf`, keeping defaults if missing or invalid.
    pub fn load_or_default(path: &Path) -> Self {
        let mut s = Self::default();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return s;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "persistent_cache_enabled" => {
                    if let Ok(b) = val.parse::<bool>() {
                        s.persistent_cache_enabled = b;
                    }
                }
                "persistent_cache_max_documents" => {
                    if let Ok(n) = val.parse::<usize>() {
                        s.persistent_cache_max_documents = n.clamp(1, 64);
                    }
                }
                "persistent_cache_max_bytes" | "persistent_cache_max_size" => {
                    if let Ok(b) = val.parse::<u64>() {
                        s.persistent_cache_max_bytes = b.max(1024 * 1024);
                    }
                }
                "default_zoom" => {
                    if let Ok(z) = val.parse::<f64>()
                        && z.is_finite()
                    {
                        s.default_zoom = z.clamp(0.25, 5.0);
                    }
                }
                "render_cache_max_bytes" => {
                    if let Ok(b) = val.parse::<usize>() {
                        s.render_cache_max_bytes = b.max(16 * 1024 * 1024);
                    }
                }
                _ => {}
            }
        }
        s
    }
}
