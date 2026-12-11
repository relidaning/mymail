use mymail::config::AppConfig;
use mymail::db::MailStore;
use mymail::logging::{AppLogger, LogLevel, Outcome};
use mymail::{mail, metrics, notify, ui};
use std::env;
use std::process;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

fn main() {
    if let Err(err) = run() {
        eprintln!("mymail error: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let config = AppConfig::load()?;
    let logger = AppLogger::new(&config.log_dir, &config.log_level);

    match args.first().map(String::as_str) {
        None | Some("open") => {
            let start = Instant::now();
            ui::run_gui(config, logger.clone(), start).inspect_err(|error| {
                let _ = logger.record_operation(
                    "app_start",
                    Outcome::Err,
                    start.elapsed().as_millis() as u64,
                    None,
                    Some("gui"),
                    Some(error),
                );
            })
        }
        Some("metrics") => run_metrics_cli(&config, &logger, &args[1..]),
        Some("config") => run_config_cli(&config, &args[1..]),
        Some("sync") => run_sync_cli(&config, &logger),
        Some("daemon") => run_daemon_cli(&config, &logger, &args[1..]),
        Some("-h" | "--help" | "help") => {
            print_help();
            Ok(())
        }
        Some(other) => Err(format!("Unknown subcommand '{other}'. Run 'mymail --help'.")),
    }
}

fn run_metrics_cli(config: &AppConfig, logger: &AppLogger, args: &[String]) -> Result<(), String> {
    let start = Instant::now();
    let mut days = config.default_window_days;
    let mut bucket = config.bucket_minutes;
    let mut op_filter: Option<String> = None;
    let mut json_out = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json_out = true,
            "--days" => {
                i += 1;
                let v = args.get(i).ok_or("--days requires an integer")?;
                days = v.parse().map_err(|_| "--days must be an integer")?;
            }
            "--bucket" => {
                i += 1;
                let v = args.get(i).ok_or("--bucket requires 5, 15, 60, or 1440")?;
                bucket = v.parse().map_err(|_| "--bucket must be an integer")?;
            }
            "--op" => {
                i += 1;
                let v = args.get(i).ok_or("--op requires an operation name")?;
                op_filter = Some(v.clone());
            }
            unknown => return Err(format!("Unknown metrics flag '{unknown}'")),
        }
        i += 1;
    }

    let report = metrics::compute_metrics(
        &config.log_dir,
        logger.now(),
        days,
        bucket,
        config.max_files_scanned,
        op_filter.as_deref(),
    )?;

    let _ = logger.record_operation(
        "metrics_cli",
        Outcome::Ok,
        start.elapsed().as_millis() as u64,
        Some(report.files_scanned as u64),
        None,
        None,
    );

    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", metrics::format_terminal_report(&report));
    }
    Ok(())
}

fn run_config_cli(config: &AppConfig, args: &[String]) -> Result<(), String> {
    let json_out = args.iter().any(|a| a == "--json");
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(config).map_err(|e| e.to_string())?
        );
    } else {
        println!("app_root: {}", config.app_root.display());
        println!("config_source: {}", config.config_source);
        println!("data_dir: {}", config.data_dir.display());
        println!("db_path: {}", config.db_path.display());
        println!("log_dir: {}", config.log_dir.display());
        println!("theme: {}", config.theme);
        println!("demo_mode: {}", config.demo_mode);
    }
    Ok(())
}

fn run_sync_cli(config: &AppConfig, logger: &AppLogger) -> Result<(), String> {
    let store = MailStore::open(&config.db_path)?;
    let accounts = store.list_accounts()?;
    if accounts.is_empty() {
        println!("No accounts configured.");
        return Ok(());
    }
    let store = Mutex::new(store);
    for acc in accounts {
        if acc.is_demo {
            continue;
        }
        let sum = mail::sync_account(
            &store,
            &config.data_dir,
            &acc,
            config.sync_limit,
            config.timeout_secs,
            logger,
        )?;
        println!(
            "Synced {} ({}): {} folders, {} messages in {}ms",
            acc.label, acc.email, sum.mailboxes_synced, sum.messages_synced, sum.duration_ms
        );
    }
    Ok(())
}

fn run_daemon_cli(config: &AppConfig, logger: &AppLogger, args: &[String]) -> Result<(), String> {
    let run_once = args.iter().any(|a| a == "--once");
    if let Some(unknown) = args.iter().find(|a| a.as_str() != "--once") {
        return Err(format!("Unknown daemon flag '{unknown}'"));
    }

    let store = Mutex::new(MailStore::open(&config.db_path)?);
    let interval_mins = if config.auto_sync_minutes > 0 {
        config.auto_sync_minutes
    } else {
        5
    };
    let interval = Duration::from_secs(u64::from(interval_mins) * 60);

    let _ = logger.record_operation(
        "daemon_start",
        Outcome::Ok,
        0,
        Some(u64::from(interval_mins)),
        Some(if run_once { "once" } else { "loop" }),
        None,
    );

    loop {
        let accounts = {
            let guard = store
                .lock()
                .map_err(|_| "Database lock poisoned".to_string())?;
            guard.list_accounts()?
        };

        let mut notices = Vec::new();
        for acc in accounts {
            if acc.is_demo {
                continue;
            }
            match mail::sync_account(
                &store,
                &config.data_dir,
                &acc,
                config.sync_limit,
                config.timeout_secs,
                logger,
            ) {
                Ok(sum) => notices.extend(sum.new_inbox_messages),
                Err(err) => {
                    let _ = logger.record_diagnostic(
                        LogLevel::Warn,
                        "daemon_sync",
                        &format!("Account {} sync failed: {err}", acc.email),
                    );
                }
            }
        }

        if !notices.is_empty() {
            notify::send_new_mail_notifications(&notices, logger);
        }

        if run_once {
            break;
        }
        thread::sleep(interval);
    }

    Ok(())
}

fn print_help() {
    println!(
        "MyMail — iOS-style Rust Mail Manager for Omarchy\n\n\
         USAGE:\n\
           mymail [open]                Launch the desktop mail client\n\
           mymail daemon [--once]       Run background IMAP sync and new-mail notifications\n\
           mymail metrics [FLAGS]       Show daily log metrics (--days N, --bucket M, --op NAME, --json)\n\
           mymail sync                  Sync all configured IMAP accounts from CLI\n\
           mymail config [--json]       Print resolved configuration paths and settings"
    );
}
