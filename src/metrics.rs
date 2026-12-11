use crate::logging::{LogRecord, Outcome, RecordKind};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencySummary {
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub mean_ms: Option<f64>,
    pub max_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationBreakdown {
    pub operation: String,
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub error_rate_pct: Option<f64>,
    pub latency: LatencySummary,
    pub work_items: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeBucket {
    pub bucket_start: String,
    pub label: String,
    pub total: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub qps: f64,
    pub error_rate_pct: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub work_items: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailureEntry {
    pub ts: String,
    pub operation: String,
    pub context: Option<String>,
    pub error: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsReport {
    pub generated_at: String,
    pub timezone: String,
    pub window_days: u32,
    pub bucket_minutes: u32,
    pub operation_filter: Option<String>,
    pub available_operations: Vec<String>,
    pub total_operations: u64,
    pub succeeded_operations: u64,
    pub failed_operations: u64,
    pub error_rate_pct: Option<f64>,
    pub qps: Option<f64>,
    pub throughput_items_per_min: Option<f64>,
    pub total_work_items: u64,
    pub latency: LatencySummary,
    pub files_scanned: usize,
    pub files_available: usize,
    pub coverage_truncated: bool,
    pub malformed_lines: u64,
    pub diagnostic_lines: u64,
    pub buckets: Vec<TimeBucket>,
    pub by_operation: Vec<OperationBreakdown>,
    pub recent_failures: Vec<FailureEntry>,
}

/// Aggregate metrics from `<log_dir>/YYYY-MM-DD.log` files over `[now - window_days, now]`.
pub fn compute_metrics(
    log_dir: &Path,
    now: DateTime<Utc>,
    window_days: u32,
    bucket_minutes: u32,
    max_files_scanned: u32,
    operation_filter: Option<&str>,
) -> Result<MetricsReport, String> {
    let window_days = window_days.clamp(1, 90);
    let bucket_minutes = match bucket_minutes {
        5 | 15 | 60 | 1440 => bucket_minutes,
        _ => 60,
    };

    let end_date = now.date_naive();
    let start_date = end_date - Duration::days(i64::from(window_days - 1));
    let window_start = Utc.from_utc_datetime(&start_date.and_hms_opt(0, 0, 0).unwrap());

    let mut matching_files: Vec<(NaiveDate, std::path::PathBuf)> = Vec::new();
    if log_dir.is_dir() {
        let entries = fs::read_dir(log_dir)
            .map_err(|e| format!("Failed to read log directory {}: {e}", log_dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if path.extension().and_then(|e| e.to_str()) == Some("log") {
                    if let Ok(date) = NaiveDate::parse_from_str(stem, "%Y-%m-%d") {
                        if date >= start_date && date <= end_date {
                            matching_files.push((date, path));
                        }
                    }
                }
            }
        }
    }

    matching_files.sort_by_key(|(date, _)| *date);
    let files_available = matching_files.len();
    let max_scan = max_files_scanned.max(1) as usize;
    let coverage_truncated = files_available > max_scan;
    if coverage_truncated {
        matching_files = matching_files.split_off(files_available - max_scan);
    }

    let mut malformed_lines: u64 = 0;
    let mut diagnostic_lines: u64 = 0;
    let mut available_ops_set: BTreeMap<String, ()> = BTreeMap::new();
    let mut all_records: Vec<(DateTime<Utc>, LogRecord)> = Vec::new();

    for (_, path) in &matching_files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read log file {}: {e}", path.display()))?;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(rec) = serde_json::from_str::<LogRecord>(trimmed) else {
                malformed_lines += 1;
                continue;
            };
            let Ok(ts) = DateTime::parse_from_rfc3339(&rec.ts) else {
                malformed_lines += 1;
                continue;
            };
            let ts_utc = ts.with_timezone(&Utc);
            if ts_utc < window_start || ts_utc > now {
                continue;
            }
            if rec.kind == RecordKind::Diagnostic {
                diagnostic_lines += 1;
                continue;
            }
            available_ops_set.insert(rec.operation.clone(), ());
            if let Some(filter) = operation_filter {
                if !filter.is_empty() && rec.operation != filter {
                    continue;
                }
            }
            all_records.push((ts_utc, rec));
        }
    }

    let mut total_operations: u64 = 0;
    let mut succeeded_operations: u64 = 0;
    let mut failed_operations: u64 = 0;
    let mut total_work_items: u64 = 0;
    let mut all_durations: Vec<u64> = Vec::new();
    let mut op_acc: HashMap<String, OpAccumulator> = HashMap::new();
    let mut recent_failures: Vec<FailureEntry> = Vec::new();

    // Pre-seed continuous time buckets across the window so gaps render honestly as zeros.
    let bucket_secs = i64::from(bucket_minutes) * 60;
    let mut bucket_map: BTreeMap<i64, BucketAccumulator> = BTreeMap::new();
    let start_epoch = align_epoch(window_start.timestamp(), bucket_secs);
    let end_epoch = align_epoch(now.timestamp(), bucket_secs);
    let mut cursor = start_epoch;
    // Cap bucket pre-seeding to avoid massive arrays on e.g. 90d x 5m.
    let max_buckets = 240;
    let total_span_buckets = ((end_epoch - start_epoch) / bucket_secs).max(0) + 1;
    if total_span_buckets <= max_buckets {
        while cursor <= end_epoch {
            bucket_map.insert(cursor, BucketAccumulator::default());
            cursor += bucket_secs;
        }
    }

    for (ts_utc, rec) in all_records {
        total_operations += 1;
        let is_failed = matches!(rec.outcome, Some(Outcome::Err));
        if is_failed {
            failed_operations += 1;
            recent_failures.push(FailureEntry {
                ts: rec.ts.clone(),
                operation: rec.operation.clone(),
                context: rec.context.clone(),
                error: rec.error.clone(),
                duration_ms: rec.duration_ms,
            });
        } else {
            succeeded_operations += 1;
        }

        let work = rec.work_count.unwrap_or(0);
        total_work_items += work;
        if let Some(ms) = rec.duration_ms {
            all_durations.push(ms);
        }

        let op_entry = op_acc.entry(rec.operation.clone()).or_default();
        op_entry.total += 1;
        if is_failed {
            op_entry.failed += 1;
        } else {
            op_entry.succeeded += 1;
        }
        op_entry.work_items += work;
        if let Some(ms) = rec.duration_ms {
            op_entry.durations.push(ms);
        }

        let b_epoch = align_epoch(ts_utc.timestamp(), bucket_secs);
        let b_entry = bucket_map.entry(b_epoch).or_default();
        b_entry.total += 1;
        if is_failed {
            b_entry.failed += 1;
        } else {
            b_entry.succeeded += 1;
        }
        b_entry.work_items += work;
        if let Some(ms) = rec.duration_ms {
            b_entry.durations.push(ms);
        }
    }

    recent_failures.reverse();
    recent_failures.truncate(15);

    let window_seconds = (now - window_start).num_seconds().max(1) as f64;
    let error_rate_pct = if total_operations > 0 {
        Some((failed_operations as f64 / total_operations as f64) * 100.0)
    } else {
        None
    };
    let qps = if total_operations > 0 {
        Some(total_operations as f64 / window_seconds)
    } else {
        None
    };
    let throughput_items_per_min = if total_operations > 0 {
        Some(total_work_items as f64 / (window_seconds / 60.0))
    } else {
        None
    };

    let mut by_operation: Vec<OperationBreakdown> = op_acc
        .into_iter()
        .map(|(operation, acc)| OperationBreakdown {
            operation,
            total: acc.total,
            succeeded: acc.succeeded,
            failed: acc.failed,
            error_rate_pct: if acc.total > 0 {
                Some((acc.failed as f64 / acc.total as f64) * 100.0)
            } else {
                None
            },
            latency: summarize_latencies(&acc.durations),
            work_items: acc.work_items,
        })
        .collect();
    by_operation.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.operation.cmp(&b.operation)));

    let buckets: Vec<TimeBucket> = bucket_map
        .into_iter()
        .map(|(epoch, acc)| {
            let dt = Utc.timestamp_opt(epoch, 0).single().unwrap_or(now);
            let label = if bucket_minutes >= 1440 {
                dt.format("%m-%d").to_string()
            } else if window_days > 1 {
                dt.format("%m-%d %H:%M").to_string()
            } else {
                dt.format("%H:%M").to_string()
            };
            let lat = summarize_latencies(&acc.durations);
            TimeBucket {
                bucket_start: dt.to_rfc3339(),
                label,
                total: acc.total,
                succeeded: acc.succeeded,
                failed: acc.failed,
                qps: acc.total as f64 / bucket_secs as f64,
                error_rate_pct: if acc.total > 0 {
                    Some((acc.failed as f64 / acc.total as f64) * 100.0)
                } else {
                    None
                },
                p50_ms: lat.p50_ms,
                p95_ms: lat.p95_ms,
                work_items: acc.work_items,
            }
        })
        .collect();

    Ok(MetricsReport {
        generated_at: now.to_rfc3339(),
        timezone: "UTC".to_string(),
        window_days,
        bucket_minutes,
        operation_filter: operation_filter.map(ToString::to_string),
        available_operations: available_ops_set.into_keys().collect(),
        total_operations,
        succeeded_operations,
        failed_operations,
        error_rate_pct,
        qps,
        throughput_items_per_min,
        total_work_items,
        latency: summarize_latencies(&all_durations),
        files_scanned: matching_files.len(),
        files_available,
        coverage_truncated,
        malformed_lines,
        diagnostic_lines,
        buckets,
        by_operation,
        recent_failures,
    })
}

pub fn format_terminal_report(report: &MetricsReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "MyMail Metrics ({}d window, {}m buckets, TZ: {})\n",
        report.window_days, report.bucket_minutes, report.timezone
    ));
    out.push_str(&format!(
        "Generated: {} | Files scanned: {}/{} | Malformed lines: {}\n",
        report.generated_at,
        report.files_scanned,
        report.files_available,
        report.malformed_lines
    ));
    if report.total_operations == 0 {
        out.push_str("Operations: 0 (no completed operations in selected window; error rate / latency unavailable)\n");
        return out;
    }

    let err_str = report
        .error_rate_pct
        .map(|v| format!("{v:.2}%"))
        .unwrap_or_else(|| "Unavailable".to_string());
    let p50 = report
        .latency
        .p50_ms
        .map(|v| format!("{v:.1}ms"))
        .unwrap_or_else(|| "N/A".to_string());
    let p95 = report
        .latency
        .p95_ms
        .map(|v| format!("{v:.1}ms"))
        .unwrap_or_else(|| "N/A".to_string());
    let qps = report
        .qps
        .map(|v| format!("{v:.4}"))
        .unwrap_or_else(|| "N/A".to_string());

    out.push_str(&format!(
        "Total Ops: {} (OK: {}, Err: {}, Error Rate: {}) | QPS: {} | Items: {} | p50: {} | p95: {}\n\n",
        report.total_operations,
        report.succeeded_operations,
        report.failed_operations,
        err_str,
        qps,
        report.total_work_items,
        p50,
        p95
    ));

    out.push_str("Operations:\n");
    let max_ops = report
        .by_operation
        .iter()
        .map(|o| o.total)
        .max()
        .unwrap_or(1)
        .max(1);
    for op in &report.by_operation {
        let bar_len = ((op.total as f64 / max_ops as f64) * 20.0).round() as usize;
        let bar = "#".repeat(bar_len.max(1));
        let op_err = op
            .error_rate_pct
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "N/A".to_string());
        let op_p50 = op
            .latency
            .p50_ms
            .map(|v| format!("{v:.0}ms"))
            .unwrap_or_else(|| "-".to_string());
        out.push_str(&format!(
            "  {:<16} {:<20} {:>4} ops | err {:>5} | p50 {:>6} | items {}\n",
            op.operation, bar, op.total, op_err, op_p50, op.work_items
        ));
    }
    out
}

#[derive(Default)]
struct OpAccumulator {
    total: u64,
    succeeded: u64,
    failed: u64,
    work_items: u64,
    durations: Vec<u64>,
}

#[derive(Default)]
struct BucketAccumulator {
    total: u64,
    succeeded: u64,
    failed: u64,
    work_items: u64,
    durations: Vec<u64>,
}

fn align_epoch(epoch: i64, bucket_secs: i64) -> i64 {
    epoch.div_euclid(bucket_secs) * bucket_secs
}

fn summarize_latencies(values: &[u64]) -> LatencySummary {
    if values.is_empty() {
        return LatencySummary {
            p50_ms: None,
            p95_ms: None,
            mean_ms: None,
            max_ms: None,
        };
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let sum: u128 = sorted.iter().map(|&v| u128::from(v)).sum();
    let mean = sum as f64 / sorted.len() as f64;
    LatencySummary {
        p50_ms: Some(percentile(&sorted, 0.50)),
        p95_ms: Some(percentile(&sorted, 0.95)),
        mean_ms: Some(mean),
        max_ms: sorted.last().copied(),
    }
}

fn percentile(sorted: &[u64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0] as f64;
    }
    let rank = pct * (sorted.len() - 1) as f64;
    let low = rank.floor() as usize;
    let high = rank.ceil() as usize;
    let frac = rank - low as f64;
    sorted[low] as f64 * (1.0 - frac) + sorted[high] as f64 * frac
}
