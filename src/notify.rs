use crate::logging::{AppLogger, LogLevel};
use serde::{Deserialize, Serialize};
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewMailNotice {
    pub account_label: String,
    pub from_name: String,
    pub from_addr: String,
    pub subject: String,
    pub snippet: String,
}

/// Format `(headline, body)` pairs for a batch of newly arrived unread Inbox messages.
/// Up to 3 messages produce individual toasts; larger batches collapse into one summary toast.
pub fn build_notification_messages(notices: &[NewMailNotice]) -> Vec<(String, String)> {
    if notices.is_empty() {
        return Vec::new();
    }
    if notices.len() <= 3 {
        return notices
            .iter()
            .map(|n| {
                let sender = display_sender(n);
                let headline = format!("New Mail · {sender}");
                let body = if n.snippet.trim().is_empty() {
                    safe_description(&n.subject)
                } else {
                    safe_description(&format!("{}\n{}", n.subject, n.snippet))
                };
                (headline, body)
            })
            .collect();
    }

    let headline = format!("{} New Emails", notices.len());
    let mut lines: Vec<String> = notices
        .iter()
        .take(3)
        .map(|n| format!("{}: {}", display_sender(n), n.subject.trim()))
        .collect();
    if notices.len() > 3 {
        lines.push(format!("+{} more", notices.len() - 3));
    }
    vec![(headline, safe_description(&lines.join("\n")))]
}

/// Build arguments for `omarchy-notification-send` so clicking the toast focuses or launches MyMail.
pub fn build_omarchy_notify_args(
    headline: &str,
    body: &str,
    launch_or_focus_bin: &str,
    mymail_exe: &Path,
) -> Vec<String> {
    vec![
        "--app-name".to_string(),
        "MyMail".to_string(),
        "-i".to_string(),
        "mymail".to_string(),
        "-u".to_string(),
        "normal".to_string(),
        headline.to_string(),
        body.to_string(),
        "--exec".to_string(),
        launch_or_focus_bin.to_string(),
        "mymail".to_string(),
        "--".to_string(),
        mymail_exe.display().to_string(),
        "open".to_string(),
    ]
}

/// Send desktop notifications for newly arrived mail; failures are logged and never fatal.
pub fn send_new_mail_notifications(notices: &[NewMailNotice], logger: &AppLogger) {
    let items = build_notification_messages(notices);
    if items.is_empty() {
        return;
    }

    let mymail_exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("mymail"));
    let omarchy_notify = find_binary(
        "omarchy-notification-send",
        "/usr/share/omarchy/bin/omarchy-notification-send",
    );
    let launch_or_focus = find_binary(
        "omarchy-launch-or-focus",
        "/usr/share/omarchy/bin/omarchy-launch-or-focus",
    )
    .unwrap_or_else(|| "omarchy-launch-or-focus".to_string());

    for (headline, body) in items {
        if let Some(ref notify_bin) = omarchy_notify {
            let args = build_omarchy_notify_args(&headline, &body, &launch_or_focus, &mymail_exe);
            match Command::new(notify_bin)
                .args(&args)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
            {
                Ok(out) if out.status.success() => continue,
                Ok(out) => {
                    let err = String::from_utf8_lossy(&out.stderr);
                    let _ = logger.record_diagnostic(
                        LogLevel::Warn,
                        "notify",
                        &format!("omarchy-notification-send failed: {}", err.trim()),
                    );
                }
                Err(e) => {
                    let _ = logger.record_diagnostic(
                        LogLevel::Warn,
                        "notify",
                        &format!("Failed to run omarchy-notification-send: {e}"),
                    );
                }
            }
        }

        // Generic freedesktop fallback via `notify-send` with default click action.
        spawn_notify_send_fallback(&headline, &body, &mymail_exe, logger);
    }
}

fn spawn_notify_send_fallback(
    headline: &str,
    body: &str,
    mymail_exe: &Path,
    logger: &AppLogger,
) {
    let headline = headline.to_string();
    let body = body.to_string();
    let exe = mymail_exe.to_path_buf();
    let log = logger.clone();
    thread::spawn(move || {
        match Command::new("notify-send")
            .args([
                "-a",
                "MyMail",
                "-i",
                "mymail",
                "-u",
                "normal",
                "-A",
                "default=Open MyMail",
                "--",
                &headline,
                &body,
            ])
            .output()
        {
            Ok(out) if out.status.success() => {
                let action = String::from_utf8_lossy(&out.stdout);
                if action.trim() == "default" {
                    let _ = Command::new(&exe)
                        .arg("open")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                let _ = log.record_diagnostic(
                    LogLevel::Warn,
                    "notify",
                    &format!("notify-send failed: {}", err.trim()),
                );
            }
            Err(e) => {
                let _ = log.record_diagnostic(
                    LogLevel::Warn,
                    "notify",
                    &format!("Failed to run notify-send: {e}"),
                );
            }
        }
    });
}

fn display_sender(n: &NewMailNotice) -> &str {
    let name = n.from_name.trim();
    if !name.is_empty() {
        name
    } else if !n.from_addr.trim().is_empty() {
        n.from_addr.trim()
    } else {
        "Unknown"
    }
}

fn safe_description(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "(No Subject)".to_string();
    }
    // Avoid `omarchy-notification-send` interpreting a description equal to one of its flags.
    if trimmed.starts_with('-') {
        format!("· {trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn find_binary(name: &str, fallback_abs: &str) -> Option<String> {
    if Path::new(fallback_abs).is_file() {
        return Some(fallback_abs.to_string());
    }
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
            .map(|p| p.display().to_string())
    })
}
