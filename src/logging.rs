use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "debug" => Self::Debug,
            "warn" => Self::Warn,
            "error" => Self::Error,
            _ => Self::Info,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    Operation,
    Diagnostic,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Ok,
    Err,
}

/// Structured JSON-line event persisted to `<log_dir>/YYYY-MM-DD.log` in UTC.
/// Never include credentials, tokens, or message bodies in `context` or `error`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogRecord {
    pub ts: String,
    pub tz: String,
    pub level: LogLevel,
    pub kind: RecordKind,
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub type ClockFn = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Clone)]
pub struct AppLogger {
    log_dir: PathBuf,
    min_level: LogLevel,
    clock: ClockFn,
    lock: Arc<Mutex<()>>,
}

impl AppLogger {
    pub fn new(log_dir: impl AsRef<Path>, min_level: &str) -> Self {
        Self::with_clock(log_dir, min_level, Arc::new(Utc::now))
    }

    pub fn with_clock(log_dir: impl AsRef<Path>, min_level: &str, clock: ClockFn) -> Self {
        Self {
            log_dir: log_dir.as_ref().to_path_buf(),
            min_level: LogLevel::parse(min_level),
            clock,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    pub fn now(&self) -> DateTime<Utc> {
        (self.clock)()
    }

    pub fn file_for_date(&self, date: NaiveDate) -> PathBuf {
        self.log_dir.join(format!("{}.log", date.format("%Y-%m-%d")))
    }

    /// Record one completed operation (used by metrics aggregation).
    pub fn record_operation(
        &self,
        operation: &str,
        outcome: Outcome,
        duration_ms: u64,
        work_count: Option<u64>,
        context: Option<&str>,
        error: Option<&str>,
    ) -> Result<PathBuf, String> {
        let level = match outcome {
            Outcome::Ok => LogLevel::Info,
            Outcome::Err => LogLevel::Error,
        };
        let now = (self.clock)();
        let record = LogRecord {
            ts: now.to_rfc3339(),
            tz: "UTC".to_string(),
            level,
            kind: RecordKind::Operation,
            operation: operation.to_string(),
            outcome: Some(outcome),
            duration_ms: Some(duration_ms),
            work_count,
            context: context.map(sanitize_text),
            error: error.map(sanitize_text),
        };
        self.write_record(&now, &record)
    }

    /// Record a diagnostic message (lifecycle/retry/warning) without distorting operation counts.
    pub fn record_diagnostic(
        &self,
        level: LogLevel,
        operation: &str,
        context: &str,
    ) -> Result<PathBuf, String> {
        if level < self.min_level {
            let now = (self.clock)();
            return Ok(self.file_for_date(now.date_naive()));
        }
        let now = (self.clock)();
        let record = LogRecord {
            ts: now.to_rfc3339(),
            tz: "UTC".to_string(),
            level,
            kind: RecordKind::Diagnostic,
            operation: operation.to_string(),
            outcome: None,
            duration_ms: None,
            work_count: None,
            context: Some(sanitize_text(context)),
            error: None,
        };
        self.write_record(&now, &record)
    }

    fn write_record(&self, now: &DateTime<Utc>, record: &LogRecord) -> Result<PathBuf, String> {
        let _guard = self.lock.lock().map_err(|_| "Logger mutex poisoned")?;
        fs::create_dir_all(&self.log_dir).map_err(|e| {
            format!(
                "Failed to create log directory {}: {e}",
                self.log_dir.display()
            )
        })?;

        let target = self.file_for_date(now.date_naive());
        let mut line = serde_json::to_string(record)
            .map_err(|e| format!("Failed to serialize log record: {e}"))?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&target)
            .map_err(|e| format!("Failed to open log file {}: {e}", target.display()))?;
        file.write_all(line.as_bytes())
            .map_err(|e| format!("Failed to write log file {}: {e}", target.display()))?;
        file.flush()
            .map_err(|e| format!("Failed to flush log file {}: {e}", target.display()))?;
        Ok(target)
    }
}

/// Strip control characters and truncate overly long strings so logs remain single-line JSONL.
fn sanitize_text(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    if cleaned.chars().count() > 300 {
        let truncated: String = cleaned.chars().take(297).collect();
        format!("{truncated}...")
    } else {
        cleaned
    }
}
