use crate::config::AppConfig;
use crate::db::{Account, MailStore};
use crate::demo;
use crate::logging::{AppLogger, Outcome};
use crate::mail::{self, ComposePayload};
use crate::metrics;
use crate::secrets;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::unix::WindowExtUnix;
use tao::window::WindowBuilder;
use uuid::Uuid;
use wry::http::Response;
use wry::{WebViewBuilder, WebViewBuilderExtUnix};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

#[derive(Debug)]
enum UserEvent {
    IpcCall(String),
    EvalJs(String),
    Quit,
}

#[derive(Debug)]
struct LocalIpcJob {
    id: u64,
    action: String,
    payload: Value,
}

#[derive(Default)]
struct SyncCoordinator {
    state: Mutex<(bool, bool)>, // (running, pending)
}

impl SyncCoordinator {
    fn trigger(
        self: &Arc<Self>,
        coalesce_only: bool,
        config: &AppConfig,
        logger: &AppLogger,
        store: &Arc<Mutex<MailStore>>,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        {
            let Ok(mut st) = self.state.lock() else { return };
            if st.0 {
                if !coalesce_only {
                    st.1 = true;
                }
                return;
            }
            st.0 = true;
            st.1 = false;
        }

        let coord = Arc::clone(self);
        let cfg = config.clone();
        let log = logger.clone();
        let st = Arc::clone(store);
        let px = proxy.clone();
        thread::spawn(move || loop {
            sync_all_accounts(&cfg, &log, &st, Some(&px));
            let Ok(mut guard) = coord.state.lock() else {
                break;
            };
            if guard.1 {
                guard.1 = false;
            } else {
                guard.0 = false;
                break;
            }
        });
    }
}
#[derive(Debug, Deserialize)]
struct RpcRequest {
    id: u64,
    action: String,
    #[serde(default)]
    payload: Value,
}

#[derive(Debug, Serialize)]
struct RpcReply {
    id: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub fn run_gui(config: AppConfig, logger: AppLogger, start: Instant) -> Result<(), String> {
    gtk::glib::set_prgname(Some("mymail"));
    gtk::glib::set_application_name("MyMail");
    let store = MailStore::open(&config.db_path)?;
    if config.demo_mode {
        let _ = demo::seed_demo_mailbox_if_empty(&store)?;
    }
    let store = Arc::new(Mutex::new(store));

    gtk::init().map_err(|e| format!("Failed to initialize GTK: {e}"))?;
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("MyMail")
        .with_inner_size(LogicalSize::new(1240.0, 800.0))
        .with_min_inner_size(LogicalSize::new(900.0, 580.0))
        .build(&event_loop)
        .map_err(|e| format!("Failed to create application window: {e}"))?;
    let container = window
        .default_vbox()
        .ok_or("Failed to find the application window's GTK container")?;

    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_custom_protocol("mymail".to_string(), move |_webview_id, request| {
            let path = request.uri().path();
            let (mime, body) = match path {
                "/styles.css" => ("text/css; charset=utf-8", STYLES_CSS.as_bytes().to_vec()),
                "/app.js" => (
                    "application/javascript; charset=utf-8",
                    APP_JS.as_bytes().to_vec(),
                ),
                _ => ("text/html; charset=utf-8", INDEX_HTML.as_bytes().to_vec()),
            };
            Response::builder()
                .header("Content-Type", mime)
                .status(200)
                .body(body.into())
                .unwrap()
        })
        .with_ipc_handler(move |req| {
            let body = req.body().to_string();
            let _ = ipc_proxy.send_event(UserEvent::IpcCall(body));
        })
        .with_url("mymail://localhost/index.html")
        .build_gtk(container)
        .map_err(|e| format!("Failed to initialize WebKitGTK webview: {e}"))?;

    let _ = logger.record_operation(
        "app_start",
        Outcome::Ok,
        start.elapsed().as_millis() as u64,
        Some(1),
        Some("gui"),
        None,
    );

    let sync_coord = Arc::new(SyncCoordinator::default());
    let local_tx = spawn_local_ipc_worker(
        config.clone(),
        logger.clone(),
        Arc::clone(&store),
        proxy.clone(),
    );

    if config.auto_sync_minutes > 0 {
        spawn_auto_sync(
            config.clone(),
            logger.clone(),
            Arc::clone(&store),
            proxy.clone(),
            Arc::clone(&sync_coord),
        );
    }

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } => {
                let _ = webview.evaluate_script(
                    "window.__mymailEvent({\"type\":\"window_focused\"});",
                );
            }
            Event::UserEvent(UserEvent::Quit) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::EvalJs(script)) => {
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(UserEvent::IpcCall(raw)) => {
                handle_ipc(
                    &raw,
                    &config,
                    &logger,
                    &store,
                    &proxy,
                    &local_tx,
                    &sync_coord,
                );
            }
            _ => {}
        }
    });
}

fn spawn_local_ipc_worker(
    config: AppConfig,
    logger: AppLogger,
    store: Arc<Mutex<MailStore>>,
    proxy: EventLoopProxy<UserEvent>,
) -> mpsc::Sender<LocalIpcJob> {
    let (tx, rx) = mpsc::channel::<LocalIpcJob>();
    thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            let result = dispatch_local(&job.action, job.payload, &config, &logger, &store);
            send_ipc_reply(&proxy, job.id, result);
        }
    });
    tx
}

fn handle_ipc(
    raw: &str,
    config: &AppConfig,
    logger: &AppLogger,
    store: &Arc<Mutex<MailStore>>,
    proxy: &EventLoopProxy<UserEvent>,
    local_tx: &mpsc::Sender<LocalIpcJob>,
    sync_coord: &Arc<SyncCoordinator>,
) {
    let req: RpcRequest = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(e) => {
            let _ = logger.record_operation(
                "ipc_dispatch",
                Outcome::Err,
                0,
                None,
                None,
                Some(&format!("Malformed IPC payload: {e}")),
            );
            return;
        }
    };

    if req.action == "quit_app" {
        send_ipc_reply(proxy, req.id, Ok(Value::Null));
        let _ = proxy.send_event(UserEvent::Quit);
        return;
    }

    // Long-running network actions run on dedicated threads so neither GTK nor local DB queries stall.
    if matches!(
        req.action.as_str(),
        "test_account" | "save_account" | "sync_all" | "send_email"
    ) {
        let cfg = config.clone();
        let log = logger.clone();
        let st = Arc::clone(store);
        let px = proxy.clone();
        let sc = Arc::clone(sync_coord);
        let req_id = req.id;
        let action = req.action;
        let payload = req.payload;
        thread::spawn(move || {
            let result = dispatch_blocking(&action, payload, &cfg, &log, &st, &px, &sc);
            send_ipc_reply(&px, req_id, result);
        });
        return;
    }

    if let Err(e) = local_tx.send(LocalIpcJob {
        id: req.id,
        action: req.action,
        payload: req.payload,
    }) {
        send_ipc_reply(proxy, req.id, Err(format!("IPC worker unavailable: {e}")));
    }
}

fn dispatch_local(
    action: &str,
    payload: Value,
    config: &AppConfig,
    logger: &AppLogger,
    store: &Arc<Mutex<MailStore>>,
) -> Result<Value, String> {
    if action == "get_metrics" {
        let days = payload
            .get("window_days")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(config.default_window_days);
        let bucket = payload
            .get("bucket_minutes")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(config.bucket_minutes);
        let op_filter = payload
            .get("operation_filter")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let report = metrics::compute_metrics(
            &config.log_dir,
            logger.now(),
            days,
            bucket,
            config.max_files_scanned,
            op_filter,
        )?;
        return serde_json::to_value(report).map_err(|e| e.to_string());
    }

    let guard = store
        .lock()
        .map_err(|_| "Database lock poisoned".to_string())?;

    match action {
        "bootstrap" => {
            let accounts = guard.list_accounts()?;
            let mailboxes = guard.list_mailboxes()?;
            let (inboxes, flagged, unread) = guard.get_counts()?;
            Ok(json!({
                "theme": config.resolve_theme(),
                "accounts": accounts,
                "mailboxes": mailboxes,
                "counts": {
                    "all_inboxes_unread": inboxes,
                    "all_flagged": flagged,
                    "all_unread": unread,
                }
            }))
        }
        "get_sidebar_state" => {
            let accounts = guard.list_accounts()?;
            let mailboxes = guard.list_mailboxes()?;
            let (inboxes, flagged, unread) = guard.get_counts()?;
            Ok(json!({
                "accounts": accounts,
                "mailboxes": mailboxes,
                "counts": {
                    "all_inboxes_unread": inboxes,
                    "all_flagged": flagged,
                    "all_unread": unread,
                }
            }))
        }
        "list_messages" => {
            let scope = payload
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("all_inboxes");
            let filter = payload
                .get("filter")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let search = payload
                .get("search")
                .and_then(Value::as_str)
                .unwrap_or("");
            let rows = guard.list_messages(scope, filter, search)?;
            Ok(serde_json::to_value(rows).map_err(|e| e.to_string())?)
        }
        "get_message" => {
            let id = required_str(&payload, "id")?;
            let detail = guard.get_message_detail(&id)?;
            Ok(serde_json::to_value(detail).map_err(|e| e.to_string())?)
        }
        "set_read" => {
            let id = required_str(&payload, "id")?;
            let is_read = payload
                .get("is_read")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            guard.set_read(&id, is_read)?;
            if let Some(detail) = guard.get_message_detail(&id)? {
                if let (Some(uid), Some(acc)) = (
                    detail.summary.remote_uid,
                    guard.get_account(&detail.summary.account_id)?,
                ) {
                    if let Some(mb) = guard
                        .list_mailboxes()?
                        .into_iter()
                        .find(|m| m.id == detail.summary.mailbox_id)
                    {
                        let cfg = config.clone();
                        let log = logger.clone();
                        thread::spawn(move || {
                            mail::update_remote_flag(
                                &cfg.data_dir,
                                &acc,
                                &mb.remote_name,
                                uid,
                                "\\Seen",
                                is_read,
                                cfg.timeout_secs,
                                &log,
                            );
                        });
                    }
                }
            }
            Ok(Value::Null)
        }
        "set_flagged" => {
            let id = required_str(&payload, "id")?;
            let is_flagged = payload
                .get("is_flagged")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            guard.set_flagged(&id, is_flagged)?;
            if let Some(detail) = guard.get_message_detail(&id)? {
                if let (Some(uid), Some(acc)) = (
                    detail.summary.remote_uid,
                    guard.get_account(&detail.summary.account_id)?,
                ) {
                    if let Some(mb) = guard
                        .list_mailboxes()?
                        .into_iter()
                        .find(|m| m.id == detail.summary.mailbox_id)
                    {
                        let cfg = config.clone();
                        let log = logger.clone();
                        thread::spawn(move || {
                            mail::update_remote_flag(
                                &cfg.data_dir,
                                &acc,
                                &mb.remote_name,
                                uid,
                                "\\Flagged",
                                is_flagged,
                                cfg.timeout_secs,
                                &log,
                            );
                        });
                    }
                }
            }
            Ok(Value::Null)
        }
        "move_message" => {
            let id = required_str(&payload, "id")?;
            let target_role = required_str(&payload, "target_role")?;
            guard.move_to_role(&id, &target_role)?;
            Ok(Value::Null)
        }
        "delete_account" => {
            let account_id = required_str(&payload, "account_id")?;
            if let Some(acc) = guard.get_account(&account_id)? {
                let _ = secrets::delete_password(&config.data_dir, &acc.email);
            }
            guard.delete_account(&account_id)?;
            Ok(Value::Null)
        }
        "clear_demo" => {
            guard.clear_demo_accounts()?;
            Ok(Value::Null)
        }
        _ => Err(format!("Unknown action: {action}")),
    }
}

fn dispatch_blocking(
    action: &str,
    payload: Value,
    config: &AppConfig,
    logger: &AppLogger,
    store: &Arc<Mutex<MailStore>>,
    proxy: &EventLoopProxy<UserEvent>,
    sync_coord: &Arc<SyncCoordinator>,
) -> Result<Value, String> {
    match action {
        "test_account" => {
            let host = required_str(&payload, "imap_host")?;
            let port = payload
                .get("imap_port")
                .and_then(Value::as_u64)
                .unwrap_or(993) as u16;
            let tls = payload
                .get("imap_tls")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let username = required_str(&payload, "username")?;
            let password = required_str(&payload, "password")?;
            let msg = mail::test_imap_connection(
                &host,
                port,
                tls,
                &username,
                &password,
                config.timeout_secs,
                logger,
            )?;
            Ok(Value::String(msg))
        }
        "save_account" => {
            let email = required_str(&payload, "email")?;
            let password = required_str(&payload, "password")?;
            let imap_host = required_str(&payload, "imap_host")?;
            let smtp_host = required_str(&payload, "smtp_host")?;
            let label = payload
                .get("label")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&email)
                .to_string();
            let display_name = payload
                .get("display_name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&label)
                .to_string();
            let username = payload
                .get("username")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&email)
                .to_string();
            let imap_port = payload
                .get("imap_port")
                .and_then(Value::as_u64)
                .unwrap_or(993) as u16;
            let imap_tls = payload
                .get("imap_tls")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let smtp_port = payload
                .get("smtp_port")
                .and_then(Value::as_u64)
                .unwrap_or(587) as u16;
            let smtp_tls = payload
                .get("smtp_tls")
                .and_then(Value::as_str)
                .unwrap_or("starttls")
                .to_string();

            let backend = secrets::store_password(&config.data_dir, &email, &password)?;
            let acc_id = Uuid::new_v4().to_string();
            let account = Account {
                id: acc_id.clone(),
                label,
                email,
                display_name,
                imap_host,
                imap_port,
                imap_tls,
                smtp_host,
                smtp_port,
                smtp_tls,
                username,
                is_demo: false,
                last_sync_at: None,
                last_error: None,
            };

            {
                let guard = store
                    .lock()
                    .map_err(|_| "Database lock poisoned".to_string())?;
                guard.upsert_account(&account)?;
                guard.ensure_mailbox(
                    &format!("{acc_id}-inbox"),
                    &acc_id,
                    "Inbox",
                    "INBOX",
                    "inbox",
                    10,
                )?;
            }

            // Trigger immediate coalesced sync in background.
            sync_coord.trigger(false, config, logger, store, proxy);

            Ok(json!({ "account_id": acc_id, "secret_backend": backend }))
        }
        "sync_all" => {
            sync_coord.trigger(false, config, logger, store, proxy);
            Ok(Value::Null)
        }
        "send_email" => {
            let account_id = required_str(&payload, "account_id")?;
            let to = required_str(&payload, "to")?;
            let cc = payload
                .get("cc")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let subject = payload
                .get("subject")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let body = payload
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let in_reply_to = payload
                .get("in_reply_to")
                .and_then(Value::as_str)
                .map(ToString::to_string);

            let account = {
                let guard = store
                    .lock()
                    .map_err(|_| "Database lock poisoned".to_string())?;
                guard
                    .get_account(&account_id)?
                    .ok_or_else(|| "Selected account not found".to_string())?
            };
            let id = mail::send_email(
                store,
                &config.data_dir,
                &account,
                &ComposePayload {
                    account_id,
                    to,
                    cc,
                    subject,
                    body,
                    in_reply_to,
                },
                config.timeout_secs,
                logger,
            )?;
            Ok(json!({ "message_id": id }))
        }
        _ => Err(format!("Unsupported async action: {action}")),
    }
}

fn sync_all_accounts(
    config: &AppConfig,
    logger: &AppLogger,
    store: &Arc<Mutex<MailStore>>,
    proxy: Option<&EventLoopProxy<UserEvent>>,
) {
    let accounts = {
        let Ok(guard) = store.lock() else { return };
        guard.list_accounts().unwrap_or_default()
    };

    let mut total_msgs = 0usize;
    let mut errors = Vec::new();
    for acc in accounts {
        match mail::sync_account(
            store,
            &config.data_dir,
            &acc,
            config.sync_limit,
            config.timeout_secs,
            logger,
        ) {
            Ok(sum) => total_msgs += sum.messages_synced,
            Err(e) => errors.push(format!("{}: {e}", acc.label)),
        }
    }

    if let Some(px) = proxy {
        let ev = if errors.is_empty() {
            json!({
                "type": "sync_complete",
                "summary": format!("Synced {total_msgs} messages")
            })
        } else {
            json!({
                "type": "sync_error",
                "error": errors.join(" | ")
            })
        };
        let _ = px.send_event(UserEvent::EvalJs(format!("window.__mymailEvent({ev});")));
    }
}

fn spawn_auto_sync(
    config: AppConfig,
    logger: AppLogger,
    store: Arc<Mutex<MailStore>>,
    proxy: EventLoopProxy<UserEvent>,
    sync_coord: Arc<SyncCoordinator>,
) {
    let interval = Duration::from_secs(u64::from(config.auto_sync_minutes) * 60);
    thread::spawn(move || loop {
        thread::sleep(interval);
        sync_coord.trigger(true, &config, &logger, &store, &proxy);
    });
}

fn send_ipc_reply(proxy: &EventLoopProxy<UserEvent>, id: u64, result: Result<Value, String>) {
    let reply = match result {
        Ok(data) => RpcReply {
            id,
            ok: true,
            data: Some(data),
            error: None,
        },
        Err(err) => RpcReply {
            id,
            ok: false,
            data: None,
            error: Some(err),
        },
    };
    if let Ok(json_str) = serde_json::to_string(&reply) {
        let _ = proxy.send_event(UserEvent::EvalJs(format!(
            "window.__mymailIpcReply({json_str});"
        )));
    }
}

fn required_str(val: &Value, key: &str) -> Result<String, String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| format!("Missing required field '{key}'"))
}
