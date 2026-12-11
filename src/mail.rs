use crate::db::{Account, CachedMessageFlags, MailStore, NewMessageRecord, OwnedMessageRecord};
use crate::logging::{AppLogger, LogLevel, Outcome};
use crate::notify::NewMailNotice;
use crate::secrets;
use chrono::{DateTime, TimeZone, Utc};
use imap::types::Flag;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use mail_parser::{AddressList, MessageParser};
use native_tls::TlsConnector;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedEmail {
    pub message_id: String,
    pub in_reply_to: Option<String>,
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub subject: String,
    pub snippet: String,
    pub text_body: String,
    pub html_body: Option<String>,
    pub date_ts: i64,
    pub date_iso: String,
    pub attachments: Vec<(String, String, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposePayload {
    pub account_id: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSummary {
    pub account_id: String,
    pub mailboxes_synced: usize,
    pub messages_synced: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub new_inbox_messages: Vec<NewMailNotice>,
}

/// Parse raw RFC 5322 / MIME bytes into structured fields safe for SQLite and UI display.
pub fn parse_raw_email(raw: &[u8]) -> Result<ParsedEmail, String> {
    let parsed = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| "Unable to parse MIME message".to_string())?;

    let (from_name, from_addr) = format_first_address(parsed.from());
    let to_addrs = format_address_list(parsed.to());
    let cc_addrs = format_address_list(parsed.cc());

    let subject = parsed
        .subject()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("(No Subject)")
        .to_string();

    let message_id = parsed
        .message_id()
        .map(|s| format!("<{s}>"))
        .unwrap_or_else(|| format!("<{}@mymail.local>", Uuid::new_v4()));

    let in_reply_to = parsed
        .in_reply_to()
        .and_then(|list| list.first())
        .map(|s| format!("<{s}>"));

    let html_body = parsed.body_html(0).map(|cow| cow.into_owned());
    let mut text_body = parsed
        .body_text(0)
        .map(|cow| cow.into_owned())
        .unwrap_or_default();

    if text_body.trim().is_empty() {
        if let Some(html) = &html_body {
            text_body = strip_html_tags(html);
        }
    }

    let snippet = build_snippet(&text_body);

    let (date_ts, date_iso) = match parsed.date() {
        Some(dt) => {
            let ts = dt.to_timestamp();
            let utc = Utc
                .timestamp_opt(ts, 0)
                .single()
                .unwrap_or_else(Utc::now);
            (ts, utc.to_rfc3339())
        }
        None => {
            let now = Utc::now();
            (now.timestamp(), now.to_rfc3339())
        }
    };

    let mut attachments = Vec::new();
    for att in parsed.attachments() {
        let name = att
            .attachment_name()
            .unwrap_or("attachment")
            .to_string();
        let ctype = att
            .content_type()
            .map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{sub}", ct.ctype()),
                None => ct.ctype().to_string(),
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let size = att.decoded_len() as u64;
        attachments.push((name, ctype, size));
    }

    Ok(ParsedEmail {
        message_id,
        in_reply_to,
        from_name,
        from_addr,
        to_addrs,
        cc_addrs,
        subject,
        snippet,
        text_body,
        html_body,
        date_ts,
        date_iso,
        attachments,
    })
}

pub fn test_imap_connection(
    host: &str,
    port: u16,
    use_tls: bool,
    username: &str,
    password: &str,
    timeout_secs: u64,
    logger: &AppLogger,
) -> Result<String, String> {
    let start = Instant::now();
    let res = (|| -> Result<String, String> {
        let mut session = open_imap_session(host, port, use_tls, username, password, timeout_secs)?;
        let boxes = session
            .list(Some(""), Some("*"))
            .map_err(|e| format!("IMAP LIST failed: {e}"))?;
        let count = boxes.len();
        let _ = session.logout();
        Ok(format!("Connected to {host}:{port} ({count} folders found)"))
    })();

    let elapsed = start.elapsed().as_millis() as u64;
    match &res {
        Ok(msg) => {
            let _ = logger.record_operation(
                "imap_test",
                Outcome::Ok,
                elapsed,
                Some(1),
                Some(&format!("{host}:{port}")),
                None,
            );
            Ok(msg.clone())
        }
        Err(err) => {
            let _ = logger.record_operation(
                "imap_test",
                Outcome::Err,
                elapsed,
                Some(0),
                Some(&format!("{host}:{port}")),
                Some(err),
            );
            Err(err.clone())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxSyncDiff {
    pub flag_updates: Vec<(String, bool, bool)>,
    pub missing_uids: Vec<u32>,
}

/// Diff remote `(uid, is_read, is_flagged)` summaries against cached SQLite state
/// so only changed flags and uncached UIDs require updates or body fetches.
pub fn diff_mailbox_uid_flags(
    remote: &[(u32, bool, bool)],
    cached: &HashMap<u32, CachedMessageFlags>,
) -> MailboxSyncDiff {
    let mut flag_updates = Vec::new();
    let mut missing_uids = Vec::new();
    for &(uid, is_read, is_flagged) in remote {
        if let Some(existing) = cached.get(&uid) {
            if existing.is_read != is_read || existing.is_flagged != is_flagged {
                flag_updates.push((existing.id.clone(), is_read, is_flagged));
            }
        } else {
            missing_uids.push(uid);
        }
    }
    MailboxSyncDiff {
        flag_updates,
        missing_uids,
    }
}

pub fn sync_account(
    store: &Mutex<MailStore>,
    data_dir: &Path,
    account: &Account,
    sync_limit: u32,
    timeout_secs: u64,
    logger: &AppLogger,
) -> Result<SyncSummary, String> {
    let start = Instant::now();
    if account.is_demo {
        let now_iso = Utc::now().to_rfc3339();
        if let Ok(guard) = store.lock() {
            let _ = guard.update_account_sync_status(&account.id, Some(&now_iso), None);
        }
        let elapsed = start.elapsed().as_millis() as u64;
        let _ = logger.record_operation(
            "imap_sync",
            Outcome::Ok,
            elapsed,
            Some(0),
            Some("demo-preview"),
            None,
        );
        return Ok(SyncSummary {
            account_id: account.id.clone(),
            mailboxes_synced: 0,
            messages_synced: 0,
            duration_ms: elapsed,
            new_inbox_messages: Vec::new(),
        });
    }

    let notify_new_inbox = account.last_sync_at.is_some();

    let result = (|| -> Result<(usize, usize, Vec<NewMailNotice>), String> {
        let password = secrets::get_password(data_dir, &account.email)?
            .ok_or_else(|| format!("No password stored for {}", account.email))?;
        let mut session = open_imap_session(
            &account.imap_host,
            account.imap_port,
            account.imap_tls,
            &account.username,
            &password,
            timeout_secs,
        )?;

        let remote_boxes = session
            .list(Some(""), Some("*"))
            .map_err(|e| format!("IMAP LIST failed: {e}"))?;

        let mut target_boxes: Vec<(String, String, String, i32)> = Vec::new();
        for name in remote_boxes.iter() {
            let remote_name = name.name().to_string();
            let attrs: Vec<String> = name.attributes().iter().map(|a| format!("{a:?}")).collect();
            if attrs.iter().any(|a| a.contains("NoSelect")) {
                continue;
            }
            let (display, role, order) = classify_mailbox(&remote_name, &attrs);
            if matches!(role.as_str(), "inbox" | "sent" | "drafts" | "archive" | "trash")
                || target_boxes.len() < 10
            {
                target_boxes.push((remote_name, display, role, order));
            }
        }

        if target_boxes.is_empty() {
            target_boxes.push((
                "INBOX".to_string(),
                "Inbox".to_string(),
                "inbox".to_string(),
                10,
            ));
        }

        // Brief DB lock only to ensure local mailbox rows and load cached UID flags.
        let mut prepared_boxes: Vec<(String, String, String, HashMap<u32, CachedMessageFlags>)> =
            Vec::with_capacity(target_boxes.len());
        {
            let guard = store
                .lock()
                .map_err(|_| "Database lock poisoned".to_string())?;
            for (remote_name, display_name, role, sort_order) in target_boxes {
                let mb_id = format!("{}-{}", account.id, sanitize_id(&remote_name));
                let local_mb_id = guard.ensure_mailbox(
                    &mb_id,
                    &account.id,
                    &display_name,
                    &remote_name,
                    &role,
                    sort_order,
                )?;
                let cached = guard.list_mailbox_uid_flags(&account.id, &local_mb_id)?;
                prepared_boxes.push((remote_name, local_mb_id, role, cached));
            }
        }

        let mut mailboxes_synced = 0usize;
        let mut messages_synced = 0usize;
        let mut new_inbox_messages = Vec::new();

        for (remote_name, local_mb_id, role, cached_flags) in prepared_boxes {
            let mailbox_info = match session.select(&remote_name) {
                Ok(info) => info,
                Err(e) => {
                    let _ = logger.record_diagnostic(
                        LogLevel::Warn,
                        "imap_sync",
                        &format!("Skipped folder {remote_name}: {e}"),
                    );
                    continue;
                }
            };

            mailboxes_synced += 1;
            let total = mailbox_info.exists;
            if total == 0 {
                continue;
            }
            let start_seq = total.saturating_sub(sync_limit.saturating_sub(1)).max(1);
            let range = format!("{start_seq}:{total}");

            // Lightweight metadata pass: only fetch UID and FLAGS; skip bodies for cached UIDs.
            let flag_fetches = session
                .fetch(range, "(UID FLAGS)")
                .map_err(|e| format!("IMAP FETCH failed on {remote_name}: {e}"))?;

            let mut remote_summaries: Vec<(u32, bool, bool)> = Vec::new();
            for msg in flag_fetches.iter() {
                let Some(uid) = msg.uid else {
                    continue;
                };
                let flags = msg.flags();
                let is_read = flags.iter().any(|f| matches!(f, Flag::Seen));
                let is_flagged = flags.iter().any(|f| matches!(f, Flag::Flagged));
                remote_summaries.push((uid, is_read, is_flagged));
            }

            let diff = diff_mailbox_uid_flags(&remote_summaries, &cached_flags);
            let mut new_records: Vec<OwnedMessageRecord> = Vec::new();

            for uid_chunk in diff.missing_uids.chunks(25) {
                let uid_set = uid_chunk
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let fetches = session
                    .uid_fetch(&uid_set, "(UID FLAGS BODY.PEEK[])")
                    .map_err(|e| format!("IMAP UID FETCH failed on {remote_name}: {e}"))?;

                for msg in fetches.iter() {
                    let Some(raw) = msg.body() else {
                        continue;
                    };
                    let parsed = match parse_raw_email(raw) {
                        Ok(p) => p,
                        Err(e) => {
                            let _ = logger.record_diagnostic(
                                LogLevel::Warn,
                                "mime_parse",
                                &format!("Skipped malformed message in {remote_name}: {e}"),
                            );
                            continue;
                        }
                    };
                    let flags = msg.flags();
                    let is_read = flags.iter().any(|f| matches!(f, Flag::Seen));
                    let is_flagged = flags.iter().any(|f| matches!(f, Flag::Flagged));
                    let remote_uid = msg.uid;
                    let msg_id = remote_uid
                        .map(|u| format!("{local_mb_id}-uid-{u}"))
                        .unwrap_or_else(|| Uuid::new_v4().to_string());

                    new_records.push(OwnedMessageRecord {
                        id: msg_id,
                        account_id: account.id.clone(),
                        mailbox_id: local_mb_id.clone(),
                        remote_uid,
                        message_id: parsed.message_id,
                        in_reply_to: parsed.in_reply_to,
                        from_name: parsed.from_name,
                        from_addr: parsed.from_addr,
                        to_addrs: parsed.to_addrs,
                        cc_addrs: parsed.cc_addrs,
                        subject: parsed.subject,
                        snippet: parsed.snippet,
                        text_body: parsed.text_body,
                        html_body: parsed.html_body,
                        date_ts: parsed.date_ts,
                        date_iso: parsed.date_iso,
                        is_read,
                        is_flagged,
                        attachments: parsed.attachments,
                    });
                }
            }

            let updated_count = diff.flag_updates.len() + new_records.len();
            if updated_count > 0 {
                let mut guard = store
                    .lock()
                    .map_err(|_| "Database lock poisoned".to_string())?;
                guard.apply_sync_batch(&diff.flag_updates, &new_records)?;
                messages_synced += new_records.len();
                if notify_new_inbox && role == "inbox" {
                    for rec in &new_records {
                        if !rec.is_read {
                            new_inbox_messages.push(NewMailNotice {
                                account_label: account.label.clone(),
                                from_name: rec.from_name.clone(),
                                from_addr: rec.from_addr.clone(),
                                subject: rec.subject.clone(),
                                snippet: rec.snippet.clone(),
                            });
                        }
                    }
                }
            }
        }

        let _ = session.logout();
        Ok((mailboxes_synced, messages_synced, new_inbox_messages))
    })();

    let elapsed = start.elapsed().as_millis() as u64;
    match result {
        Ok((mailboxes_synced, messages_synced, new_inbox_messages)) => {
            let now_iso = Utc::now().to_rfc3339();
            if let Ok(guard) = store.lock() {
                let _ = guard.update_account_sync_status(&account.id, Some(&now_iso), None);
            }
            let _ = logger.record_operation(
                "imap_sync",
                Outcome::Ok,
                elapsed,
                Some(messages_synced as u64),
                Some(&account.email),
                None,
            );
            Ok(SyncSummary {
                account_id: account.id.clone(),
                mailboxes_synced,
                messages_synced,
                duration_ms: elapsed,
                new_inbox_messages,
            })
        }
        Err(err) => {
            if let Ok(guard) = store.lock() {
                let _ = guard.update_account_sync_status(&account.id, None, Some(&err));
            }
            let _ = logger.record_operation(
                "imap_sync",
                Outcome::Err,
                elapsed,
                Some(0),
                Some(&account.email),
                Some(&err),
            );
            Err(err)
        }
    }
}

pub fn send_email(
    store: &Mutex<MailStore>,
    data_dir: &Path,
    account: &Account,
    payload: &ComposePayload,
    timeout_secs: u64,
    logger: &AppLogger,
) -> Result<String, String> {
    let start = Instant::now();
    let res = (|| -> Result<String, String> {
        let to_trimmed = payload.to.trim();
        if to_trimmed.is_empty() {
            return Err("Recipient (To) is required".to_string());
        }
        let subject_trimmed = if payload.subject.trim().is_empty() {
            "(No Subject)"
        } else {
            payload.subject.trim()
        };

        let now = Utc::now();
        let message_id = format!("<{}@mymail.local>", Uuid::new_v4());

        if !account.is_demo {
            let password = secrets::get_password(data_dir, &account.email)?
                .ok_or_else(|| format!("No password stored for {}", account.email))?;

            let from_mailbox = if account.display_name.trim().is_empty() {
                account.email.clone()
            } else {
                format!("{} <{}>", account.display_name.trim(), account.email)
            };

            let mut builder = Message::builder()
                .from(
                    from_mailbox
                        .parse()
                        .map_err(|e| format!("Invalid From address: {e}"))?,
                )
                .subject(subject_trimmed)
                .message_id(Some(message_id.clone()));

            for addr in split_recipients(to_trimmed) {
                builder = builder.to(
                    addr.parse()
                        .map_err(|e| format!("Invalid To address '{addr}': {e}"))?,
                );
            }
            for addr in split_recipients(&payload.cc) {
                builder = builder.cc(
                    addr.parse()
                        .map_err(|e| format!("Invalid Cc address '{addr}': {e}"))?,
                );
            }
            if let Some(reply_id) = &payload.in_reply_to {
                if !reply_id.trim().is_empty() {
                    builder = builder.in_reply_to(reply_id.trim().to_string());
                }
            }

            let email = builder
                .header(ContentType::TEXT_PLAIN)
                .body(payload.body.clone())
                .map_err(|e| format!("Failed to build email message: {e}"))?;

            let creds = Credentials::new(account.username.clone(), password);
            let timeout = Some(Duration::from_secs(timeout_secs));
            let mailer = if account.smtp_tls == "tls" || account.smtp_port == 465 {
                SmtpTransport::relay(&account.smtp_host)
                    .map_err(|e| format!("SMTP TLS setup failed: {e}"))?
                    .port(account.smtp_port)
                    .credentials(creds)
                    .timeout(timeout)
                    .build()
            } else {
                SmtpTransport::starttls_relay(&account.smtp_host)
                    .map_err(|e| format!("SMTP STARTTLS setup failed: {e}"))?
                    .port(account.smtp_port)
                    .credentials(creds)
                    .timeout(timeout)
                    .build()
            };

            mailer
                .send(&email)
                .map_err(|e| format!("SMTP send failed: {e}"))?;
        }

        // Persist sent copy locally in Sent mailbox (brief DB lock only).
        let guard = store
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let sent_mb_id = match guard.find_mailbox_by_role(&account.id, "sent")? {
            Some(mb) => mb.id,
            None => guard.ensure_mailbox(
                &format!("{}-sent", account.id),
                &account.id,
                "Sent",
                "Sent",
                "sent",
                20,
            )?,
        };

        let local_id = Uuid::new_v4().to_string();
        let snippet = build_snippet(&payload.body);
        guard.insert_or_update_message(NewMessageRecord {
            id: &local_id,
            account_id: &account.id,
            mailbox_id: &sent_mb_id,
            remote_uid: None,
            message_id: &message_id,
            in_reply_to: payload.in_reply_to.as_deref(),
            from_name: &account.display_name,
            from_addr: &account.email,
            to_addrs: to_trimmed,
            cc_addrs: payload.cc.trim(),
            subject: subject_trimmed,
            snippet: &snippet,
            text_body: &payload.body,
            html_body: None,
            date_ts: now.timestamp(),
            date_iso: &now.to_rfc3339(),
            is_read: true,
            is_flagged: false,
            attachments: vec![],
        })?;

        Ok(local_id)
    })();

    let elapsed = start.elapsed().as_millis() as u64;
    match &res {
        Ok(id) => {
            let _ = logger.record_operation(
                "smtp_send",
                Outcome::Ok,
                elapsed,
                Some(1),
                Some(&account.email),
                None,
            );
            Ok(id.clone())
        }
        Err(err) => {
            let _ = logger.record_operation(
                "smtp_send",
                Outcome::Err,
                elapsed,
                Some(0),
                Some(&account.email),
                Some(err),
            );
            Err(err.clone())
        }
    }
}

pub fn update_remote_flag(
    data_dir: &Path,
    account: &Account,
    mailbox_remote_name: &str,
    remote_uid: u32,
    flag_name: &str,
    enable: bool,
    timeout_secs: u64,
    logger: &AppLogger,
) {
    if account.is_demo {
        return;
    }
    let start = Instant::now();
    let res = (|| -> Result<(), String> {
        let password = secrets::get_password(data_dir, &account.email)?
            .ok_or_else(|| "Missing account password".to_string())?;
        let mut session = open_imap_session(
            &account.imap_host,
            account.imap_port,
            account.imap_tls,
            &account.username,
            &password,
            timeout_secs,
        )?;
        session
            .select(mailbox_remote_name)
            .map_err(|e| format!("IMAP SELECT failed: {e}"))?;
        let op = if enable { "+FLAGS.SILENT" } else { "-FLAGS.SILENT" };
        let query = format!("{op} ({flag_name})");
        session
            .uid_store(remote_uid.to_string(), query)
            .map_err(|e| format!("IMAP UID STORE failed: {e}"))?;
        let _ = session.logout();
        Ok(())
    })();

    let elapsed = start.elapsed().as_millis() as u64;
    match res {
        Ok(()) => {
            let _ = logger.record_operation(
                "imap_flag",
                Outcome::Ok,
                elapsed,
                Some(1),
                Some(flag_name),
                None,
            );
        }
        Err(err) => {
            let _ = logger.record_operation(
                "imap_flag",
                Outcome::Err,
                elapsed,
                Some(0),
                Some(flag_name),
                Some(&err),
            );
        }
    }
}

fn open_imap_session(
    host: &str,
    port: u16,
    use_tls: bool,
    username: &str,
    password: &str,
    timeout_secs: u64,
) -> Result<imap::Session<native_tls::TlsStream<TcpStream>>, String> {
    let addrs: Vec<_> = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No IP address resolved for {host}:{port}"));
    }

    let timeout = Duration::from_secs(timeout_secs);
    let per_addr_timeout = if addrs.len() > 1 {
        Duration::from_secs(timeout_secs.min(8).max(2))
    } else {
        timeout
    };

    let mut stream_opt = None;
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, per_addr_timeout) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let stream = stream_opt.ok_or_else(|| {
        format!(
            "TCP connection to {host}:{port} failed: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unreachable".to_string())
        )
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let tls = TlsConnector::builder()
        .build()
        .map_err(|e| format!("Failed to initialize TLS connector: {e}"))?;

    let client = if use_tls {
        let tls_stream = tls
            .connect(host, stream)
            .map_err(|e| format!("TLS handshake with {host}:{port} failed: {e}"))?;
        let mut client = imap::Client::new(tls_stream);
        client
            .read_greeting()
            .map_err(|e| format!("IMAP greeting failed: {e}"))?;
        client
    } else {
        let mut client = imap::Client::new(stream);
        client
            .read_greeting()
            .map_err(|e| format!("IMAP greeting failed: {e}"))?;
        client
            .secure(host, &tls)
            .map_err(|e| format!("IMAP STARTTLS failed: {e}"))?
    };

    client
        .login(username, password)
        .map_err(|(e, _)| format!("IMAP login failed for {username}: {e}"))
}

fn format_first_address(addr: Option<AddressList<'_>>) -> (String, String) {
    let Some(list) = addr else {
        return ("Unknown".to_string(), "".to_string());
    };
    if let Some(first) = list.first() {
        let email = first.address().unwrap_or("").trim().to_string();
        let name = first
            .name()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&email)
            .to_string();
        (name, email)
    } else {
        ("Unknown".to_string(), "".to_string())
    }
}

fn format_address_list(addr: Option<AddressList<'_>>) -> String {
    let Some(list) = addr else {
        return String::new();
    };
    list.mailboxes()
        .filter_map(|item| {
            let email = item.address()?.trim();
            match item.name().map(str::trim).filter(|s| !s.is_empty()) {
                Some(name) => Some(format!("{name} <{email}>")),
                None => Some(email.to_string()),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn split_recipients(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn classify_mailbox(remote_name: &str, attrs: &[String]) -> (String, String, i32) {
    let lower = remote_name.to_ascii_lowercase();
    let has_attr = |needle: &str| attrs.iter().any(|a| a.to_ascii_lowercase().contains(needle));

    if lower == "inbox" || has_attr("inbox") {
        return ("Inbox".to_string(), "inbox".to_string(), 10);
    }
    if has_attr("sent") || lower.contains("sent") {
        return ("Sent".to_string(), "sent".to_string(), 20);
    }
    if has_attr("drafts") || lower.contains("draft") {
        return ("Drafts".to_string(), "drafts".to_string(), 30);
    }
    if has_attr("archive") || has_attr("all") || lower.contains("archive") {
        return ("Archive".to_string(), "archive".to_string(), 40);
    }
    if has_attr("trash") || lower.contains("trash") || lower.contains("deleted") {
        return ("Trash".to_string(), "trash".to_string(), 50);
    }
    let clean_name = remote_name
        .rsplit(['/', '.'])
        .next()
        .unwrap_or(remote_name)
        .to_string();
    (clean_name, "custom".to_string(), 80)
}

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect()
}

fn build_snippet(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 140 {
        let cut: String = collapsed.chars().take(137).collect();
        format!("{cut}...")
    } else {
        collapsed
    }
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[allow(dead_code)]
fn _parse_iso(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}
