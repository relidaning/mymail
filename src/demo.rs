use crate::db::{Account, MailStore, NewMessageRecord};
use chrono::{Duration, Utc};

const DEMO_ACCOUNT_ID: &str = "demo-preview";

pub fn seed_demo_mailbox_if_empty(store: &MailStore) -> Result<bool, String> {
    let accounts = store.list_accounts()?;
    if !accounts.is_empty() {
        return Ok(false);
    }

    let now = Utc::now();
    let acc = Account {
        id: DEMO_ACCOUNT_ID.to_string(),
        label: "Preview Mail".to_string(),
        email: "alex.rivera@example.org".to_string(),
        display_name: "Alex Rivera".to_string(),
        imap_host: "imap.example.org".to_string(),
        imap_port: 993,
        imap_tls: true,
        smtp_host: "smtp.example.org".to_string(),
        smtp_port: 587,
        smtp_tls: "starttls".to_string(),
        username: "alex.rivera@example.org".to_string(),
        is_demo: true,
        last_sync_at: Some(now.to_rfc3339()),
        last_error: None,
    };
    store.upsert_account(&acc)?;

    let inbox_id = store.ensure_mailbox(
        "demo-inbox",
        DEMO_ACCOUNT_ID,
        "Inbox",
        "INBOX",
        "inbox",
        10,
    )?;
    let sent_id = store.ensure_mailbox(
        "demo-sent",
        DEMO_ACCOUNT_ID,
        "Sent",
        "Sent",
        "sent",
        20,
    )?;
    let _drafts_id = store.ensure_mailbox(
        "demo-drafts",
        DEMO_ACCOUNT_ID,
        "Drafts",
        "Drafts",
        "drafts",
        30,
    )?;
    let archive_id = store.ensure_mailbox(
        "demo-archive",
        DEMO_ACCOUNT_ID,
        "Archive",
        "Archive",
        "archive",
        40,
    )?;
    let _trash_id = store.ensure_mailbox(
        "demo-trash",
        DEMO_ACCOUNT_ID,
        "Trash",
        "Trash",
        "trash",
        50,
    )?;

    let samples = [
        (
            "demo-msg-1",
            inbox_id.as_str(),
            "<welcome@mymail.local>",
            "MyMail Guide",
            "guide@mymail.local",
            "alex.rivera@example.org",
            "Welcome to MyMail — iOS-style Mail for Omarchy",
            "Add your IMAP/SMTP account in Settings, or open Activity to inspect live metrics.",
            "Welcome to MyMail!\n\nThis built-in preview mailbox lets you explore the iOS-style 3-pane Mail interface right away.\n\nQuick tips:\n- Open Settings in the sidebar and choose Add Account to connect Gmail (App Password), iCloud, Fastmail, QQ/163, or any custom IMAP/SMTP server.\n- Press 'c' to compose, 'r' to reply, 'f' to flag, '/' to search, and '?' for keyboard shortcuts.\n- Open 'Activity & Metrics' in the sidebar to inspect live charts computed from logs/YYYY-MM-DD.log.",
            Some(r#"<div style="font-family: -apple-system, BlinkMacSystemFont, 'SF Pro Text', sans-serif; line-height: 1.55; color: #1c1c1e;">
                <h2 style="margin: 0 0 12px; font-size: 20px; font-weight: 600;">Welcome to MyMail</h2>
                <p>This built-in <strong>Preview Mailbox</strong> lets you try the iOS-style 3-pane interface on Omarchy before adding your IMAP/SMTP credentials.</p>
                <div style="background: #f2f2f7; border-radius: 12px; padding: 14px 16px; margin: 16px 0;">
                    <div style="font-weight: 600; margin-bottom: 6px;">Getting Started</div>
                    <ul style="margin: 0; padding-left: 18px;">
                        <li>Open <strong>Settings</strong> in the sidebar and choose <strong>Add Account</strong> to connect iCloud, Gmail (App Password), Fastmail, or custom IMAP/SMTP.</li>
                        <li>Press <code>?</code> anytime for keyboard shortcuts (<code>j</code>/<code>k</code>, <code>r</code>, <code>f</code>, <code>c</code>).</li>
                        <li>Open <strong>Activity &amp; Metrics</strong> to view sync latency, QPS, and error-rate charts from daily logs.</li>
                    </ul>
                </div>
            </div>"#),
            12,
            false,
            true,
            vec![],
        ),
        (
            "demo-msg-2",
            inbox_id.as_str(),
            "<release@omarchy.org>",
            "Omarchy Release Notes",
            "updates@omarchy.org",
            "alex.rivera@example.org",
            "Hyprland + Wayland Desktop Polish Digest",
            "Summary of this week's theme color tokens, fractional scaling improvements, and launcher shortcuts.",
            "Hi Alex,\n\nHere is your weekly Omarchy desktop summary:\n1. Theme accent tokens now sync automatically across GTK and WebKit apps.\n2. Press Super + Space to launch newly installed desktop tools.\n\nBest,\nOmarchy Team",
            Some(r#"<div style="font-family: -apple-system, sans-serif; line-height: 1.55;">
                <p>Hi Alex,</p>
                <p>Here is this week's desktop polish summary for your workstation:</p>
                <table style="width: 100%; border-collapse: collapse; margin: 12px 0; font-size: 14px;">
                    <tr style="border-bottom: 1px solid #e5e5ea;"><th align="left" style="padding: 8px 0;">Component</th><th align="left" style="padding: 8px 0;">Status</th></tr>
                    <tr style="border-bottom: 1px solid #e5e5ea;"><td style="padding: 8px 0;">Theme accent sync</td><td style="padding: 8px 0; color: #34c759; font-weight: 600;">Active</td></tr>
                    <tr><td style="padding: 8px 0;">App launcher integration</td><td style="padding: 8px 0; color: #007aff; font-weight: 600;">Ready</td></tr>
                </table>
            </div>"#),
            78,
            false,
            false,
            vec![("release-notes.pdf", "application/pdf", 184320)],
        ),
        (
            "demo-msg-3",
            inbox_id.as_str(),
            "<ci@git.local>",
            "Elena Vance",
            "elena@studio.example",
            "alex.rivera@example.org",
            "Re: Rust WebKitGTK IPC Architecture Review",
            "Checked the PR — embedding the UI assets with include_str! keeps deployment to a single binary.",
            "Hey Alex,\n\nI reviewed the IPC handler and SQLite WAL cache layout. Keeping HTML rendering inside a sandboxed iframe while Rust owns IMAP/SMTP and credentials is super clean.\n\nTalk soon,\nElena",
            None,
            245,
            true,
            true,
            vec![],
        ),
        (
            "demo-msg-4",
            inbox_id.as_str(),
            "<receipts@cloud.example>",
            "Cloud Storage Billing",
            "billing@cloud.example",
            "alex.rivera@example.org",
            "Monthly Receipt — November Backup Storage",
            "Total charged: $4.00. Invoice #INV-2026-1142 is attached for your records.",
            "Thank you for your payment of $4.00 for November Backup Storage.\nInvoice: #INV-2026-1142",
            None,
            1440,
            true,
            false,
            vec![("INV-2026-1142.pdf", "application/pdf", 64210)],
        ),
        (
            "demo-msg-5",
            sent_id.as_str(),
            "<sent-1@mymail.local>",
            "Alex Rivera",
            "alex.rivera@example.org",
            "elena@studio.example",
            "Rust WebKitGTK IPC Architecture Review",
            "Drafted the initial single-binary Rust mail manager layout in /data/apps/mymail.",
            "Hi Elena,\n\nI've put together the initial layout for MyMail in Rust with SQLite caching and daily log metrics.\n\nBest,\nAlex",
            None,
            300,
            true,
            false,
            vec![],
        ),
        (
            "demo-msg-6",
            archive_id.as_str(),
            "<arch-1@mymail.local>",
            "Design Weekly",
            "editorial@design.example",
            "alex.rivera@example.org",
            "Typography & Grouping in iOS Mail Interfaces",
            "Why grouped inset cards, hairline dividers, and restrained blue indicators feel calm.",
            "Quiet surfaces, clear hierarchy, and predictable swipe/toolbar actions reduce inbox fatigue.",
            None,
            4320,
            true,
            false,
            vec![],
        ),
    ];

    for (
        id,
        mailbox_id,
        message_id,
        from_name,
        from_addr,
        to_addrs,
        subject,
        snippet,
        text_body,
        html_body,
        mins_ago,
        is_read,
        is_flagged,
        attachments,
    ) in samples
    {
        let dt = now - Duration::minutes(mins_ago);
        store.insert_or_update_message(NewMessageRecord {
            id,
            account_id: DEMO_ACCOUNT_ID,
            mailbox_id,
            remote_uid: None,
            message_id,
            in_reply_to: None,
            from_name,
            from_addr,
            to_addrs,
            cc_addrs: "",
            subject,
            snippet,
            text_body,
            html_body,
            date_ts: dt.timestamp(),
            date_iso: &dt.to_rfc3339(),
            is_read,
            is_flagged,
            attachments,
        })?;
    }

    Ok(true)
}
