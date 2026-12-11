use chrono::{TimeZone, Utc};
use mymail::config::AppConfig;
use mymail::db::{Account, CachedMessageFlags, MailStore, OwnedMessageRecord};
use mymail::demo;
use mymail::logging::{AppLogger, LogLevel, Outcome};
use mymail::mail;
use mymail::metrics;
use mymail::notify::{self, NewMailNotice};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mymail-test-{label}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn config_precedence_and_validation() {
    let root = temp_dir("cfg");
    let custom_cfg = root.join("custom.toml");
    fs::write(
        &custom_cfg,
        r##"
[app]
app_root = ""
theme = "dark"
accent_color = "#FF3B30"
demo_mode = false

[storage]
data_dir = "custom_data"
database_file = "mail.sqlite3"
sync_limit = 25

[network]
timeout_secs = 15
auto_sync_minutes = 10

[logging]
level = "debug"
log_dir = "custom_logs"
retention_days = 14

[metrics]
default_window_days = 14
bucket_minutes = 15
max_files_scanned = 30
"##,
    )
    .unwrap();

    // File overrides defaults; env overrides file.
    let env = vec![
        ("MYMAIL_APP_ROOT".into(), root.display().to_string()),
        ("MYMAIL_CONFIG".into(), custom_cfg.display().to_string()),
        ("MYMAIL_THEME".into(), "light".into()),
        ("MYMAIL_TIMEOUT_SECS".into(), "45".into()),
    ];
    let cfg = AppConfig::load_with_env(&env, None).unwrap();
    assert_eq!(cfg.theme, "light");
    assert_eq!(cfg.timeout_secs, 45);
    assert_eq!(cfg.accent_color, "#FF3B30");
    assert!(!cfg.demo_mode);
    assert_eq!(cfg.data_dir, root.join("custom_data"));
    assert_eq!(cfg.log_dir, root.join("custom_logs"));

    // Invalid setting rejects with setting name.
    let bad_env = vec![
        ("MYMAIL_APP_ROOT".into(), root.display().to_string()),
        ("MYMAIL_METRICS_BUCKET_MINUTES".into(), "7".into()),
    ];
    let err = AppConfig::load_with_env(&bad_env, None).unwrap_err();
    assert!(err.contains("bucket_minutes"), "unexpected error: {err}");

    // Omarchy colors.toml parsing and fallback.
    let omarchy_colors = root.join("colors.toml");
    fs::write(
        &omarchy_colors,
        "background = \"#11111b\"\naccent = \"#89b4fa\"\n",
    )
    .unwrap();
    let sys_cfg = AppConfig::load_with_env(
        &[("MYMAIL_APP_ROOT".into(), root.display().to_string())],
        None,
    )
    .unwrap();
    let resolved = sys_cfg.resolve_theme_from(Some(&omarchy_colors));
    assert!(resolved.is_dark);
    assert_eq!(resolved.accent_color, "#89b4fa");
    assert_eq!(resolved.source, "omarchy-theme");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn logging_appends_and_rolls_over_at_midnight_utc() {
    let root = temp_dir("log");
    let log_dir = root.join("logs");

    let clock_time = Arc::new(Mutex::new(Utc.with_ymd_and_hms(2026, 11, 30, 23, 59, 50).unwrap()));
    let clock_ref = Arc::clone(&clock_time);
    let logger = AppLogger::with_clock(
        &log_dir,
        "info",
        Arc::new(move || *clock_ref.lock().unwrap()),
    );

    let p1 = logger
        .record_operation("imap_sync", Outcome::Ok, 120, Some(5), Some("inbox"), None)
        .unwrap();
    let p2 = logger
        .record_operation("smtp_send", Outcome::Err, 40, Some(0), Some("out"), Some("timeout"))
        .unwrap();
    let _ = logger
        .record_diagnostic(LogLevel::Warn, "smtp_send", "retrying connection")
        .unwrap();
    assert_eq!(p1, p2);
    assert!(p1.ends_with("2026-11-30.log"));
    let day1_lines = fs::read_to_string(&p1).unwrap().lines().count();
    assert_eq!(day1_lines, 3, "writes must append without truncating");

    // Advance past midnight UTC.
    *clock_time.lock().unwrap() = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 5).unwrap();
    let p3 = logger
        .record_operation("imap_sync", Outcome::Ok, 80, Some(2), Some("inbox"), None)
        .unwrap();
    assert!(p3.ends_with("2026-12-01.log"));
    assert_eq!(fs::read_to_string(&p3).unwrap().lines().count(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn metrics_handles_fixtures_diagnostics_malformed_and_empty_windows() {
    let root = temp_dir("metrics");
    let log_dir = root.join("logs");
    fs::create_dir_all(&log_dir).unwrap();

    // Empty window yields unavailable error rate and latency.
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let empty = metrics::compute_metrics(&log_dir, now, 7, 60, 30, None).unwrap();
    assert_eq!(empty.total_operations, 0);
    assert!(empty.error_rate_pct.is_none());
    assert!(empty.latency.p50_ms.is_none());

    // Write records across two UTC days, including diagnostic retries and malformed JSON.
    let day1 = log_dir.join("2026-11-30.log");
    let day2 = log_dir.join("2026-12-01.log");
    fs::write(
        &day1,
        concat!(
            "{\"ts\":\"2026-11-30T22:00:00Z\",\"tz\":\"UTC\",\"level\":\"info\",\"kind\":\"operation\",\"operation\":\"imap_sync\",\"outcome\":\"ok\",\"duration_ms\":100,\"work_count\":10}\n",
            "{\"ts\":\"2026-11-30T22:10:00Z\",\"tz\":\"UTC\",\"level\":\"warn\",\"kind\":\"diagnostic\",\"operation\":\"imap_sync\",\"context\":\"retry attempt 1\"}\n",
            "{broken-json-line\n"
        ),
    )
    .unwrap();
    fs::write(
        &day2,
        concat!(
            "{\"ts\":\"2026-12-01T01:00:00Z\",\"tz\":\"UTC\",\"level\":\"error\",\"kind\":\"operation\",\"operation\":\"imap_sync\",\"outcome\":\"err\",\"duration_ms\":300,\"work_count\":0,\"error\":\"tls error\"}\n",
            "{\"ts\":\"2026-12-01T02:00:00Z\",\"tz\":\"UTC\",\"level\":\"info\",\"kind\":\"operation\",\"operation\":\"smtp_send\",\"outcome\":\"ok\",\"duration_ms\":200,\"work_count\":1}\n"
        ),
    )
    .unwrap();

    let report = metrics::compute_metrics(&log_dir, now, 2, 60, 30, None).unwrap();
    assert_eq!(report.files_scanned, 2);
    assert_eq!(report.total_operations, 3);
    assert_eq!(report.succeeded_operations, 2);
    assert_eq!(report.failed_operations, 1);
    assert_eq!(report.diagnostic_lines, 1);
    assert_eq!(report.malformed_lines, 1);
    assert_eq!(report.total_work_items, 11);
    let err_pct = report.error_rate_pct.unwrap();
    assert!((err_pct - 33.3333).abs() < 0.05);
    assert_eq!(report.latency.p50_ms, Some(200.0));
    assert_eq!(report.recent_failures.len(), 1);

    // Filtered view
    let filtered = metrics::compute_metrics(&log_dir, now, 2, 60, 30, Some("smtp_send")).unwrap();
    assert_eq!(filtered.total_operations, 1);
    assert_eq!(filtered.failed_operations, 0);
    assert_eq!(filtered.error_rate_pct, Some(0.0));

    let terminal = metrics::format_terminal_report(&report);
    assert!(terminal.contains("Total Ops: 3"));
    assert!(terminal.contains("imap_sync"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sqlite_demo_crud_and_mime_parsing() {
    let root = temp_dir("db");
    let db_path = root.join("mymail.sqlite3");
    let store = MailStore::open(&db_path).unwrap();
    assert!(demo::seed_demo_mailbox_if_empty(&store).unwrap());

    let (inbox_unread, flagged, total_unread) = store.get_counts().unwrap();
    assert!(inbox_unread >= 2);
    assert!(flagged >= 2);
    assert!(total_unread >= 2);

    let omarchy_hits = store.list_messages("all_inboxes", "all", "Omarchy").unwrap();
    assert_eq!(omarchy_hits.len(), 2);
    let search_hits = store.list_messages("all_inboxes", "all", "Hyprland").unwrap();
    assert_eq!(search_hits.len(), 1);
    let msg_id = search_hits[0].id.clone();

    store.set_read(&msg_id, true).unwrap();
    store.set_flagged(&msg_id, true).unwrap();
    let detail = store.get_message_detail(&msg_id).unwrap().unwrap();
    assert!(detail.summary.is_read);
    assert!(detail.summary.is_flagged);

    assert!(store.move_to_role(&msg_id, "trash").unwrap());
    assert!(store.move_to_role(&msg_id, "trash").unwrap()); // second trash permanently deletes
    assert!(store.get_message_detail(&msg_id).unwrap().is_none());

    // MIME parser check
    let raw_email = b"From: Alice <alice@example.com>\r\n\
To: Bob <bob@example.com>\r\n\
Subject: Hello from Rust\r\n\
Date: Mon, 30 Nov 2026 09:00:00 +0000\r\n\
Message-ID: <abc@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"B1\"\r\n\
\r\n\
--B1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Plain body text.\r\n\
--B1\r\n\
Content-Type: application/pdf; name=\"doc.pdf\"\r\n\
Content-Disposition: attachment; filename=\"doc.pdf\"\r\n\
\r\n\
%PDF-1.4\r\n\
--B1--\r\n";

    let parsed = mail::parse_raw_email(raw_email).unwrap();
    assert_eq!(parsed.from_name, "Alice");
    assert_eq!(parsed.from_addr, "alice@example.com");
    assert_eq!(parsed.subject, "Hello from Rust");
    assert!(parsed.text_body.contains("Plain body text."));
    assert_eq!(parsed.attachments.len(), 1);
    assert_eq!(parsed.attachments[0].0, "doc.pdf");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn incremental_sync_diff_and_transactional_batch() {
    let root = temp_dir("sync-batch");
    let db_path = root.join("mymail.sqlite3");
    let mut store = MailStore::open(&db_path).unwrap();

    store
        .upsert_account(&Account {
            id: "acc-1".into(),
            label: "Test".into(),
            email: "test@example.com".into(),
            display_name: "Test".into(),
            imap_host: "imap.example.com".into(),
            imap_port: 993,
            imap_tls: true,
            smtp_host: "smtp.example.com".into(),
            smtp_port: 587,
            smtp_tls: "starttls".into(),
            username: "test@example.com".into(),
            is_demo: false,
            last_sync_at: None,
            last_error: None,
        })
        .unwrap();
    let mb_id = store
        .ensure_mailbox("acc-1-inbox", "acc-1", "Inbox", "INBOX", "inbox", 10)
        .unwrap();

    let batch: Vec<OwnedMessageRecord> = (1..=50)
        .map(|uid| OwnedMessageRecord {
            id: format!("{mb_id}-uid-{uid}"),
            account_id: "acc-1".into(),
            mailbox_id: mb_id.clone(),
            remote_uid: Some(uid),
            message_id: format!("<msg-{uid}@example.com>"),
            in_reply_to: None,
            from_name: "Sender".into(),
            from_addr: "sender@example.com".into(),
            to_addrs: "test@example.com".into(),
            cc_addrs: "".into(),
            subject: format!("Subject {uid}"),
            snippet: "Hello".into(),
            text_body: "Body".into(),
            html_body: None,
            date_ts: 1_700_000_000 + i64::from(uid),
            date_iso: "2026-12-11T00:00:00Z".into(),
            is_read: uid % 2 == 0,
            is_flagged: false,
            attachments: if uid == 1 {
                vec![("file.txt".into(), "text/plain".into(), 12)]
            } else {
                vec![]
            },
        })
        .collect();

    store.apply_sync_batch(&[], &batch).unwrap();

    let cached = store.list_mailbox_uid_flags("acc-1", &mb_id).unwrap();
    assert_eq!(cached.len(), 50);
    assert_eq!(
        cached.get(&2),
        Some(&CachedMessageFlags {
            id: format!("{mb_id}-uid-2"),
            is_read: true,
            is_flagged: false,
        })
    );

    // Next sync: UID 1 unchanged, UID 2 flagged changed, UID 51 is new.
    let remote = vec![(1, false, false), (2, true, true), (51, false, false)];
    let diff = mail::diff_mailbox_uid_flags(&remote, &cached);
    assert_eq!(diff.flag_updates, vec![(format!("{mb_id}-uid-2"), true, true)]);
    assert_eq!(diff.missing_uids, vec![51]);

    store.apply_sync_batch(&diff.flag_updates, &[]).unwrap();
    let updated = store.get_message_detail(&format!("{mb_id}-uid-2")).unwrap().unwrap();
    assert!(updated.summary.is_flagged);
    assert!(updated.summary.is_read);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn notification_formatting_and_click_exec_args() {
    let one = vec![NewMailNotice {
        account_label: "Gmail".into(),
        from_name: "Alice".into(),
        from_addr: "alice@example.com".into(),
        subject: "-50% Flash Sale".into(),
        snippet: "Limited time offer".into(),
    }];
    let msgs = notify::build_notification_messages(&one);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].0, "New Mail · Alice");
    assert!(msgs[0].1.starts_with("· -50% Flash Sale"));

    let args = notify::build_omarchy_notify_args(
        &msgs[0].0,
        &msgs[0].1,
        "/usr/share/omarchy/bin/omarchy-launch-or-focus",
        std::path::Path::new("/home/shake/.local/bin/mymail"),
    );
    let exec_pos = args.iter().position(|a| a == "--exec").unwrap();
    assert_eq!(
        &args[exec_pos..],
        &[
            "--exec",
            "/usr/share/omarchy/bin/omarchy-launch-or-focus",
            "mymail",
            "--",
            "/home/shake/.local/bin/mymail",
            "open",
        ]
    );

    let many: Vec<NewMailNotice> = (1..=5)
        .map(|i| NewMailNotice {
            account_label: "Gmail".into(),
            from_name: format!("Sender {i}"),
            from_addr: format!("s{i}@example.com"),
            subject: format!("Subject {i}"),
            snippet: "Body".into(),
        })
        .collect();
    let summary = notify::build_notification_messages(&many);
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].0, "5 New Emails");
    assert!(summary[0].1.contains("+2 more"));
}
