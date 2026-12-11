use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Shipped default configuration embedded at compile time so the binary
/// works even outside the source checkout.
pub const DEFAULT_CONFIG_TOML: &str = include_str!("../config/mymail.example.toml");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSection {
    pub app_root: String,
    pub theme: String,
    pub accent_color: String,
    pub demo_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageSection {
    pub data_dir: String,
    pub database_file: String,
    pub sync_limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkSection {
    pub timeout_secs: u64,
    pub auto_sync_minutes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoggingSection {
    pub level: String,
    pub log_dir: String,
    pub retention_days: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetricsSection {
    pub default_window_days: u32,
    pub bucket_minutes: u32,
    pub max_files_scanned: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RawConfig {
    pub app: AppSection,
    pub storage: StorageSection,
    pub network: NetworkSection,
    pub logging: LoggingSection,
    pub metrics: MetricsSection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedTheme {
    pub mode: String,
    pub is_dark: bool,
    pub accent_color: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub app_root: PathBuf,
    pub config_source: String,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub log_dir: PathBuf,
    pub theme: String,
    pub accent_color: String,
    pub demo_mode: bool,
    pub sync_limit: u32,
    pub timeout_secs: u64,
    pub auto_sync_minutes: u32,
    pub log_level: String,
    pub retention_days: u32,
    pub default_window_days: u32,
    pub bucket_minutes: u32,
    pub max_files_scanned: u32,
}

impl AppConfig {
    /// Load configuration using environment overrides > selected config file > shipped defaults.
    pub fn load() -> Result<Self, String> {
        let env_pairs: Vec<(String, String)> = env::vars().collect();
        Self::load_with_env(&env_pairs, None)
    }

    /// Load configuration with an explicit environment slice and optional fallback app_root (for tests).
    pub fn load_with_env(
        env_vars: &[(String, String)],
        fallback_root: Option<&Path>,
    ) -> Result<Self, String> {
        let get_env = |key: &str| -> Option<String> {
            env_vars
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        let mut base_root = match get_env("MYMAIL_APP_ROOT") {
            Some(v) if !v.trim().is_empty() => {
                let p = PathBuf::from(v.trim());
                if !p.is_absolute() {
                    return Err("MYMAIL_APP_ROOT must be an absolute path".to_string());
                }
                p
            }
            _ => match fallback_root {
                Some(p) => p.to_path_buf(),
                None => discover_app_root(),
            },
        };

        let (raw_text, config_source, config_dir) = if let Some(explicit) = get_env("MYMAIL_CONFIG")
        {
            let trimmed = explicit.trim();
            if trimmed.is_empty() {
                return Err("MYMAIL_CONFIG cannot be empty when set".to_string());
            }
            let path = PathBuf::from(trimmed);
            if !path.is_absolute() {
                return Err("MYMAIL_CONFIG must be an absolute file path".to_string());
            }
            let content = fs::read_to_string(&path).map_err(|e| {
                format!("Failed to read MYMAIL_CONFIG ({}): {e}", path.display())
            })?;
            let dir = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| base_root.clone());
            (content, path.display().to_string(), dir)
        } else {
            let local_path = base_root.join("config/mymail.local.toml");
            let example_path = base_root.join("config/mymail.example.toml");
            if local_path.is_file() {
                let content = fs::read_to_string(&local_path).map_err(|e| {
                    format!("Failed to read {}: {e}", local_path.display())
                })?;
                (
                    content,
                    local_path.display().to_string(),
                    base_root.join("config"),
                )
            } else if example_path.is_file() {
                let content = fs::read_to_string(&example_path).map_err(|e| {
                    format!("Failed to read {}: {e}", example_path.display())
                })?;
                (
                    content,
                    example_path.display().to_string(),
                    base_root.join("config"),
                )
            } else {
                (
                    DEFAULT_CONFIG_TOML.to_string(),
                    "embedded-defaults".to_string(),
                    base_root.clone(),
                )
            }
        };

        let mut raw: RawConfig = toml::from_str(&raw_text)
            .map_err(|e| format!("Invalid TOML in {config_source}: {e}"))?;

        if !raw.app.app_root.trim().is_empty() && get_env("MYMAIL_APP_ROOT").is_none() {
            base_root = resolve_relative(&config_dir, raw.app.app_root.trim());
        }

        // Apply environment overrides (highest precedence).
        if let Some(v) = get_env("MYMAIL_THEME") {
            raw.app.theme = v;
        }
        if let Some(v) = get_env("MYMAIL_ACCENT_COLOR") {
            raw.app.accent_color = v;
        }
        if let Some(v) = get_env("MYMAIL_DEMO_MODE") {
            raw.app.demo_mode = parse_bool(&v, "MYMAIL_DEMO_MODE")?;
        }
        if let Some(v) = get_env("MYMAIL_DATA_DIR") {
            raw.storage.data_dir = v;
        }
        if let Some(v) = get_env("MYMAIL_DATABASE_FILE") {
            raw.storage.database_file = v;
        }
        if let Some(v) = get_env("MYMAIL_SYNC_LIMIT") {
            raw.storage.sync_limit = parse_u32(&v, "MYMAIL_SYNC_LIMIT")?;
        }
        if let Some(v) = get_env("MYMAIL_TIMEOUT_SECS") {
            raw.network.timeout_secs = parse_u64(&v, "MYMAIL_TIMEOUT_SECS")?;
        }
        if let Some(v) = get_env("MYMAIL_AUTO_SYNC_MINUTES") {
            raw.network.auto_sync_minutes = parse_u32(&v, "MYMAIL_AUTO_SYNC_MINUTES")?;
        }
        if let Some(v) = get_env("MYMAIL_LOG_LEVEL") {
            raw.logging.level = v;
        }
        if let Some(v) = get_env("MYMAIL_LOG_DIR") {
            raw.logging.log_dir = v;
        }
        if let Some(v) = get_env("MYMAIL_RETENTION_DAYS") {
            raw.logging.retention_days = parse_u32(&v, "MYMAIL_RETENTION_DAYS")?;
        }
        if let Some(v) = get_env("MYMAIL_METRICS_WINDOW_DAYS") {
            raw.metrics.default_window_days = parse_u32(&v, "MYMAIL_METRICS_WINDOW_DAYS")?;
        }
        if let Some(v) = get_env("MYMAIL_METRICS_BUCKET_MINUTES") {
            raw.metrics.bucket_minutes = parse_u32(&v, "MYMAIL_METRICS_BUCKET_MINUTES")?;
        }
        if let Some(v) = get_env("MYMAIL_METRICS_MAX_FILES") {
            raw.metrics.max_files_scanned = parse_u32(&v, "MYMAIL_METRICS_MAX_FILES")?;
        }

        validate_raw(&raw)?;

        let data_dir = resolve_relative(&base_root, raw.storage.data_dir.trim());
        let db_path = data_dir.join(raw.storage.database_file.trim());
        let log_dir = resolve_relative(&base_root, raw.logging.log_dir.trim());

        Ok(Self {
            app_root: base_root,
            config_source,
            data_dir,
            db_path,
            log_dir,
            theme: raw.app.theme.trim().to_ascii_lowercase(),
            accent_color: raw.app.accent_color.trim().to_string(),
            demo_mode: raw.app.demo_mode,
            sync_limit: raw.storage.sync_limit,
            timeout_secs: raw.network.timeout_secs,
            auto_sync_minutes: raw.network.auto_sync_minutes,
            log_level: raw.logging.level.trim().to_ascii_lowercase(),
            retention_days: raw.logging.retention_days,
            default_window_days: raw.metrics.default_window_days,
            bucket_minutes: raw.metrics.bucket_minutes,
            max_files_scanned: raw.metrics.max_files_scanned,
        })
    }

    /// Resolve UI theme mode and accent color, honoring Omarchy's active theme when set to "system".
    pub fn resolve_theme(&self) -> ResolvedTheme {
        let omarchy_colors = omarchy_colors_path();
        self.resolve_theme_from(omarchy_colors.as_deref())
    }

    pub fn resolve_theme_from(&self, omarchy_colors_file: Option<&Path>) -> ResolvedTheme {
        let mut is_dark = false;
        let mut accent = if self.accent_color.is_empty() {
            "#007AFF".to_string()
        } else {
            self.accent_color.clone()
        };
        let mut source = "ios-default".to_string();

        if let Some(path) = omarchy_colors_file {
            if let Ok(text) = fs::read_to_string(path) {
                if let Some(parsed_accent) = extract_toml_hex(&text, "accent") {
                    if self.accent_color.is_empty() {
                        accent = parsed_accent;
                    }
                    source = "omarchy-theme".to_string();
                }
                if let Some(bg) = extract_toml_hex(&text, "background") {
                    is_dark = is_dark_hex(&bg);
                    source = "omarchy-theme".to_string();
                }
            }
        }

        let mode = match self.theme.as_str() {
            "dark" => {
                is_dark = true;
                "dark".to_string()
            }
            "light" => {
                is_dark = false;
                "light".to_string()
            }
            _ => {
                if is_dark {
                    "dark".to_string()
                } else {
                    "light".to_string()
                }
            }
        };

        ResolvedTheme {
            mode,
            is_dark,
            accent_color: accent,
            source,
        }
    }
}

fn validate_raw(raw: &RawConfig) -> Result<(), String> {
    let theme = raw.app.theme.trim().to_ascii_lowercase();
    if !matches!(theme.as_str(), "system" | "light" | "dark") {
        return Err(format!(
            "app.theme must be 'system', 'light', or 'dark', got '{}'",
            raw.app.theme
        ));
    }

    let accent = raw.app.accent_color.trim();
    if !accent.is_empty() && !is_valid_hex_color(accent) {
        return Err(format!(
            "app.accent_color must be empty or #RRGGBB hex, got '{}'",
            raw.app.accent_color
        ));
    }

    if raw.storage.data_dir.trim().is_empty() {
        return Err("storage.data_dir cannot be empty".to_string());
    }
    if raw.storage.database_file.trim().is_empty() {
        return Err("storage.database_file cannot be empty".to_string());
    }
    if !(1..=5000).contains(&raw.storage.sync_limit) {
        return Err(format!(
            "storage.sync_limit must be between 1 and 5000, got {}",
            raw.storage.sync_limit
        ));
    }

    if !(1..=120).contains(&raw.network.timeout_secs) {
        return Err(format!(
            "network.timeout_secs must be between 1 and 120, got {}",
            raw.network.timeout_secs
        ));
    }
    if raw.network.auto_sync_minutes > 1440 {
        return Err(format!(
            "network.auto_sync_minutes must be between 0 and 1440, got {}",
            raw.network.auto_sync_minutes
        ));
    }

    let level = raw.logging.level.trim().to_ascii_lowercase();
    if !matches!(level.as_str(), "debug" | "info" | "warn" | "error") {
        return Err(format!(
            "logging.level must be 'debug', 'info', 'warn', or 'error', got '{}'",
            raw.logging.level
        ));
    }
    if raw.logging.log_dir.trim().is_empty() {
        return Err("logging.log_dir cannot be empty".to_string());
    }

    if !(1..=90).contains(&raw.metrics.default_window_days) {
        return Err(format!(
            "metrics.default_window_days must be between 1 and 90, got {}",
            raw.metrics.default_window_days
        ));
    }
    if !matches!(raw.metrics.bucket_minutes, 5 | 15 | 60 | 1440) {
        return Err(format!(
            "metrics.bucket_minutes must be 5, 15, 60, or 1440, got {}",
            raw.metrics.bucket_minutes
        ));
    }
    if !(1..=365).contains(&raw.metrics.max_files_scanned) {
        return Err(format!(
            "metrics.max_files_scanned must be between 1 and 365, got {}",
            raw.metrics.max_files_scanned
        ));
    }
    Ok(())
}

/// Discover the application root independently of the caller's working directory.
pub fn discover_app_root() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("config/mymail.example.toml").is_file()
                || ancestor.join("Cargo.toml").is_file()
            {
                return ancestor.to_path_buf();
            }
        }
    }

    if let Ok(xdg_data) = env::var("XDG_DATA_HOME") {
        if !xdg_data.trim().is_empty() {
            return PathBuf::from(xdg_data).join("mymail");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/share/mymail");
        }
    }

    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn omarchy_colors_path() -> Option<PathBuf> {
    let home = env::var("HOME").ok()?;
    let path = PathBuf::from(home).join(".local/state/omarchy/current/theme/colors.toml");
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

fn resolve_relative(base: &Path, raw: &str) -> PathBuf {
    let candidate = PathBuf::from(raw);
    if candidate.is_absolute() {
        candidate
    } else {
        base.join(candidate)
    }
}

fn parse_bool(raw: &str, name: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(format!("{name} must be a boolean (true/false), got '{raw}'")),
    }
}

fn parse_u32(raw: &str, name: &str) -> Result<u32, String> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| format!("{name} must be a positive integer, got '{raw}'"))
}

fn parse_u64(raw: &str, name: &str) -> Result<u64, String> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| format!("{name} must be a positive integer, got '{raw}'"))
}

fn is_valid_hex_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

fn extract_toml_hex(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || !trimmed.starts_with(key) {
            continue;
        }
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if lhs.trim() == key {
                let candidate = rhs.trim().trim_matches('"').trim_matches('\'');
                if is_valid_hex_color(candidate) {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

fn is_dark_hex(hex: &str) -> bool {
    if !is_valid_hex_color(hex) {
        return false;
    }
    let r = u8::from_str_radix(&hex[1..3], 16).unwrap_or(255) as f32;
    let g = u8::from_str_radix(&hex[3..5], 16).unwrap_or(255) as f32;
    let b = u8::from_str_radix(&hex[5..7], 16).unwrap_or(255) as f32;
    let luminance = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    luminance < 0.45
}
