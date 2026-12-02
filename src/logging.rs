//! `log.txt`, console mirroring, and crash reports.
//!
//! * Every message is written to `log.txt` next to the game with a timestamp.
//!   The previous two runs are kept as `log.1.txt` and `log.2.txt`.
//! * Warnings and errors are also queued for the in-game console (F2).
//! * A panic writes `crash-<time>.txt` with the message, location and a backtrace.

use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

pub(crate) struct Logger {
    pub(crate) file: Option<File>,
    /// Warnings and errors waiting to be shown in the in-game console.
    pending: VecDeque<(Level, String)>,
}

impl Logger {
    pub(crate) fn new() -> Logger {
        Logger { file: None, pending: VecDeque::new() }
    }

    pub(crate) fn record(&mut self, level: Level, msg: &str) {
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{}", format_line(level, msg));
            let _ = f.flush();
        }
        if level != Level::Info {
            if self.pending.len() >= MAX_PENDING {
                self.pending.pop_front();
            }
            self.pending.push_back((level, msg.to_string()));
        }
    }

    pub(crate) fn drain(&mut self) -> Vec<(Level, String)> {
        self.pending.drain(..).collect()
    }
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();
static BASE: OnceLock<PathBuf> = OnceLock::new();
const MAX_PENDING: usize = 200;

fn logger() -> &'static Mutex<Logger> {
    LOGGER.get_or_init(|| Mutex::new(Logger::new()))
}

fn timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

/// `2026-11-27 21:03:54.577 [WARN] message`
fn format_line(level: Level, msg: &str) -> String {
    format!("{} [{}] {}", timestamp(), level.tag(), msg)
}

/// Keep the last three runs: log.txt, log.1.txt, log.2.txt
pub(crate) fn rotate_logs(base: &Path) {
    let _ = fs::remove_file(base.join("log.2.txt"));
    let _ = fs::rename(base.join("log.1.txt"), base.join("log.2.txt"));
    let _ = fs::rename(base.join("log.txt"), base.join("log.1.txt"));
}

/// Start logging into `<base>/log.txt` and install the crash reporter.
pub fn init(base: &Path) {
    let _ = BASE.set(base.to_path_buf());
    rotate_logs(base);
    let file = File::create(base.join("log.txt")).ok();
    if let Ok(mut l) = logger().lock() {
        l.file = file;
    }
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let report = format!(
            "Phaneuron {} crashed\ntime: {}\nsystem: {} {}\n\n{info}\n\nbacktrace:\n{backtrace}\n",
            env!("CARGO_PKG_VERSION"),
            timestamp(),
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        eprintln!("{report}");
        if let Some(base) = BASE.get() {
            let name = format!("crash-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            let _ = fs::write(base.join(name), &report);
        }
        // try_lock: the panic may have happened while the logger was locked
        if let Ok(mut l) = logger().try_lock() {
            if let Some(f) = l.file.as_mut() {
                let _ = writeln!(f, "{} [ERROR] {}", timestamp(), report.replace('\n', "\n    "));
                let _ = f.flush();
            }
        }
    }));
}

pub fn log(level: Level, msg: &str) {
    if level != Level::Info || cfg!(debug_assertions) {
        eprintln!("[{}] {}", level.tag(), msg);
    }
    if let Ok(mut l) = logger().lock() {
        l.record(level, msg);
    }
}

/// Warnings and errors logged since the last call, oldest first.
pub fn drain_console_lines() -> Vec<(Level, String)> {
    match logger().lock() {
        Ok(mut l) => l.drain(),
        Err(_) => Vec::new(),
    }
}

macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Info, &format!($($arg)*)) };
}
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Warn, &format!($($arg)*)) };
}
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Error, &format!($($arg)*)) };
}
