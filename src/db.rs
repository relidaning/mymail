use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub email: String,
    pub display_name: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: String, // "tls" | "starttls"
    pub username: String,
    pub is_demo: bool,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mailbox {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub remote_name: String,
    pub role: String, // "inbox" | "sent" | "drafts" | "flagged" | "archive" | "trash" | "custom"
    pub unread_count: u32,
    pub total_count: u32,
    pub sort_order: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: String,
    pub account_id: String,
    pub mailbox_id: String,
    pub remote_uid: Option<u32>,
    pub message_id: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub subject: String,
    pub snippet: String,
    pub date_ts: i64,
    pub date_iso: String,
    pub is_read: bool,
    pub is_flagged: bool,
    pub has_attachments: bool,
    pub account_label: String,
    pub mailbox_role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDetail {
    pub summary: MessageSummary,
    pub text_body: String,
    pub html_body: Option<String>,
    pub in_reply_to: Option<String>,
    pub attachments: Vec<AttachmentMeta>,
}

pub struct NewMessageRecord<'a> {
    pub id: &'a str,
    pub account_id: &'a str,
    pub mailbox_id: &'a str,
    pub remote_uid: Option<u32>,
    pub message_id: &'a str,
    pub in_reply_to: Option<&'a str>,
    pub from_name: &'a str,
    pub from_addr: &'a str,
    pub to_addrs: &'a str,
    pub cc_addrs: &'a str,
    pub subject: &'a str,
    pub snippet: &'a str,
    pub text_body: &'a str,
    pub html_body: Option<&'a str>,
    pub date_ts: i64,
    pub date_iso: &'a str,
    pub is_read: bool,
    pub is_flagged: bool,
    pub attachments: Vec<(&'a str, &'a str, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMessageFlags {
    pub id: String,
    pub is_read: bool,
    pub is_flagged: bool,
}

#[derive(Debug, Clone)]
pub struct OwnedMessageRecord {
    pub id: String,
    pub account_id: String,
    pub mailbox_id: String,
    pub remote_uid: Option<u32>,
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
    pub is_read: bool,
    pub is_flagged: bool,
    pub attachments: Vec<(String, String, u64)>,
}

impl OwnedMessageRecord {
    fn as_ref_record(&self) -> NewMessageRecord<'_> {
        NewMessageRecord {
            id: &self.id,
            account_id: &self.account_id,
            mailbox_id: &self.mailbox_id,
            remote_uid: self.remote_uid,
            message_id: &self.message_id,
            in_reply_to: self.in_reply_to.as_deref(),
            from_name: &self.from_name,
            from_addr: &self.from_addr,
            to_addrs: &self.to_addrs,
            cc_addrs: &self.cc_addrs,
            subject: &self.subject,
            snippet: &self.snippet,
            text_body: &self.text_body,
            html_body: self.html_body.as_deref(),
            date_ts: self.date_ts,
            date_iso: &self.date_iso,
            is_read: self.is_read,
            is_flagged: self.is_flagged,
            attachments: self
                .attachments
                .iter()
                .map(|(n, c, s)| (n.as_str(), c.as_str(), *s))
                .collect(),
        }
    }
}

pub struct MailStore {
    conn: Connection,
}

impl MailStore {
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("Failed to create database directory {}: {e}", parent.display())
            })?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("Failed to open SQLite database {}: {e}", db_path.display()))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            ",
        )
        .map_err(|e| format!("Failed to configure SQLite pragmas: {e}"))?;

        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS accounts (
                    id TEXT PRIMARY KEY,
                    label TEXT NOT NULL,
                    email TEXT NOT NULL UNIQUE,
                    display_name TEXT NOT NULL,
                    imap_host TEXT NOT NULL,
                    imap_port INTEGER NOT NULL,
                    imap_tls INTEGER NOT NULL DEFAULT 1,
                    smtp_host TEXT NOT NULL,
                    smtp_port INTEGER NOT NULL,
                    smtp_tls TEXT NOT NULL DEFAULT 'starttls',
                    username TEXT NOT NULL,
                    is_demo INTEGER NOT NULL DEFAULT 0,
                    last_sync_at TEXT,
                    last_error TEXT
                );

                CREATE TABLE IF NOT EXISTS mailboxes (
                    id TEXT PRIMARY KEY,
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    name TEXT NOT NULL,
                    remote_name TEXT NOT NULL,
                    role TEXT NOT NULL,
                    sort_order INTEGER NOT NULL DEFAULT 100,
                    UNIQUE(account_id, remote_name)
                );

                CREATE TABLE IF NOT EXISTS messages (
                    id TEXT PRIMARY KEY,
                    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
                    remote_uid INTEGER,
                    message_id TEXT NOT NULL,
                    in_reply_to TEXT,
                    from_name TEXT NOT NULL,
                    from_addr TEXT NOT NULL,
                    to_addrs TEXT NOT NULL,
                    cc_addrs TEXT NOT NULL DEFAULT '',
                    subject TEXT NOT NULL,
                    snippet TEXT NOT NULL,
                    text_body TEXT NOT NULL,
                    html_body TEXT,
                    date_ts INTEGER NOT NULL,
                    date_iso TEXT NOT NULL,
                    is_read INTEGER NOT NULL DEFAULT 0,
                    is_flagged INTEGER NOT NULL DEFAULT 0,
                    has_attachments INTEGER NOT NULL DEFAULT 0,
                    UNIQUE(account_id, mailbox_id, remote_uid)
                );

                CREATE INDEX IF NOT EXISTS idx_messages_mailbox_date
                    ON messages(mailbox_id, date_ts DESC);
                CREATE INDEX IF NOT EXISTS idx_messages_account_date
                    ON messages(account_id, date_ts DESC);
                CREATE INDEX IF NOT EXISTS idx_messages_mailbox_read
                    ON messages(mailbox_id, is_read);
                CREATE INDEX IF NOT EXISTS idx_messages_flagged
                    ON messages(is_flagged, mailbox_id);

                CREATE TABLE IF NOT EXISTS attachments (
                    id TEXT PRIMARY KEY,
                    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                    filename TEXT NOT NULL,
                    content_type TEXT NOT NULL,
                    size_bytes INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_attachments_message_id
                    ON attachments(message_id);
                ",
            )
            .map_err(|e| format!("Failed to initialize SQLite schema: {e}"))
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, label, email, display_name, imap_host, imap_port, imap_tls,
                        smtp_host, smtp_port, smtp_tls, username, is_demo, last_sync_at, last_error
                 FROM accounts ORDER BY is_demo ASC, label ASC",
            )
            .map_err(|e| format!("Failed to prepare list_accounts: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Account {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    email: row.get(2)?,
                    display_name: row.get(3)?,
                    imap_host: row.get(4)?,
                    imap_port: row.get::<_, u16>(5)?,
                    imap_tls: row.get::<_, i64>(6)? != 0,
                    smtp_host: row.get(7)?,
                    smtp_port: row.get::<_, u16>(8)?,
                    smtp_tls: row.get(9)?,
                    username: row.get(10)?,
                    is_demo: row.get::<_, i64>(11)? != 0,
                    last_sync_at: row.get(12)?,
                    last_error: row.get(13)?,
                })
            })
            .map_err(|e| format!("Failed to query accounts: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode accounts: {e}"))
    }

    pub fn get_account(&self, id: &str) -> Result<Option<Account>, String> {
        self.conn
            .query_row(
                "SELECT id, label, email, display_name, imap_host, imap_port, imap_tls,
                        smtp_host, smtp_port, smtp_tls, username, is_demo, last_sync_at, last_error
                 FROM accounts WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Account {
                        id: row.get(0)?,
                        label: row.get(1)?,
                        email: row.get(2)?,
                        display_name: row.get(3)?,
                        imap_host: row.get(4)?,
                        imap_port: row.get::<_, u16>(5)?,
                        imap_tls: row.get::<_, i64>(6)? != 0,
                        smtp_host: row.get(7)?,
                        smtp_port: row.get::<_, u16>(8)?,
                        smtp_tls: row.get(9)?,
                        username: row.get(10)?,
                        is_demo: row.get::<_, i64>(11)? != 0,
                        last_sync_at: row.get(12)?,
                        last_error: row.get(13)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Failed to fetch account: {e}"))
    }

    pub fn upsert_account(&self, acc: &Account) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO accounts (
                    id, label, email, display_name, imap_host, imap_port, imap_tls,
                    smtp_host, smtp_port, smtp_tls, username, is_demo, last_sync_at, last_error
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
                ON CONFLICT(id) DO UPDATE SET
                    label = excluded.label,
                    email = excluded.email,
                    display_name = excluded.display_name,
                    imap_host = excluded.imap_host,
                    imap_port = excluded.imap_port,
                    imap_tls = excluded.imap_tls,
                    smtp_host = excluded.smtp_host,
                    smtp_port = excluded.smtp_port,
                    smtp_tls = excluded.smtp_tls,
                    username = excluded.username",
                params![
                    acc.id,
                    acc.label,
                    acc.email,
                    acc.display_name,
                    acc.imap_host,
                    acc.imap_port,
                    i32::from(acc.imap_tls),
                    acc.smtp_host,
                    acc.smtp_port,
                    acc.smtp_tls,
                    acc.username,
                    i32::from(acc.is_demo),
                    acc.last_sync_at,
                    acc.last_error
                ],
            )
            .map_err(|e| format!("Failed to save account: {e}"))?;
        Ok(())
    }

    pub fn update_account_sync_status(
        &self,
        account_id: &str,
        last_sync_at: Option<&str>,
        last_error: Option<&str>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE accounts SET last_sync_at = COALESCE(?2, last_sync_at), last_error = ?3 WHERE id = ?1",
                params![account_id, last_sync_at, last_error],
            )
            .map_err(|e| format!("Failed to update account sync status: {e}"))?;
        Ok(())
    }

    pub fn delete_account(&self, account_id: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![account_id])
            .map_err(|e| format!("Failed to delete account: {e}"))?;
        Ok(())
    }

    pub fn ensure_mailbox(
        &self,
        id: &str,
        account_id: &str,
        name: &str,
        remote_name: &str,
        role: &str,
        sort_order: i32,
    ) -> Result<String, String> {
        self.conn
            .execute(
                "INSERT INTO mailboxes (id, account_id, name, remote_name, role, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(account_id, remote_name) DO UPDATE SET
                    name = excluded.name,
                    role = excluded.role,
                    sort_order = excluded.sort_order",
                params![id, account_id, name, remote_name, role, sort_order],
            )
            .map_err(|e| format!("Failed to ensure mailbox: {e}"))?;
        self.conn
            .query_row(
                "SELECT id FROM mailboxes WHERE account_id = ?1 AND remote_name = ?2",
                params![account_id, remote_name],
                |r| r.get(0),
            )
            .map_err(|e| format!("Failed to query mailbox id: {e}"))
    }

    pub fn list_mailboxes(&self) -> Result<Vec<Mailbox>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT m.id, m.account_id, m.name, m.remote_name, m.role, m.sort_order,
                        COALESCE(SUM(CASE WHEN msg.is_read = 0 THEN 1 ELSE 0 END), 0) AS unread_count,
                        COUNT(msg.id) AS total_count
                 FROM mailboxes m
                 LEFT JOIN messages msg ON msg.mailbox_id = m.id
                 GROUP BY m.id
                 ORDER BY m.account_id, m.sort_order ASC, m.name ASC",
            )
            .map_err(|e| format!("Failed to prepare list_mailboxes: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Mailbox {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    name: row.get(2)?,
                    remote_name: row.get(3)?,
                    role: row.get(4)?,
                    sort_order: row.get(5)?,
                    unread_count: row.get::<_, u32>(6)?,
                    total_count: row.get::<_, u32>(7)?,
                })
            })
            .map_err(|e| format!("Failed to query mailboxes: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode mailboxes: {e}"))
    }

    pub fn list_mailbox_uid_flags(
        &self,
        account_id: &str,
        mailbox_id: &str,
    ) -> Result<HashMap<u32, CachedMessageFlags>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT remote_uid, id, is_read, is_flagged
                 FROM messages
                 WHERE account_id = ?1 AND mailbox_id = ?2 AND remote_uid IS NOT NULL",
            )
            .map_err(|e| format!("Failed to prepare list_mailbox_uid_flags: {e}"))?;
        let rows = stmt
            .query_map(params![account_id, mailbox_id], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    CachedMessageFlags {
                        id: row.get(1)?,
                        is_read: row.get::<_, i64>(2)? != 0,
                        is_flagged: row.get::<_, i64>(3)? != 0,
                    },
                ))
            })
            .map_err(|e| format!("Failed to query cached message flags: {e}"))?;
        let mut map = HashMap::new();
        for item in rows {
            let (uid, flags) = item.map_err(|e| format!("Failed to decode cached flags: {e}"))?;
            map.insert(uid, flags);
        }
        Ok(map)
    }

    pub fn apply_sync_batch(
        &mut self,
        flag_updates: &[(String, bool, bool)],
        new_messages: &[OwnedMessageRecord],
    ) -> Result<(), String> {
        if flag_updates.is_empty() && new_messages.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("Failed to begin sync transaction: {e}"))?;

        if !flag_updates.is_empty() {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE messages SET is_read = ?2, is_flagged = ?3 WHERE id = ?1",
                )
                .map_err(|e| format!("Failed to prepare flag update: {e}"))?;
            for (id, is_read, is_flagged) in flag_updates {
                stmt.execute(params![id, i32::from(*is_read), i32::from(*is_flagged)])
                    .map_err(|e| format!("Failed to update cached message flags: {e}"))?;
            }
        }

        for rec in new_messages {
            upsert_message_on_conn(&tx, rec.as_ref_record())?;
        }

        tx.commit()
            .map_err(|e| format!("Failed to commit sync transaction: {e}"))?;
        Ok(())
    }

    pub fn insert_or_update_message(&self, rec: NewMessageRecord<'_>) -> Result<String, String> {
        upsert_message_on_conn(&self.conn, rec)
    }

    /// Query messages using a virtual smart scope (`all_inboxes`, `all_flagged`, `all_unread`)
    /// or a concrete `mailbox_id`, plus optional filter (`all`, `unread`, `flagged`) and search text.
    pub fn list_messages(
        &self,
        scope: &str,
        filter: &str,
        search: &str,
    ) -> Result<Vec<MessageSummary>, String> {
        let mut sql = String::from(
            "SELECT msg.id, msg.account_id, msg.mailbox_id, msg.remote_uid, msg.message_id,
                    msg.from_name, msg.from_addr, msg.to_addrs, msg.cc_addrs, msg.subject,
                    msg.snippet, msg.date_ts, msg.date_iso, msg.is_read, msg.is_flagged,
                    msg.has_attachments, acc.label, mb.role
             FROM messages msg
             JOIN accounts acc ON acc.id = msg.account_id
             JOIN mailboxes mb ON mb.id = msg.mailbox_id
             WHERE 1=1 ",
        );

        let mut bind_values: Vec<String> = Vec::new();
        match scope {
            "all_inboxes" => {
                sql.push_str(" AND mb.role = 'inbox' ");
            }
            "all_flagged" => {
                sql.push_str(" AND msg.is_flagged = 1 AND mb.role != 'trash' ");
            }
            "all_unread" => {
                sql.push_str(" AND msg.is_read = 0 AND mb.role != 'trash' ");
            }
            concrete_id => {
                sql.push_str(" AND msg.mailbox_id = ? ");
                bind_values.push(concrete_id.to_string());
            }
        }

        match filter {
            "unread" => sql.push_str(" AND msg.is_read = 0 "),
            "flagged" => sql.push_str(" AND msg.is_flagged = 1 "),
            _ => {}
        }

        let q = search.trim();
        if !q.is_empty() {
            let pattern = format!("%{}%", q.to_lowercase());
            sql.push_str(
                " AND (LOWER(msg.subject) LIKE ? OR LOWER(msg.from_name) LIKE ?
                       OR LOWER(msg.from_addr) LIKE ? OR LOWER(msg.snippet) LIKE ?
                       OR LOWER(msg.text_body) LIKE ?) ",
            );
            for _ in 0..5 {
                bind_values.push(pattern.clone());
            }
        }

        sql.push_str(" ORDER BY msg.date_ts DESC LIMIT 500 ");

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare list_messages: {e}"))?;
        let params_refs: Vec<&dyn rusqlite::ToSql> =
            bind_values.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt
            .query_map(params_refs.as_slice(), |row| {
                Ok(MessageSummary {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    mailbox_id: row.get(2)?,
                    remote_uid: row.get(3)?,
                    message_id: row.get(4)?,
                    from_name: row.get(5)?,
                    from_addr: row.get(6)?,
                    to_addrs: row.get(7)?,
                    cc_addrs: row.get(8)?,
                    subject: row.get(9)?,
                    snippet: row.get(10)?,
                    date_ts: row.get(11)?,
                    date_iso: row.get(12)?,
                    is_read: row.get::<_, i64>(13)? != 0,
                    is_flagged: row.get::<_, i64>(14)? != 0,
                    has_attachments: row.get::<_, i64>(15)? != 0,
                    account_label: row.get(16)?,
                    mailbox_role: row.get(17)?,
                })
            })
            .map_err(|e| format!("Failed to query messages: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode messages: {e}"))
    }

    pub fn get_message_detail(&self, id: &str) -> Result<Option<MessageDetail>, String> {
        let row_opt = self
            .conn
            .query_row(
                "SELECT msg.id, msg.account_id, msg.mailbox_id, msg.remote_uid, msg.message_id,
                        msg.from_name, msg.from_addr, msg.to_addrs, msg.cc_addrs, msg.subject,
                        msg.snippet, msg.date_ts, msg.date_iso, msg.is_read, msg.is_flagged,
                        msg.has_attachments, acc.label, mb.role, msg.text_body, msg.html_body,
                        msg.in_reply_to
                 FROM messages msg
                 JOIN accounts acc ON acc.id = msg.account_id
                 JOIN mailboxes mb ON mb.id = msg.mailbox_id
                 WHERE msg.id = ?1",
                params![id],
                |row| {
                    let summary = MessageSummary {
                        id: row.get(0)?,
                        account_id: row.get(1)?,
                        mailbox_id: row.get(2)?,
                        remote_uid: row.get(3)?,
                        message_id: row.get(4)?,
                        from_name: row.get(5)?,
                        from_addr: row.get(6)?,
                        to_addrs: row.get(7)?,
                        cc_addrs: row.get(8)?,
                        subject: row.get(9)?,
                        snippet: row.get(10)?,
                        date_ts: row.get(11)?,
                        date_iso: row.get(12)?,
                        is_read: row.get::<_, i64>(13)? != 0,
                        is_flagged: row.get::<_, i64>(14)? != 0,
                        has_attachments: row.get::<_, i64>(15)? != 0,
                        account_label: row.get(16)?,
                        mailbox_role: row.get(17)?,
                    };
                    Ok((
                        summary,
                        row.get::<_, String>(18)?,
                        row.get::<_, Option<String>>(19)?,
                        row.get::<_, Option<String>>(20)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Failed to fetch message detail: {e}"))?;

        let Some((summary, text_body, html_body, in_reply_to)) = row_opt else {
            return Ok(None);
        };

        let mut att_stmt = self
            .conn
            .prepare(
                "SELECT id, filename, content_type, size_bytes FROM attachments WHERE message_id = ?1",
            )
            .map_err(|e| format!("Failed to prepare attachments query: {e}"))?;
        let attachments = att_stmt
            .query_map(params![id], |row| {
                Ok(AttachmentMeta {
                    id: row.get(0)?,
                    filename: row.get(1)?,
                    content_type: row.get(2)?,
                    size_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                })
            })
            .map_err(|e| format!("Failed to query attachments: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode attachments: {e}"))?;

        Ok(Some(MessageDetail {
            summary,
            text_body,
            html_body,
            in_reply_to,
            attachments,
        }))
    }

    pub fn set_read(&self, id: &str, is_read: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE messages SET is_read = ?2 WHERE id = ?1",
                params![id, i32::from(is_read)],
            )
            .map_err(|e| format!("Failed to update read state: {e}"))?;
        Ok(())
    }

    pub fn set_flagged(&self, id: &str, is_flagged: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE messages SET is_flagged = ?2 WHERE id = ?1",
                params![id, i32::from(is_flagged)],
            )
            .map_err(|e| format!("Failed to update flagged state: {e}"))?;
        Ok(())
    }

    pub fn move_to_role(&self, message_id: &str, target_role: &str) -> Result<bool, String> {
        let info: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT msg.account_id, mb.role, msg.mailbox_id
                 FROM messages msg
                 JOIN mailboxes mb ON mb.id = msg.mailbox_id
                 WHERE msg.id = ?1",
                params![message_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Failed to look up message mailbox: {e}"))?;

        let Some((account_id, current_role, _)) = info else {
            return Ok(false);
        };

        if current_role == "trash" && target_role == "trash" {
            self.conn
                .execute("DELETE FROM messages WHERE id = ?1", params![message_id])
                .map_err(|e| format!("Failed to permanently delete message: {e}"))?;
            return Ok(true);
        }

        let target_mailbox: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM mailboxes WHERE account_id = ?1 AND role = ?2 LIMIT 1",
                params![account_id, target_role],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Failed to look up target mailbox: {e}"))?;

        let mailbox_id = match target_mailbox {
            Some(id) => id,
            None => {
                let new_id = format!("{account_id}-{target_role}");
                let label = capitalize_role(target_role);
                self.ensure_mailbox(&new_id, &account_id, &label, &label, target_role, 60)?
            }
        };

        self.conn
            .execute(
                "UPDATE messages SET mailbox_id = ?2, remote_uid = NULL WHERE id = ?1",
                params![message_id, mailbox_id],
            )
            .map_err(|e| format!("Failed to move message: {e}"))?;
        Ok(true)
    }

    pub fn find_mailbox_by_role(
        &self,
        account_id: &str,
        role: &str,
    ) -> Result<Option<Mailbox>, String> {
        self.conn
            .query_row(
                "SELECT m.id, m.account_id, m.name, m.remote_name, m.role, m.sort_order, 0, 0
                 FROM mailboxes m WHERE m.account_id = ?1 AND m.role = ?2 LIMIT 1",
                params![account_id, role],
                |row| {
                    Ok(Mailbox {
                        id: row.get(0)?,
                        account_id: row.get(1)?,
                        name: row.get(2)?,
                        remote_name: row.get(3)?,
                        role: row.get(4)?,
                        sort_order: row.get(5)?,
                        unread_count: row.get(6)?,
                        total_count: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Failed to find mailbox by role: {e}"))
    }

    pub fn clear_demo_accounts(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM accounts WHERE is_demo = 1", [])
            .map_err(|e| format!("Failed to remove demo accounts: {e}"))?;
        Ok(())
    }

    pub fn get_counts(&self) -> Result<(u32, u32, u32), String> {
        let all_inboxes_unread: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM messages msg JOIN mailboxes mb ON mb.id = msg.mailbox_id
                 WHERE mb.role = 'inbox' AND msg.is_read = 0",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Failed to count unread inbox: {e}"))?;
        let all_flagged: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM messages msg JOIN mailboxes mb ON mb.id = msg.mailbox_id
                 WHERE msg.is_flagged = 1 AND mb.role != 'trash'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Failed to count flagged: {e}"))?;
        let all_unread: u32 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM messages msg JOIN mailboxes mb ON mb.id = msg.mailbox_id
                 WHERE msg.is_read = 0 AND mb.role != 'trash'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Failed to count unread: {e}"))?;
        Ok((all_inboxes_unread, all_flagged, all_unread))
    }
}

fn upsert_message_on_conn(conn: &Connection, rec: NewMessageRecord<'_>) -> Result<String, String> {
    let has_att = i32::from(!rec.attachments.is_empty());
    let existing_id: Option<String> = if let Some(uid) = rec.remote_uid {
        conn.query_row(
            "SELECT id FROM messages WHERE account_id = ?1 AND mailbox_id = ?2 AND remote_uid = ?3",
            params![rec.account_id, rec.mailbox_id, uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Failed to check existing message: {e}"))?
    } else {
        None
    };

    let target_id = existing_id.unwrap_or_else(|| rec.id.to_string());
    conn.prepare_cached(
        "INSERT INTO messages (
            id, account_id, mailbox_id, remote_uid, message_id, in_reply_to,
            from_name, from_addr, to_addrs, cc_addrs, subject, snippet,
            text_body, html_body, date_ts, date_iso, is_read, is_flagged, has_attachments
        ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
        ON CONFLICT(id) DO UPDATE SET
            message_id = excluded.message_id,
            in_reply_to = excluded.in_reply_to,
            from_name = excluded.from_name,
            from_addr = excluded.from_addr,
            to_addrs = excluded.to_addrs,
            cc_addrs = excluded.cc_addrs,
            subject = excluded.subject,
            snippet = excluded.snippet,
            text_body = excluded.text_body,
            html_body = excluded.html_body,
            date_ts = excluded.date_ts,
            date_iso = excluded.date_iso,
            is_read = excluded.is_read,
            is_flagged = excluded.is_flagged,
            has_attachments = excluded.has_attachments",
    )
    .map_err(|e| format!("Failed to prepare message upsert: {e}"))?
    .execute(params![
        target_id,
        rec.account_id,
        rec.mailbox_id,
        rec.remote_uid,
        rec.message_id,
        rec.in_reply_to,
        rec.from_name,
        rec.from_addr,
        rec.to_addrs,
        rec.cc_addrs,
        rec.subject,
        rec.snippet,
        rec.text_body,
        rec.html_body,
        rec.date_ts,
        rec.date_iso,
        i32::from(rec.is_read),
        i32::from(rec.is_flagged),
        has_att
    ])
    .map_err(|e| format!("Failed to insert/update message: {e}"))?;

    conn.prepare_cached("DELETE FROM attachments WHERE message_id = ?1")
        .map_err(|e| format!("Failed to prepare attachment cleanup: {e}"))?
        .execute(params![target_id])
        .map_err(|e| format!("Failed to clear old attachments: {e}"))?;

    if !rec.attachments.is_empty() {
        let mut att_stmt = conn
            .prepare_cached(
                "INSERT INTO attachments (id, message_id, filename, content_type, size_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(|e| format!("Failed to prepare attachment insert: {e}"))?;
        for (idx, (filename, content_type, size_bytes)) in rec.attachments.into_iter().enumerate() {
            let att_id = format!("{target_id}-att-{idx}");
            att_stmt
                .execute(params![
                    att_id,
                    target_id,
                    filename,
                    content_type,
                    size_bytes as i64
                ])
                .map_err(|e| format!("Failed to insert attachment metadata: {e}"))?;
        }
    }

    Ok(target_id)
}

fn capitalize_role(role: &str) -> String {
    let mut chars = role.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Folder".to_string(),
    }
}
