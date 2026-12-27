//! Comandi in più del launcher: timer e sveglie, conversioni di unità, hash,
//! UUID, password, JSON, date, processi, file e appunti. La logica è pura e
//! testabile senza sistema; le notifiche e i lavori lunghi stanno fuori.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};
use serde_json::{json, Value};

use crate::launcher::Platform;

// ---------------------------------------------------------------- timer e sveglie

pub const REMINDERS_FILE: &str = "reminders.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReminderKind {
    Timer,
    Alarm,
}

impl ReminderKind {
    pub fn key(self) -> &'static str {
        match self {
            ReminderKind::Timer => "timer",
            ReminderKind::Alarm => "alarm",
        }
    }

    pub fn from_key(value: &str) -> Self {
        match value {
            "alarm" => ReminderKind::Alarm,
            _ => ReminderKind::Timer,
        }
    }
}

/// Un timer o una sveglia salvati in `reminders.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub id: String,
    pub kind: ReminderKind,
    pub label: String,
    /// Scadenza in secondi Unix.
    pub due: i64,
}

impl Reminder {
    pub fn title(&self) -> String {
        self.label.clone()
    }

    /// Ora locale di scadenza, `HH:MM`.
    pub fn due_time(&self) -> String {
        match Local.timestamp_opt(self.due, 0) {
            chrono::LocalResult::Single(time) => time.format("%H:%M").to_string(),
            _ => "--:--".to_owned(),
        }
    }

    pub fn remaining(&self, now: i64) -> String {
        let seconds = self.due.saturating_sub(now).max(0) as u64;
        format!("tra {}", duration_label(seconds))
    }
}

/// Cosa scrivere per creare un timer o una sveglia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderSpec {
    pub kind: ReminderKind,
    pub label: String,
    /// Durata in secondi (timer).
    pub duration: Option<u64>,
    /// Ora locale (sveglia).
    pub time: Option<(u32, u32)>,
}

impl ReminderSpec {
    /// Secondi alla scadenza, calcolati adesso (la sveglia sceglie oggi o domani).
    pub fn seconds_from(&self, now_hour: u32, now_min: u32, now_sec: u32) -> u64 {
        match self.kind {
            ReminderKind::Timer => self.duration.unwrap_or(60).max(1),
            ReminderKind::Alarm => {
                let (hour, minute) = self.time.unwrap_or((7, 0));
                seconds_until_alarm(hour, minute, now_hour, now_min, now_sec)
            }
        }
    }
}

/// Secondi che mancano a `hour:minute`: oggi se è ancora futuro, altrimenti domani.
pub fn seconds_until_alarm(
    hour: u32,
    minute: u32,
    now_hour: u32,
    now_min: u32,
    now_sec: u32,
) -> u64 {
    let now = (now_hour as u64) * 3600 + (now_min as u64) * 60 + now_sec as u64;
    let mut target = (hour as u64) * 3600 + (minute as u64) * 60;
    if target <= now {
        target += 86_400;
    }
    (target - now).max(1)
}

/// Testo leggibile di una durata: «5 min», «1 h 30 min», «90 s».
pub fn duration_label(seconds: u64) -> String {
    let seconds = seconds.max(1);
    if seconds < 60 {
        return format!("{seconds} s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        let rest = seconds % 60;
        if rest == 0 {
            format!("{minutes} min")
        } else {
            format!("{minutes} min {rest} s")
        }
    } else {
        let hours = minutes / 60;
        let rest = minutes % 60;
        if rest == 0 {
            format!("{hours} h")
        } else {
            format!("{hours} h {rest} min")
        }
    }
}

fn parse_duration(text: &str) -> Option<u64> {
    let lower = text.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    // Solo numeri separati da spazi: «1 h 30 min» → somma.
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let mut total: u64 = 0;
    let mut index = 0usize;
    while index < tokens.len() {
        let token = tokens[index];
        let (number_text, unit_from_token): (String, Option<String>) = {
            let split = token
                .char_indices()
                .find(|(_, ch)| !ch.is_ascii_digit() && *ch != '.')
                .map(|(position, _)| position)
                .unwrap_or(token.len());
            let number = &token[..split];
            let rest = token[split..].trim();
            if number.is_empty() {
                return None;
            }
            (
                number.to_owned(),
                if rest.is_empty() {
                    None
                } else {
                    Some(rest.to_owned())
                },
            )
        };
        let value: u64 = number_text.parse().ok()?;
        let unit = match unit_from_token {
            Some(unit) => Some(unit),
            None => {
                if index + 1 < tokens.len() && tokens[index + 1].chars().all(|ch| ch.is_alphabetic()) {
                    index += 1;
                    Some(tokens[index].to_owned())
                } else {
                    None
                }
            }
        };
        let multiplier = match unit.as_deref() {
            Some("s" | "sec" | "secs" | "secondo" | "secondi") => 1,
            Some("m" | "min" | "mins" | "minuto" | "minuti") => 60,
            Some("h" | "ora" | "ore" | "hour" | "hours") => 3600,
            Some(_) => return None,
            // «timer 5»: senza unità sono minuti.
            None => 60,
        };
        total = total.saturating_add(value.saturating_mul(multiplier));
        index += 1;
    }
    if total == 0 || total > 86_400 {
        return None;
    }
    Some(total)
}

fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let clean = text.trim().replace('.', ":");
    let (hour_text, minute_text) = clean.split_once(':')?;
    let hour: u32 = hour_text.trim().parse().ok()?;
    let minute: u32 = minute_text.trim().parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some((hour, minute))
}

/// Riconosce «timer 5 min», «t 5m», «sveglia 7:30», «allarme 07:15».
pub fn parse_reminder(query: &str) -> Option<ReminderSpec> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for prefix in ["timer ", "t "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let duration = parse_duration(rest)?;
            return Some(ReminderSpec {
                kind: ReminderKind::Timer,
                label: format!("Timer {}", duration_label(duration)),
                duration: Some(duration),
                time: None,
            });
        }
    }
    for prefix in ["sveglia ", "allarme ", "alarm ", "a "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let (hour, minute) = parse_clock(rest)?;
            return Some(ReminderSpec {
                kind: ReminderKind::Alarm,
                label: format!("Sveglia {hour:02}:{minute:02}"),
                duration: None,
                time: Some((hour, minute)),
            });
        }
    }
    None
}

pub fn reminders_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name(REMINDERS_FILE)
}

pub fn load_reminders(config_path: &Path) -> Vec<Reminder> {
    std::fs::read_to_string(reminders_path(config_path))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(Reminder {
                        id: item.get("id")?.as_str()?.to_owned(),
                        kind: ReminderKind::from_key(item.get("kind").and_then(Value::as_str)?),
                        label: item.get("label")?.as_str()?.to_owned(),
                        due: item.get("due")?.as_i64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_reminders(config_path: &Path, reminders: &[Reminder]) {
    let path = reminders_path(config_path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let array: Vec<Value> = reminders
        .iter()
        .map(|reminder| {
            json!({
                "id": reminder.id,
                "kind": reminder.kind.key(),
                "label": reminder.label,
                "due": reminder.due,
            })
        })
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&Value::Array(array)) {
        let _ = std::fs::write(path, text);
    }
}

/// Id univoco per un promemoria con la stessa scadenza.
fn next_reminder_id(due: i64, reminders: &[Reminder]) -> String {
    let mut suffix = reminders.len() + 1;
    loop {
        let candidate = format!("{due}-{suffix}");
        if !reminders.iter().any(|reminder| reminder.id == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Aggiunge un timer o una sveglia e lo salva. `now` è l'ora locale attuale.
pub fn add_reminder(config_path: &Path, spec: &ReminderSpec, now_minute_of_day: u32) -> Reminder {
    let now_hour = now_minute_of_day / 60;
    let now_min = now_minute_of_day % 60;
    let now_time = Local::now();
    let seconds = spec.seconds_from(now_hour, now_min, now_time.second());
    let due = now_time.timestamp() + seconds as i64;
    let mut reminders = load_reminders(config_path);
    let id = next_reminder_id(due, &reminders);
    let reminder = Reminder {
        id,
        kind: spec.kind,
        label: spec.label.clone(),
        due,
    };
    reminders.push(reminder.clone());
    save_reminders(config_path, &reminders);
    reminder
}

pub fn cancel_reminder(config_path: &Path, id: &str) -> bool {
    let mut reminders = load_reminders(config_path);
    let before = reminders.len();
    reminders.retain(|reminder| reminder.id != id);
    if reminders.len() == before {
        return false;
    }
    save_reminders(config_path, &reminders);
    true
}

pub fn reminders_lock_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("reminders.lock")
}

/// Toglie e restituisce i promemoria scaduti entro `now` (secondi Unix).
///
/// Il file viene letto e riscritto con un lucchetto su `reminders.lock`: un
/// solo controllo alla volta, anche fra processi diversi. La scrittura di
/// `reminders.json` (senza gli scaduti) arriva prima del valore di ritorno,
/// quindi l'avviso si mostra solo dopo che il timer è già stato segnato come
/// avvisato: un secondo controllo non lo trova più.
pub fn take_due_reminders(config_path: &Path, now: i64) -> Vec<Reminder> {
    let lock_path = reminders_lock_path(config_path);
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _guard = match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
    {
        Ok(file) => match file.try_lock() {
            Ok(()) => Some(file),
            // Un altro controllo è già al lavoro: si riprova al giro dopo.
            Err(_) => return Vec::new(),
        },
        // Senza lucchetto si controlla lo stesso: meglio un avviso che nessuno.
        Err(_) => None,
    };
    let reminders = load_reminders(config_path);
    if reminders.is_empty() {
        return Vec::new();
    }
    let (due, pending): (Vec<Reminder>, Vec<Reminder>) =
        reminders.into_iter().partition(|reminder| reminder.due <= now);
    if !due.is_empty() {
        save_reminders(config_path, &pending);
    }
    // Qui `_guard` viene lasciato e il lucchetto si libera, con il file già
    // scritto.
    due
}

/// Controlla i promemoria scaduti e manda l'avviso di sistema.
pub fn check_reminders(config_path: &Path) {
    let due = take_due_reminders(config_path, Local::now().timestamp());
    for reminder in due {
        let title = if reminder.kind == ReminderKind::Alarm {
            "NOKK · Sveglia"
        } else {
            "NOKK · Timer"
        };
        notify(title, &format!("{} scaduto.", reminder.label));
    }
}

/// Avvia il controllo periodico dei promemoria in un thread del processo.
///
/// Il thread non dipende dalla finestra né dai fotogrammi dell'interfaccia:
/// continua a girare con la barra nascosta o fuori schermo. Il primo giro è
/// subito, così i timer scaduti mentre il programma era chiuso avvisano una
/// volta all'avvio. Il file viene aggiornato prima dell'avviso (vedi
/// `take_due_reminders`), quindi ogni timer avvisa una sola volta.
pub fn spawn_reminder_watch(config_path: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("nokk-reminders".to_owned())
        .spawn(move || loop {
            check_reminders(&config_path);
            std::thread::sleep(Duration::from_millis(500));
        });
}

fn escape_single(text: &str) -> String {
    text.replace('\'', "''")
}

/// Avviso di sistema: fumetto nella tray su Windows, `notify-send` su Linux.
pub fn notify(title: &str, body: &str) {
    let platform = crate::launcher::current_platform();
    let argv: Vec<String> = match platform {
        Platform::Windows => {
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $n = New-Object System.Windows.Forms.NotifyIcon; $n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true; $n.ShowBalloonTip(10000, '{}', '{}', [System.Windows.Forms.ToolTipIcon]::Info); Start-Sleep -Seconds 10; $n.Dispose()",
                escape_single(title),
                escape_single(body)
            );
            static NOTIFY_COUNTER: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let serial = NOTIFY_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "nokk-notify-{}-{serial}.ps1",
                std::process::id()
            ));
            let mut content = String::from("\u{feff}");
            content.push_str(&script);
            let _ = std::fs::write(&path, content);
            vec![
                "powershell".to_owned(),
                "-NoProfile".to_owned(),
                "-ExecutionPolicy".to_owned(),
                "Bypass".to_owned(),
                "-File".to_owned(),
                path.to_string_lossy().to_string(),
            ]
        }
        Platform::Linux => vec![
            "notify-send".to_owned(),
            title.to_owned(),
            body.to_owned(),
        ],
        Platform::Mac => vec![
            "osascript".to_owned(),
            "-e".to_owned(),
            format!(
                "display notification \"{}\" with title \"{}\"",
                body.replace('"', "'"),
                title.replace('"', "'")
            ),
        ],
    };
    let _ = crate::launcher::spawn_detached(&argv);
}

// ---------------------------------------------------------------- conversioni

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Length,
    Mass,
    Temperature,
    Speed,
    Data,
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitDef {
    pub kind: UnitKind,
    /// Valore dell'unità nella misura base (metri, kg, m/s, byte, secondi).
    pub factor: f64,
    /// Nome mostrato nel risultato.
    pub name: &'static str,
}

const UNITS: &[(&str, UnitDef)] = &[
    // Lunghezze (base: metro).
    ("m", UnitDef { kind: UnitKind::Length, factor: 1.0, name: "m" }),
    ("metro", UnitDef { kind: UnitKind::Length, factor: 1.0, name: "m" }),
    ("metri", UnitDef { kind: UnitKind::Length, factor: 1.0, name: "m" }),
    ("km", UnitDef { kind: UnitKind::Length, factor: 1000.0, name: "km" }),
    ("chilometro", UnitDef { kind: UnitKind::Length, factor: 1000.0, name: "km" }),
    ("chilometri", UnitDef { kind: UnitKind::Length, factor: 1000.0, name: "km" }),
    ("cm", UnitDef { kind: UnitKind::Length, factor: 0.01, name: "cm" }),
    ("mm", UnitDef { kind: UnitKind::Length, factor: 0.001, name: "mm" }),
    ("mi", UnitDef { kind: UnitKind::Length, factor: 1609.344, name: "miglia" }),
    ("miglio", UnitDef { kind: UnitKind::Length, factor: 1609.344, name: "miglia" }),
    ("miglia", UnitDef { kind: UnitKind::Length, factor: 1609.344, name: "miglia" }),
    ("ft", UnitDef { kind: UnitKind::Length, factor: 0.3048, name: "piedi" }),
    ("piede", UnitDef { kind: UnitKind::Length, factor: 0.3048, name: "piedi" }),
    ("piedi", UnitDef { kind: UnitKind::Length, factor: 0.3048, name: "piedi" }),
    ("in", UnitDef { kind: UnitKind::Length, factor: 0.0254, name: "pollici" }),
    ("pollice", UnitDef { kind: UnitKind::Length, factor: 0.0254, name: "pollici" }),
    ("pollici", UnitDef { kind: UnitKind::Length, factor: 0.0254, name: "pollici" }),
    ("yd", UnitDef { kind: UnitKind::Length, factor: 0.9144, name: "iarde" }),
    ("iarda", UnitDef { kind: UnitKind::Length, factor: 0.9144, name: "iarde" }),
    ("iarde", UnitDef { kind: UnitKind::Length, factor: 0.9144, name: "iarde" }),
    // Pesi (base: kg).
    ("kg", UnitDef { kind: UnitKind::Mass, factor: 1.0, name: "kg" }),
    ("chilo", UnitDef { kind: UnitKind::Mass, factor: 1.0, name: "kg" }),
    ("chilogrammi", UnitDef { kind: UnitKind::Mass, factor: 1.0, name: "kg" }),
    ("g", UnitDef { kind: UnitKind::Mass, factor: 0.001, name: "g" }),
    ("grammi", UnitDef { kind: UnitKind::Mass, factor: 0.001, name: "g" }),
    ("mg", UnitDef { kind: UnitKind::Mass, factor: 0.000001, name: "mg" }),
    ("t", UnitDef { kind: UnitKind::Mass, factor: 1000.0, name: "tonnellate" }),
    ("tonnellate", UnitDef { kind: UnitKind::Mass, factor: 1000.0, name: "tonnellate" }),
    ("lb", UnitDef { kind: UnitKind::Mass, factor: 0.45359237, name: "libbre" }),
    ("libbre", UnitDef { kind: UnitKind::Mass, factor: 0.45359237, name: "libbre" }),
    ("libbra", UnitDef { kind: UnitKind::Mass, factor: 0.45359237, name: "libbre" }),
    ("oz", UnitDef { kind: UnitKind::Mass, factor: 0.028349523125, name: "once" }),
    ("once", UnitDef { kind: UnitKind::Mass, factor: 0.028349523125, name: "once" }),
    // Temperature (convertite a parte).
    ("c", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("celsius", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("gradi", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("grado", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("gradi celsius", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("grado celsius", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("gradi fahrenheit", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°F" }),
    ("gradi kelvin", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "K" }),
    ("°c", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°C" }),
    ("f", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°F" }),
    ("fahrenheit", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°F" }),
    ("°f", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "°F" }),
    ("k", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "K" }),
    ("kelvin", UnitDef { kind: UnitKind::Temperature, factor: 1.0, name: "K" }),
    // Velocità (base: m/s).
    ("m/s", UnitDef { kind: UnitKind::Speed, factor: 1.0, name: "m/s" }),
    ("km/h", UnitDef { kind: UnitKind::Speed, factor: 0.2777777777777778, name: "km/h" }),
    ("kmh", UnitDef { kind: UnitKind::Speed, factor: 0.2777777777777778, name: "km/h" }),
    ("kph", UnitDef { kind: UnitKind::Speed, factor: 0.2777777777777778, name: "km/h" }),
    ("mph", UnitDef { kind: UnitKind::Speed, factor: 0.44704, name: "mph" }),
    ("nodi", UnitDef { kind: UnitKind::Speed, factor: 0.5144444444444445, name: "nodi" }),
    ("nodo", UnitDef { kind: UnitKind::Speed, factor: 0.5144444444444445, name: "nodi" }),
    ("kn", UnitDef { kind: UnitKind::Speed, factor: 0.5144444444444445, name: "nodi" }),
    // Dati (base: byte, 1 KB = 1024 byte).
    ("b", UnitDef { kind: UnitKind::Data, factor: 1.0, name: "byte" }),
    ("byte", UnitDef { kind: UnitKind::Data, factor: 1.0, name: "byte" }),
    ("kb", UnitDef { kind: UnitKind::Data, factor: 1024.0, name: "KB" }),
    ("mb", UnitDef { kind: UnitKind::Data, factor: 1_048_576.0, name: "MB" }),
    ("gb", UnitDef { kind: UnitKind::Data, factor: 1_073_741_824.0, name: "GB" }),
    ("tb", UnitDef { kind: UnitKind::Data, factor: 1_099_511_627_776.0, name: "TB" }),
    // Tempo (base: secondo).
    ("ms", UnitDef { kind: UnitKind::Time, factor: 0.001, name: "ms" }),
    ("s", UnitDef { kind: UnitKind::Time, factor: 1.0, name: "s" }),
    ("sec", UnitDef { kind: UnitKind::Time, factor: 1.0, name: "s" }),
    ("secondi", UnitDef { kind: UnitKind::Time, factor: 1.0, name: "s" }),
    ("min", UnitDef { kind: UnitKind::Time, factor: 60.0, name: "min" }),
    ("minuti", UnitDef { kind: UnitKind::Time, factor: 60.0, name: "min" }),
    ("h", UnitDef { kind: UnitKind::Time, factor: 3600.0, name: "ore" }),
    ("ore", UnitDef { kind: UnitKind::Time, factor: 3600.0, name: "ore" }),
    ("ora", UnitDef { kind: UnitKind::Time, factor: 3600.0, name: "ore" }),
    ("giorni", UnitDef { kind: UnitKind::Time, factor: 86_400.0, name: "giorni" }),
    ("giorno", UnitDef { kind: UnitKind::Time, factor: 86_400.0, name: "giorni" }),
];

pub fn parse_unit(token: &str) -> Option<UnitDef> {
    let key = token.trim().to_lowercase();
    UNITS
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, unit)| *unit)
}

fn temperature_from_celsius(value: f64, unit: UnitDef) -> f64 {
    match unit.name {
        "°F" => value * 9.0 / 5.0 + 32.0,
        "K" => value + 273.15,
        _ => value,
    }
}

fn to_celsius(value: f64, unit: UnitDef) -> f64 {
    match unit.name {
        "°F" => (value - 32.0) * 5.0 / 9.0,
        "K" => value - 273.15,
        _ => value,
    }
}

fn trim_number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    if (rounded - rounded.round()).abs() < 1e-9 && rounded.abs() < 1e15 {
        format!("{}", rounded.round() as i64)
    } else {
        let mut text = format!("{rounded:.4}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conversion {
    pub text: String,
}

fn split_amount(token: &str) -> Option<(f64, String)> {
    let text = token.trim().replace(',', ".");
    // Il numero finisce al primo carattere che non può farne parte: così
    // «10 °C» dà 10 e «°c», non «10 °» e «c».
    let split = text
        .char_indices()
        .find(|(index, ch)| {
            !(ch.is_ascii_digit()
                || *ch == '.'
                || (*index == 0 && (*ch == '-' || *ch == '+')))
        })
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let number: f64 = text[..split].trim().parse().ok()?;
    if !number.is_finite() {
        return None;
    }
    Some((number, text[split..].trim().to_lowercase()))
}

/// Ultima occorrenza di un separatore, senza usare gli indici del testo
/// minuscolo (per alcuni caratteri Unicode la minuscola cambia di lunghezza).
fn find_last_separator(text: &str, separator: &str) -> Option<(usize, usize)> {
    if !separator.is_ascii() {
        return text.rfind(separator).map(|position| (position, separator.len()));
    }
    let bytes = text.as_bytes();
    let len = separator.len();
    if bytes.len() < len {
        return None;
    }
    (0..=bytes.len() - len)
        .rev()
        .find(|&start| {
            text.is_char_boundary(start)
                && bytes[start..start + len].eq_ignore_ascii_case(separator.as_bytes())
        })
        .map(|start| (start, len))
}

/// Riconosce «10 km in miglia», «72 f in c», «1 gb in mb», «u 10km mi».
/// Estrae un evento (titolo, data, ora opzionale) da un testo in italiano.
/// Restituisce `None` se non c'è una data riconoscibile.
pub fn parse_calendar_event(
    query: &str,
    now: chrono::DateTime<chrono::Local>,
) -> Option<(String, String, Option<String>)> {
    use chrono::Datelike;
    let raw = query.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_lowercase();
    let today = now.date_naive();

    // Data.
    let mut date: Option<chrono::NaiveDate> = None;
    // Parole chiave semplici.
    if lower.contains("dopodomani") {
        date = Some(today + chrono::Duration::days(2));
    } else if lower.contains("domani") {
        date = Some(today + chrono::Duration::days(1));
    } else if lower.contains("oggi") {
        date = Some(today);
    }
    // "tra X giorni"
    if date.is_none() {
        if let Some(rest) = lower.strip_prefix("tra ") {
            if let Some(num_str) = rest.split_whitespace().next() {
                if let Ok(days) = num_str.parse::<i64>() {
                    date = Some(today + chrono::Duration::days(days));
                }
            }
        }
    }
    // Giorni della settimana.
    if date.is_none() {
        let map = [
            ("lunedì", chrono::Weekday::Mon),
            ("lunedi", chrono::Weekday::Mon),
            ("martedì", chrono::Weekday::Tue),
            ("martedi", chrono::Weekday::Tue),
            ("mercoledì", chrono::Weekday::Wed),
            ("mercoledi", chrono::Weekday::Wed),
            ("giovedì", chrono::Weekday::Thu),
            ("giovedi", chrono::Weekday::Thu),
            ("venerdì", chrono::Weekday::Fri),
            ("venerdi", chrono::Weekday::Fri),
            ("sabato", chrono::Weekday::Sat),
            ("domenica", chrono::Weekday::Sun),
        ];
        for (name, wd) in map {
            if lower.contains(name) {
                // Cerca un giorno del mese associato ("venerdì 10").
                let day_number = raw
                    .split_whitespace()
                    .filter_map(|t| t.trim_matches(|c: char| !c.is_numeric()).parse::<u32>().ok())
                    .find(|n| (1..=31).contains(n));
                if let Some(day) = day_number {
                    let mut d = today;
                    while d <= today + chrono::Duration::days(62) {
                        if d.day() == day && d.weekday() == wd {
                            date = Some(d);
                            break;
                        }
                        d = d + chrono::Duration::days(1);
                    }
                    if date.is_none() {
                        // ripiega sul prossimo weekday
                        let mut d2 = today;
                        while d2.weekday() != wd && d2 <= today + chrono::Duration::days(14) {
                            d2 = d2 + chrono::Duration::days(1);
                        }
                        if d2.weekday() == wd {
                            date = Some(d2);
                        }
                    }
                } else {
                    let mut d = today;
                    while d.weekday() != wd && d <= today + chrono::Duration::days(14) {
                        d = d + chrono::Duration::days(1);
                    }
                    if d.weekday() == wd {
                        date = Some(d);
                    }
                }
                break;
            }
        }
    }
    // Data numerica gg/mm o gg-mm o gg.mm
    if date.is_none() {
        for token in raw.split_whitespace() {
            let token = token.trim_matches(|c: char| !c.is_alphanumeric());
            let parts: Vec<&str> = if token.contains('/') {
                token.split('/').collect()
            } else if token.contains('-') && token.chars().filter(|c| c.is_ascii_digit()).count() >= 3 {
                token.split('-').collect()
            } else if token.contains('.') {
                token.split('.').collect()
            } else {
                Vec::new()
            };
            if parts.len() == 2 {
                if let (Ok(day), Ok(month)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
                    if (1..=31).contains(&day) && (1..=12).contains(&month) {
                        let year = today.year();
                        if let Some(d) = chrono::NaiveDate::from_ymd_opt(year, month, day) {
                            date = Some(if d < today {
                                chrono::NaiveDate::from_ymd_opt(year + 1, month, day).unwrap_or(d)
                            } else {
                                d
                            });
                            break;
                        }
                    }
                }
            }
        }
    }
    // Giorno del mese con nome del giorno: "venerdì 10"
    if date.is_none() {
        // cerca un numero isolato dopo un giorno della settimana già gestito sopra (no-op)
    }

    let date = date?;

    // Ora.
    let mut time: Option<String> = None;
    // "alle 18", "alle 18:30", "ore 9"
    let lower_tokens: Vec<&str> = lower.split_whitespace().collect();
    for (i, token) in lower_tokens.iter().enumerate() {
        if (*token == "alle" || *token == "ore") && i + 1 < lower_tokens.len() {
            let next = lower_tokens[i + 1].trim_matches(|c: char| c == ',' || c == '.' || c == ';');
            if let Some(parsed) = parse_time_token(next) {
                time = Some(parsed);
                break;
            }
        }
    }
    // Token "HH:MM" autonomo.
    if time.is_none() {
        for token in &lower_tokens {
            let t = token.trim_matches(|c: char| c == ',' || c == '.' || c == ';');
            if let Some(parsed) = parse_time_token(t) {
                // evita di prendere numeri di data già usati
                time = Some(parsed);
                break;
            }
        }
    }

    // Titolo: rimuove parole di data e ora dal testo originale.
    let mut title_tokens: Vec<&str> = raw.split_whitespace().collect();
    // rimuovi token contenenti parole chiave data
    let date_words = [
        "oggi", "domani", "dopodomani", "lunedì", "lunedi", "martedì", "martedi", "mercoledì",
        "mercoledi", "giovedì", "giovedi", "venerdì", "venerdi", "sabato", "domenica",
    ];
    title_tokens.retain(|t| {
        let l = t.to_lowercase();
        if date_words.iter().any(|w| l.contains(w)) {
            return false;
        }
        if l == "alle" || l == "ore" || l == "tra" {
            return false;
        }
        if parse_time_token(&l).is_some() {
            return false;
        }
        // rimuovi numeri di data gg/mm
        if l.contains('/') || l.contains('-') {
            let parts: Vec<&str> = if l.contains('/') { l.split('/').collect() } else { l.split('-').collect() };
            if parts.len() == 2 && parts.iter().all(|p| p.chars().all(char::is_numeric)) {
                return false;
            }
        }
        true
    });
    let title = title_tokens.join(" ").trim().to_owned();
    let title = if title.is_empty() {
        "Nuovo evento".to_owned()
    } else {
        title
    };

    Some((title, date.format("%Y-%m-%d").to_string(), time))
}

fn parse_time_token(token: &str) -> Option<String> {
    let token = token.trim();
    if token.contains(':') {
        let parts: Vec<&str> = token.split(':').collect();
        if parts.len() == 2 {
            let h: u32 = parts[0].parse().ok()?;
            let m: u32 = parts[1].parse().ok()?;
            if h < 24 && m < 60 {
                return Some(format!("{:02}:{:02}", h, m));
            }
        }
        return None;
    }
    // numero semplice -> ora
    if token.chars().all(char::is_numeric) {
        let h: u32 = token.parse().ok()?;
        if h < 24 {
            return Some(format!("{:02}:00", h));
        }
    }
    None
}

pub fn parse_conversion(query: &str) -> Option<Conversion> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    let mut text = raw.to_owned();
    for prefix in ["converti ", "convert ", "conversione ", "u "] {
        if lower.starts_with(prefix) {
            text = raw[prefix.len()..].trim().to_owned();
            break;
        }
    }
    if text.is_empty() {
        return None;
    }
    let separator = [" in ", " to ", "->", "→", " a "]
        .iter()
        .filter_map(|sep| find_last_separator(&text, sep))
        .max_by_key(|(position, _)| *position);
    let (left, right) = match separator {
        Some((position, length)) => (
            text[..position].trim().to_owned(),
            text[position + length..].trim().to_owned(),
        ),
        None => {
            let tokens: Vec<&str> = text.split_whitespace().collect();
            match tokens.len() {
                2 => {
                    let (_, unit) = split_amount(tokens[0])?;
                    if unit.is_empty() {
                        return None;
                    }
                    (tokens[0].to_owned(), tokens[1].to_owned())
                }
                3 => (
                    format!("{} {}", tokens[0], tokens[1]),
                    tokens[2].to_owned(),
                ),
                _ => return None,
            }
        }
    };
    let (value, from_key) = split_amount(&left)?;
    let from_key = if from_key.is_empty() {
        return None;
    } else {
        from_key
    };
    let to_tokens: Vec<&str> = right.split_whitespace().collect();
    if to_tokens.is_empty() {
        return None;
    }
    let to_key = to_tokens[0].to_lowercase();
    let from = parse_unit(&from_key)?;
    let to = parse_unit(&to_key)?;
    if from.kind != to.kind {
        return None;
    }
    let result = if from.kind == UnitKind::Temperature {
        temperature_from_celsius(to_celsius(value, from), to)
    } else {
        value * from.factor / to.factor
    };
    if !result.is_finite() {
        return None;
    }
    let value_text = trim_number(value);
    Some(Conversion {
        text: format!(
            "{value_text} {} = {} {}",
            from.name,
            trim_number(result),
            to.name
        ),
    })
}

// ---------------------------------------------------------------- hash

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg {
    Md5,
    Sha1,
    Sha256,
}

impl HashAlg {
    pub fn label(self) -> &'static str {
        match self {
            HashAlg::Md5 => "MD5",
            HashAlg::Sha1 => "SHA-1",
            HashAlg::Sha256 => "SHA-256",
        }
    }
}

/// Accumula i byte in blocchi da 64 e aggiunge in fondo il padding con la
/// lunghezza in bit. Serve agli hash a pezzi: la memoria usata resta poca
/// anche per file da GB.
struct BlockBuffer {
    block: [u8; 64],
    len: usize,
}

impl BlockBuffer {
    fn new() -> Self {
        Self {
            block: [0u8; 64],
            len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8], mut process: impl FnMut(&[u8; 64])) {
        if self.len > 0 {
            let take = (64 - self.len).min(data.len());
            self.block[self.len..self.len + take].copy_from_slice(&data[..take]);
            self.len += take;
            data = &data[take..];
            if self.len == 64 {
                process(&self.block);
                self.len = 0;
            }
        }
        while data.len() >= 64 {
            let (chunk, rest) = data.split_at(64);
            let block: &[u8; 64] = chunk.try_into().expect("blocco da 64 byte");
            process(block);
            data = rest;
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.len = data.len();
        }
    }

    fn finish(mut self, total_bytes: u64, big_endian: bool, mut process: impl FnMut(&[u8; 64])) {
        let bit_len = total_bytes.wrapping_mul(8);
        self.block[self.len] = 0x80;
        self.len += 1;
        if self.len > 56 {
            self.block[self.len..].fill(0);
            process(&self.block);
            self.len = 0;
        }
        self.block[self.len..56].fill(0);
        let length = if big_endian {
            bit_len.to_be_bytes()
        } else {
            bit_len.to_le_bytes()
        };
        self.block[56..64].copy_from_slice(&length);
        process(&self.block);
    }
}

fn md5_block(state: &mut [u32; 4], chunk: &[u8; 64]) {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut m = [0u32; 16];
    for (i, word) in m.iter_mut().enumerate() {
        *word = u32::from_le_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
    for i in 0..64 {
        let (f, g) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let k = (((i as f64) + 1.0).sin().abs() * 4_294_967_296.0) as u32;
        let temp = d;
        d = c;
        c = b;
        let sum = a.wrapping_add(f).wrapping_add(k).wrapping_add(m[g]);
        b = b.wrapping_add(sum.rotate_left(S[i]));
        a = temp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}

struct Md5 {
    state: [u32; 4],
    buffer: BlockBuffer,
    total: u64,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buffer: BlockBuffer::new(),
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        let Self {
            state,
            buffer,
            total,
        } = self;
        *total = total.wrapping_add(data.len() as u64);
        buffer.update(data, |block| md5_block(state, block));
    }

    fn finalize(self) -> [u8; 16] {
        let Self {
            mut state,
            buffer,
            total,
        } = self;
        buffer.finish(total, false, |block| md5_block(&mut state, block));
        let mut out = [0u8; 16];
        for (index, word) in state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(data);
    hasher.finalize()
}

fn sha1_block(state: &mut [u32; 5], chunk: &[u8; 64]) {
    let mut w = [0u32; 80];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let (mut a, mut b, mut c, mut d, mut e) = (state[0], state[1], state[2], state[3], state[4]);
    for i in 0..80 {
        let (f, k) = match i / 20 {
            0 => ((b & c) | (!b & d), 0x5a82_7999u32),
            1 => (b ^ c ^ d, 0x6ed9_eba1),
            2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
            _ => (b ^ c ^ d, 0xca62_c1d6),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(w[i]);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

struct Sha1 {
    state: [u32; 5],
    buffer: BlockBuffer,
    total: u64,
}

impl Sha1 {
    fn new() -> Self {
        Self {
            state: [
                0x6745_2301,
                0xefcd_ab89,
                0x98ba_dcfe,
                0x1032_5476,
                0xc3d2_e1f0,
            ],
            buffer: BlockBuffer::new(),
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        let Self {
            state,
            buffer,
            total,
        } = self;
        *total = total.wrapping_add(data.len() as u64);
        buffer.update(data, |block| sha1_block(state, block));
    }

    fn finalize(self) -> [u8; 20] {
        let Self {
            mut state,
            buffer,
            total,
        } = self;
        buffer.finish(total, true, |block| sha1_block(&mut state, block));
        let mut out = [0u8; 20];
        for (index, word) in state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut hasher = Sha1::new();
    hasher.update(data);
    hasher.finalize()
}

fn sha256_block(state: &mut [u32; 8], chunk: &[u8; 64]) {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
        (state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7]);
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let temp1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(hh);
}

struct Sha256 {
    state: [u32; 8],
    buffer: BlockBuffer,
    total: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buffer: BlockBuffer::new(),
            total: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        let Self {
            state,
            buffer,
            total,
        } = self;
        *total = total.wrapping_add(data.len() as u64);
        buffer.update(data, |block| sha256_block(state, block));
    }

    fn finalize(self) -> [u8; 32] {
        let Self {
            mut state,
            buffer,
            total,
        } = self;
        buffer.finish(total, true, |block| sha256_block(&mut state, block));
        let mut out = [0u8; 32];
        for (index, word) in state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

/// Hash di un testo in esadecimale minuscolo.
pub fn hash_text(algorithm: HashAlg, text: &str) -> String {
    match algorithm {
        HashAlg::Md5 => hex(&md5(text.as_bytes())),
        HashAlg::Sha1 => hex(&sha1(text.as_bytes())),
        HashAlg::Sha256 => hex(&sha256(text.as_bytes())),
    }
}

enum StreamHasher {
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
}

impl StreamHasher {
    fn new(algorithm: HashAlg) -> Self {
        match algorithm {
            HashAlg::Md5 => StreamHasher::Md5(Md5::new()),
            HashAlg::Sha1 => StreamHasher::Sha1(Sha1::new()),
            HashAlg::Sha256 => StreamHasher::Sha256(Sha256::new()),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            StreamHasher::Md5(hasher) => hasher.update(data),
            StreamHasher::Sha1(hasher) => hasher.update(data),
            StreamHasher::Sha256(hasher) => hasher.update(data),
        }
    }

    fn finalize(self) -> Vec<u8> {
        match self {
            StreamHasher::Md5(hasher) => hasher.finalize().to_vec(),
            StreamHasher::Sha1(hasher) => hasher.finalize().to_vec(),
            StreamHasher::Sha256(hasher) => hasher.finalize().to_vec(),
        }
    }
}

/// Hash di un file letto a blocchi: la memoria usata resta piccola anche per
/// file molto grandi. Va chiamato in un thread.
pub fn hash_file(path: &Path, algorithm: HashAlg) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("File non trovato: {}", path.display())
        } else {
            format!("File non leggibile ({}): {err}", path.display())
        }
    })?;
    let mut hasher = StreamHasher::new(algorithm);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| format!("File non leggibile ({}): {err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Riconosce «md5 testo», «sha1 testo», «sha256 testo», «hash testo»,
/// «md5 file <percorso>», «hash file <percorso>».
/// Restituisce (algoritmo, è un file, testo o percorso). `None` per «hash» da solo.
pub fn parse_hash_command(query: &str) -> Option<(HashAlg, bool, String)> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    if matches!(
        lower.as_str(),
        "hash" | "md5" | "sha1" | "sha256" | "hash file" | "md5 file" | "sha1 file" | "sha256 file"
    ) {
        return None;
    }
    for (prefix, algorithm) in [
        ("md5 file ", HashAlg::Md5),
        ("sha1 file ", HashAlg::Sha1),
        ("sha256 file ", HashAlg::Sha256),
        ("hash file ", HashAlg::Sha256),
    ] {
        if lower.starts_with(prefix) {
            let path = raw[prefix.len()..].trim().trim_matches('"').trim();
            if path.is_empty() {
                return None;
            }
            return Some((algorithm, true, path.to_owned()));
        }
    }
    for (prefix, algorithm) in [
        ("md5 ", HashAlg::Md5),
        ("sha1 ", HashAlg::Sha1),
        ("sha256 ", HashAlg::Sha256),
        ("hash ", HashAlg::Sha256),
    ] {
        if lower.starts_with(prefix) {
            let text = raw[prefix.len()..].trim();
            if text.is_empty() {
                return None;
            }
            return Some((algorithm, false, text.to_owned()));
        }
    }
    None
}

// ---------------------------------------------------------------- uuid, password, json

/// Byte casuali dal sistema (su Windows `RtlGenRandom`, altrove `/dev/urandom`).
pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut buffer = vec![0u8; len];
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn SystemFunction036(buffer: *mut u8, len: u32) -> u8;
        }
        let ok = unsafe { SystemFunction036(buffer.as_mut_ptr(), len as u32) };
        if ok != 0 {
            return buffer;
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
            if file.read_exact(&mut buffer).is_ok() {
                return buffer;
            }
        }
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut state = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32)
        ^ COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for byte in buffer.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    buffer
}

/// UUID versione 4 in minuscolo.
pub fn uuid_v4() -> String {
    let mut bytes = random_bytes(16);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex(&bytes[0..4]),
        hex(&bytes[4..6]),
        hex(&bytes[6..8]),
        hex(&bytes[8..10]),
        hex(&bytes[10..16])
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasswordOptions {
    pub length: usize,
    pub uppercase: bool,
    pub numbers: bool,
    pub symbols: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        PasswordOptions {
            length: 16,
            uppercase: true,
            numbers: true,
            symbols: false,
        }
    }
}

pub const PASSWORD_SYMBOLS: &str = "!@#$%^&*()-_=+[]{};:,.?/";

/// Riconosce «password», «password 20», «password 24 simboli»,
/// «genera password 32 maiuscole numeri simboli». `None` se non è un comando password.
pub fn parse_password(query: &str) -> Option<PasswordOptions> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("genera password") {
        rest
    } else if let Some(rest) = lower.strip_prefix("password") {
        rest
    } else if let Some(rest) = lower.strip_prefix("pass ") {
        rest
    } else if lower == "pass" {
        ""
    } else {
        return None;
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut options = PasswordOptions::default();
    let mut senza = false;
    let mut solo = false;
    for token in rest.split_whitespace() {
        match token {
            "senza" => senza = true,
            "solo" => {
                options.uppercase = false;
                options.numbers = false;
                options.symbols = false;
                solo = true;
            }
            "con" | "e" | "di" => {}
            "maiuscole" | "uppercase" | "upper" => {
                options.uppercase = !senza;
                senza = false;
                solo = false;
            }
            "minuscole" | "lowercase" | "lower" => {
                // Le minuscole ci sono sempre; se c'è «solo minuscole» resta così.
                senza = false;
            }
            "numeri" | "numbers" | "cifre" | "digits" => {
                options.numbers = !senza;
                senza = false;
                solo = false;
            }
            "simboli" | "symbols" | "speciali" => {
                options.symbols = !senza;
                senza = false;
                solo = false;
            }
            other => {
                if let Ok(value) = other.parse::<usize>() {
                    options.length = value.clamp(4, 128);
                }
            }
        }
        let _ = solo;
    }
    Some(options)
}

/// Password casuale con almeno un carattere per ogni gruppo scelto.
pub fn generate_password(options: &PasswordOptions) -> String {
    const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
    const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const DIGITS: &str = "0123456789";
    let length = options.length.clamp(4, 128);
    let mut groups: Vec<&str> = vec![LOWER];
    if options.uppercase {
        groups.push(UPPER);
    }
    if options.numbers {
        groups.push(DIGITS);
    }
    if options.symbols {
        groups.push(PASSWORD_SYMBOLS);
    }
    let all: Vec<char> = groups.iter().flat_map(|group| group.chars()).collect();
    let mut chars: Vec<char> = Vec::with_capacity(length);
    for group in &groups {
        let bytes = random_bytes(1);
        let index = bytes[0] as usize % group.chars().count();
        if let Some(ch) = group.chars().nth(index) {
            chars.push(ch);
        }
    }
    while chars.len() < length {
        let bytes = random_bytes(1);
        let index = bytes[0] as usize % all.len();
        chars.push(all[index]);
    }
    // Mescolamento Fisher-Yates con byte casuali.
    let random = random_bytes(length);
    for i in (1..chars.len()).rev() {
        let j = random[i] as usize % (i + 1);
        chars.swap(i, j);
    }
    chars.into_iter().take(length).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonMode {
    Pretty,
    Minify,
}

/// Riconosce «json {...}», «formatta json {...}», «minifica json {...}», «json min {...}».
pub fn parse_json_command(query: &str) -> Option<(JsonMode, String)> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for (prefix, mode) in [
        ("formatta json ", JsonMode::Pretty),
        ("json formatta ", JsonMode::Pretty),
        ("json pretty ", JsonMode::Pretty),
        ("minifica json ", JsonMode::Minify),
        ("json minifica ", JsonMode::Minify),
        ("json min ", JsonMode::Minify),
        ("json compatto ", JsonMode::Minify),
        ("json ", JsonMode::Pretty),
    ] {
        if lower.starts_with(prefix) {
            let text = raw[prefix.len()..].trim();
            if text.is_empty() {
                return None;
            }
            return Some((mode, text.to_owned()));
        }
    }
    None
}

/// Formatta, minifica o valida un JSON. Errore leggibile in italiano.
pub fn transform_json(mode: JsonMode, text: &str) -> Result<String, String> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value =
        serde_json::from_str(text).map_err(|err| format!("JSON non valido: {err}"))?;
    match mode {
        JsonMode::Pretty => serde_json::to_string_pretty(&value),
        JsonMode::Minify => serde_json::to_string(&value),
    }
    .map_err(|err| format!("JSON non valido: {err}"))
}

// ---------------------------------------------------------------- data e ora

pub const WEEKDAYS_IT: [&str; 7] = [
    "lunedì",
    "martedì",
    "mercoledì",
    "giovedì",
    "venerdì",
    "sabato",
    "domenica",
];

pub const MONTHS_IT: [&str; 12] = [
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "agosto",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
];

/// Accetta 12/03/2020, 12-03-2020, 12.03.2020 e 2020-03-12.
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let clean = text
        .trim()
        .trim_matches(|ch: char| !ch.is_ascii_digit() && ch != '/' && ch != '-' && ch != '.');
    for sep in ['/', '-', '.'] {
        let parts: Vec<&str> = clean.split(sep).collect();
        if parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit())) {
            let first: i32 = parts[0].parse().ok()?;
            let second: u32 = parts[1].parse().ok()?;
            let third: i32 = parts[2].parse().ok()?;
            let date = if parts[0].len() == 4 {
                NaiveDate::from_ymd_opt(first, second, third as u32)
            } else {
                NaiveDate::from_ymd_opt(third, second, first as u32)
            };
            // Solo anni a quattro cifre (1–9999): niente date fuori scala.
            if let Some(date) = date {
                if (1..=9999).contains(&date.year()) {
                    return Some(date);
                }
            }
        }
    }
    None
}

pub fn weekday_it(date: NaiveDate) -> &'static str {
    WEEKDAYS_IT[date.weekday().num_days_from_monday() as usize]
}

pub fn date_long_it(date: NaiveDate) -> String {
    format!(
        "{} {} {} {}",
        weekday_it(date),
        date.day(),
        MONTHS_IT[(date.month() as usize).saturating_sub(1)],
        date.year()
    )
}

pub fn date_short_it(date: NaiveDate) -> String {
    date.format("%d/%m/%Y").to_string()
}

pub fn date_diff(from: NaiveDate, to: NaiveDate) -> DateDiff {
    let days = (to - from).num_days();
    let abs = days.abs();
    let text = if abs == 0 {
        "0 giorni (stesso giorno)".to_owned()
    } else if abs >= 7 {
        format!(
            "{abs} giorni ({} settimane e {} giorni)",
            abs / 7,
            abs % 7
        )
    } else {
        format!("{abs} giorni")
    };
    DateDiff {
        from,
        to,
        days,
        text,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DateDiff {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub days: i64,
    pub text: String,
}

fn dates_in(text: &str) -> Vec<NaiveDate> {
    let mut found = Vec::new();
    for token in text.split_whitespace() {
        if let Some(date) = parse_date(token) {
            if !found.contains(&date) || found.len() < 2 {
                found.push(date);
            }
        }
    }
    found
}

/// Riconosce «da 12/03/2020 a 23/12/2026», «12/03/2020 - 23/12/2026»,
/// «differenza date 12/03/2020 23/12/2026». `None` se non ci sono due date.
pub fn parse_date_diff(query: &str) -> Option<DateDiff> {
    let dates = dates_in(query);
    if dates.len() < 2 {
        return None;
    }
    Some(date_diff(dates[0], dates[1]))
}

/// «che giorno era il 12/03/2020» oppure una data da sola. Il secondo valore è
/// vero quando la domanda è esplicita.
pub fn day_of_week_date(query: &str) -> Option<(NaiveDate, bool)> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for prefix in [
        "che giorno era il ",
        "che giorno è il ",
        "che giorno e' il ",
        "che giorno era ",
        "che giorno è ",
        "che giorno e' ",
        "che giorno ",
    ] {
        if lower.starts_with(prefix) {
            let rest = raw[prefix.len()..].trim();
            let token = rest.split_whitespace().next().unwrap_or(rest);
            return parse_date(token).map(|date| (date, true));
        }
    }
    parse_date(raw).map(|date| (date, false))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampInput {
    Unix(i64),
    Date(NaiveDate, u32, u32),
}

/// Riconosce «timestamp 1700000000», «1700000000», «timestamp 23/12/2026 14:30».
pub fn parse_timestamp_text(query: &str) -> Option<TimestampInput> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    let mut rest: Option<&str> = None;
    for prefix in ["timestamp ", "unix ", "ts "] {
        if lower.starts_with(prefix) {
            rest = Some(raw[prefix.len()..].trim());
            break;
        }
    }
    if rest.is_none() && matches!(lower.as_str(), "timestamp" | "unix" | "ts") {
        return None;
    }
    if let Some(rest) = rest {
        let compact = rest.replace(' ', "");
        if !compact.is_empty() && compact.parse::<i64>().is_ok() {
            return compact.parse::<i64>().ok().map(TimestampInput::Unix);
        }
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if let Some(date) = tokens.first().and_then(|token| parse_date(token)) {
            // Un'ora scritta e sbagliata non deve diventare mezzanotte in silenzio.
            let (hour, minute) = match tokens.get(1) {
                Some(token) => parse_clock(token)?,
                None => (0, 0),
            };
            return Some(TimestampInput::Date(date, hour, minute));
        }
        return None;
    }
    if raw.len() == 10 && raw.chars().all(|ch| ch.is_ascii_digit()) {
        if let Ok(number) = raw.parse::<i64>() {
            if number >= 1_000_000_000 {
                return Some(TimestampInput::Unix(number));
            }
        }
    }
    None
}

/// Testo del risultato: per un timestamp data locale e UTC; per una data il
/// timestamp Unix corrispondente (ora locale).
pub fn timestamp_result(input: &TimestampInput) -> Option<String> {
    match input {
        TimestampInput::Unix(seconds) => {
            let local = Local.timestamp_opt(*seconds, 0).single()?;
            let utc = chrono::Utc.timestamp_opt(*seconds, 0).single()?;
            Some(format!(
                "{} (locale) · {} UTC",
                local.format("%d/%m/%Y %H:%M:%S"),
                utc.format("%d/%m/%Y %H:%M:%S")
            ))
        }
        TimestampInput::Date(date, hour, minute) => {
            let local = Local
                .with_ymd_and_hms(date.year(), date.month(), date.day(), *hour, *minute, 0)
                .single()?;
            Some(format!(
                "{} {} · timestamp Unix: {}",
                date_long_it(*date),
                local.format("%H:%M"),
                local.timestamp()
            ))
        }
    }
}

pub fn time_trigger(query: &str) -> bool {
    matches!(
        query.trim().to_lowercase().as_str(),
        "ora" | "che ore sono" | "che ora è" | "che ora e'" | "ore"
    )
}

pub fn date_trigger(query: &str) -> bool {
    matches!(
        query.trim().to_lowercase().as_str(),
        "data" | "oggi" | "che giorno è oggi" | "che giorno e' oggi" | "data di oggi" | "che data è"
    )
}

pub fn time_text(now: chrono::DateTime<Local>) -> String {
    now.format("%H:%M:%S").to_string()
}

pub fn date_text(now: chrono::DateTime<Local>) -> String {
    date_long_it(now.date_naive())
}

// ---------------------------------------------------------------- processi

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub memory_bytes: u64,
}

impl ProcessInfo {
    pub fn memory_text(&self) -> String {
        format_memory(self.memory_bytes)
    }
}

pub fn format_memory(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else {
        format!("{:.0} KB", value / KB)
    }
}

/// Filtra e ordina i processi: senza filtro i più pesanti di CPU, con filtro
/// quelli che contengono il nome (in ordine di CPU).
pub fn filter_processes(all: &[ProcessInfo], filter: Option<&str>, limit: usize) -> Vec<ProcessInfo> {
    let needle = filter.map(|text| text.trim().to_lowercase()).filter(|text| !text.is_empty());
    let mut list: Vec<ProcessInfo> = all
        .iter()
        .filter(|process| match &needle {
            Some(needle) => process.name.to_lowercase().contains(needle),
            None => true,
        })
        .cloned()
        .collect();
    if needle.is_some() {
        list.sort_by(|a, b| {
            b.cpu
                .total_cmp(&a.cpu)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.pid.cmp(&b.pid))
        });
    } else {
        list.sort_by(|a, b| {
            b.cpu
                .total_cmp(&a.cpu)
                .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
                .then_with(|| a.pid.cmp(&b.pid))
        });
    }
    list.truncate(limit);
    list
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProcessQuery {
    List(Option<String>),
    Kill(String),
}

/// Riconosce «processi», «processo chrome», «termina processo notepad».
pub fn parse_process_query(query: &str) -> Option<ProcessQuery> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    if matches!(
        lower.as_str(),
        "processi" | "processi cpu" | "task manager" | "gestione attività" | "gestione attivita" | "elenca processi"
    ) {
        return Some(ProcessQuery::List(None));
    }
    for prefix in ["cerca processo ", "processi ", "processo "] {
        if lower.starts_with(prefix) {
            let filter = raw[prefix.len()..].trim();
            if !filter.is_empty() {
                return Some(ProcessQuery::List(Some(filter.to_owned())));
            }
        }
    }
    for prefix in [
        "termina processo ",
        "chiudi processo ",
        "uccidi processo ",
        "termina ",
        "uccidi ",
    ] {
        if lower.starts_with(prefix) {
            let filter = raw[prefix.len()..].trim();
            if !filter.is_empty() {
                return Some(ProcessQuery::Kill(filter.to_owned()));
            }
        }
    }
    None
}

pub const PROCESS_LIMIT: usize = 40;

/// Legge i processi veri con CPU e memoria. Va chiamata in un thread.
pub fn list_processes(filter: Option<&str>, limit: usize) -> Result<Vec<ProcessInfo>, String> {
    let Ok(mut system) = sysinfo::System::new_all() else {
        return Err("Processi non disponibili su questo sistema.".to_owned());
    };
    std::thread::sleep(Duration::from_millis(80));
    let _ = system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let all: Vec<ProcessInfo> = system
        .processes()
        .iter()
        .map(|(pid, process)| ProcessInfo {
            pid: pid.as_u32(),
            name: process.name().to_string_lossy().to_string(),
            cpu: process.cpu_usage(),
            memory_bytes: process.memory(),
        })
        .collect();
    Ok(filter_processes(&all, filter, limit))
}

/// Termina un processo per PID. Restituisce un errore leggibile se non riesce.
pub fn kill_process(pid: u32) -> Result<(), String> {
    let Ok(mut system) = sysinfo::System::new_all() else {
        return Err("Processi non disponibili su questo sistema.".to_owned());
    };
    let target = sysinfo::Pid::from_u32(pid);
    let _ = system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    match system.process(target) {
        Some(process) => {
            if process.kill() {
                Ok(())
            } else {
                Err(format!("Impossibile terminare il processo {pid}: permessi insufficienti."))
            }
        }
        None => Err(format!("Processo {pid} non trovato: forse è già terminato.")),
    }
}

/// Voci della lista processi: in modalità «kill» Invio chiede la conferma e
/// termina il processo; altrimenti Invio copia nome e PID.
pub fn process_list_items(processes: &[ProcessInfo], kill: bool) -> Vec<crate::extensions::ExtensionItem> {
    use crate::extensions::{ExtensionItem, ExtensionItemAction};
    processes
        .iter()
        .map(|process| {
            let subtitle = format!(
                "PID {} · CPU {:.1}% · RAM {}",
                process.pid,
                process.cpu.max(0.0),
                process.memory_text()
            );
            if kill {
                ExtensionItem {
                    title: format!("Termina {} (PID {})", process.name, process.pid),
                    subtitle,
                    icon: "X".to_owned(),
                    action: ExtensionItemAction::KillProcess {
                        pid: process.pid,
                        name: process.name.clone(),
                    },
                }
            } else {
                ExtensionItem {
                    title: process.name.clone(),
                    subtitle,
                    icon: "PR".to_owned(),
                    action: ExtensionItemAction::Copy {
                        text: format!("{} (PID {})", process.name, process.pid),
                    },
                }
            }
        })
        .collect()
}

// ---------------------------------------------------------------- file

/// Sezione `files` di `dock.json`: cartelle in cui cercare i file.
#[derive(Clone, Debug, PartialEq)]
pub struct FilesConfig {
    pub folders: Vec<PathBuf>,
}

pub fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key).map(PathBuf::from)
}

/// Espande `~/` nella cartella utente.
pub fn expand_path(text: &str) -> PathBuf {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(text)
}

/// Documenti, Download e Scrivania della cartella utente (solo quelle esistenti).
pub fn default_file_folders() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let mut folders = Vec::new();
    for name in ["Documents", "Downloads", "Desktop"] {
        let path = home.join(name);
        if path.is_dir() {
            folders.push(path);
        }
    }
    if folders.is_empty() {
        folders.push(home);
    }
    folders
}

impl FilesConfig {
    pub fn from_root(root: &Value) -> Self {
        let configured: Vec<PathBuf> = root
            .get("files")
            .and_then(|files| files.get("folders"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(expand_path)
                    .collect()
            })
            .unwrap_or_default();
        if configured.is_empty() {
            FilesConfig {
                folders: default_file_folders(),
            }
        } else {
            FilesConfig {
                folders: configured,
            }
        }
    }

    /// Testo per il campo nelle impostazioni (cartelle separate da «;»).
    pub fn raw_text(root: &Value) -> String {
        root.get("files")
            .and_then(|files| files.get("folders"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default()
    }

    /// Scrive `files.folders` in `dock.json`; testo vuoto = cartelle predefinite.
    pub fn set_text(root: &mut Value, text: &str) {
        let list: Vec<String> = text
            .split(';')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect();
        if !root.is_object() {
            *root = json!({});
        }
        // Una sezione «files» rotta (testo, lista, null) si riporta a oggetto:
        // altrimenti l'indice in scrittura va in panic.
        if !root.get("files").is_some_and(Value::is_object) {
            root["files"] = json!({});
        }
        root["files"]["folders"] = json!(list);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileQuery {
    Recent,
    Search(String),
}

/// Riconosce «file recenti», «file <nome>», «cerca file <nome>», «trova file <nome>».
pub fn parse_file_query(query: &str) -> Option<FileQuery> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    if matches!(lower.as_str(), "file recenti" | "recenti" | "ultimi file") {
        return Some(FileQuery::Recent);
    }
    for prefix in ["cerca file ", "trova file ", "file "] {
        if lower.starts_with(prefix) {
            let name = raw[prefix.len()..].trim();
            if name.is_empty() {
                return None;
            }
            if name.eq_ignore_ascii_case("recenti") {
                return Some(FileQuery::Recent);
            }
            return Some(FileQuery::Search(name.to_owned()));
        }
    }
    None
}

fn walk_files(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    visited: &mut usize,
    max_entries: usize,
    out: &mut Vec<(PathBuf, std::time::SystemTime)>,
) {
    if depth > max_depth || *visited >= max_entries {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited >= max_entries {
            return;
        }
        *visited += 1;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text.starts_with('.')
            || matches!(
                name_text.as_ref(),
                "node_modules" | "$RECYCLE.BIN" | "System Volume Information" | "AppData"
            )
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk_files(&path, depth + 1, max_depth, visited, max_entries, out);
        } else if meta.is_file() {
            if let Ok(modified) = meta.modified() {
                out.push((path, modified));
            }
        }
    }
}

/// I file modificati di recente nelle cartelle, dal più nuovo. Va chiamata in
/// un thread: legge solo fino a 20.000 voci per volta.
pub fn recent_files(folders: &[PathBuf], limit: usize) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut all = Vec::new();
    let mut visited = 0usize;
    for folder in folders {
        walk_files(folder, 0, 3, &mut visited, 20_000, &mut all);
        if visited >= 20_000 {
            break;
        }
    }
    all.sort_by(|a, b| b.1.cmp(&a.1));
    all.truncate(limit);
    all
}

/// Ricerca per nome (senza distinzione di maiuscole) nelle cartelle scelte:
/// include sia file sia cartelle, con un limite di risultati.
pub fn search_files(folders: &[PathBuf], needle: &str, limit: usize) -> Vec<PathBuf> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut all = Vec::new();
    let mut visited = 0usize;
    for folder in folders {
        walk_search(folder, 0, 4, &mut visited, 30_000, &needle, &mut all);
        if visited >= 30_000 {
            break;
        }
    }
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in all {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    unique.truncate(limit);
    unique
}

fn walk_search(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    visited: &mut usize,
    max_entries: usize,
    needle: &str,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth || *visited >= max_entries {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited >= max_entries {
            return;
        }
        *visited += 1;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text.starts_with('.')
            || matches!(
                name_text.as_ref(),
                "node_modules" | "$RECYCLE.BIN" | "System Volume Information" | "AppData"
            )
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if name_text.to_lowercase().contains(needle) {
            out.push(path.clone());
        }
        if meta.is_dir() {
            walk_search(&path, depth + 1, max_depth, visited, max_entries, needle, out);
        }
    }
}

/// Voci per l'elenco dei file: Invio apre il file, Tab → «Apri cartella» apre
/// la cartella che lo contiene.
pub fn file_list_items(files: &[PathBuf], with_time: bool) -> Vec<crate::extensions::ExtensionItem> {
    use crate::extensions::{ExtensionItem, ExtensionItemAction};
    files
        .iter()
        .map(|path| {
            let title = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string());
            let mut subtitle = path
                .parent()
                .map(|parent| parent.to_string_lossy().to_string())
                .unwrap_or_default();
            if with_time {
                if let Ok(modified) = std::fs::metadata(path).and_then(|meta| meta.modified()) {
                    if let Ok(elapsed) = modified.elapsed() {
                        let minutes = elapsed.as_secs() / 60;
                        let when = if minutes < 1 {
                            "adesso".to_owned()
                        } else if minutes < 60 {
                            format!("{minutes} min fa")
                        } else if minutes < 60 * 24 {
                            format!("{} h fa", minutes / 60)
                        } else {
                            format!("{} giorni fa", minutes / 60 / 24)
                        };
                        subtitle = format!("{subtitle} · {when}");
                    }
                }
            }
            ExtensionItem {
                title,
                subtitle,
                icon: "F".to_owned(),
                action: ExtensionItemAction::OpenFile {
                    path: path.to_string_lossy().to_string(),
                },
            }
        })
        .collect()
}

// ---------------------------------------------------------------- appunti

/// Riconosce «copia negli appunti <testo>» e simili.
pub fn parse_clipboard_write(query: &str) -> Option<String> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for prefix in [
        "copia negli appunti ",
        "scrivi negli appunti ",
        "metti negli appunti ",
        "copia testo ",
    ] {
        if lower.starts_with(prefix) {
            let text = raw[prefix.len()..].trim();
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
    }
    None
}

// ---------------------------------------------------------------- aiuto

/// Voci di «Aiuto»: ogni comando e ogni scorciatoia, con parole chiave.
pub fn help_items() -> Vec<crate::extensions::ExtensionItem> {
    use crate::extensions::{ExtensionItem, ExtensionItemAction};
    const ENTRIES: [(&str, &str, &str); 22] = [
        ("? · Aiuto", "Mostra questo elenco di comandi e scorciatoie", "?, aiuto, help, comandi, scorciatoie, guida"),
        ("Chiedi a NOKK: chiedi <domanda>", "Apre la chat di NOKK con la domanda", "chiedi, domanda, chat, nokk, assistente"),
        ("Web: g <testo> · yt <testo> · wiki <testo> · gh <testo>", "Cerca su Google, YouTube, Wikipedia o GitHub", "web, cerca, google, youtube, wikipedia, github"),
        ("Calcolatrice: 12*(3+4)", "Calcola l'espressione e copia il risultato", "calcola, calcolatrice, espressione, conto"),
        ("App: apri <nome> oppure il nome dell'app", "Apre un'applicazione del menu Start", "apri, app, applicazioni, programma"),
        ("Appunti: appunti · copia negli appunti <testo>", "Legge gli appunti o scrive un testo negli appunti", "appunti, copia, clipboard, incolla"),
        ("Timer: timer 5 min · t 5m · timer 90s · timer 2 ore", "Avvia un timer; alla scadenza arriva un avviso di sistema", "timer, t, conto alla rovescia, minuti"),
        ("Sveglia: sveglia 7:30 · a 07:30 · alarm 7:30", "Avvia una sveglia alla prima ora utile (oggi o domani)", "sveglia, allarme, alarm, a, orario"),
        ("Annulla timer: cerca il timer attivo e premi Invio", "Annulla un timer o una sveglia attiva", "annulla, timer, sveglia, cancella, promemoria"),
        ("Conversioni: 10 km in miglia · 72 f in c · 1 gb in mb · u 10km mi", "Converti lunghezze, pesi, temperature, velocità, dati e tempo", "converti, unità, unita, conversione, u, miglia, celsius"),
        ("Hash: md5 testo · sha1 testo · sha256 testo · hash testo · hash file <percorso>", "MD5, SHA-1 e SHA-256 di un testo o di un file", "hash, md5, sha1, sha256, impronta, file"),
        ("UUID: uuid", "Genera un UUID versione 4 e lo copia", "uuid, guid, genera, identificatore"),
        ("Password: password 20 simboli · password 24 · password 32 solo maiuscole numeri", "Password casuale con lunghezza e opzioni (maiuscole, numeri, simboli)", "password, pass, genera, casuale, simboli, maiuscole, numeri"),
        ("JSON: json {\"a\":1} · formatta json ... · minifica json ...", "Formatta, minifica o valida un JSON", "json, formatta, minifica, valida, compatto"),
        ("Ora e data: ora · data · oggi", "Mostra l'ora e la data correnti", "ora, data, oggi, orologio, adesso"),
        ("Che giorno: che giorno era il 12/03/2020", "Giorno della settimana di una data", "giorno, data, settimana, quando"),
        ("Differenza date: da 12/03/2020 a 23/12/2026", "Giorni, settimane e giorni tra due date", "differenza, giorni, tra, date, da a"),
        ("Timestamp: timestamp 1700000000 · timestamp 23/12/2026 14:30", "Converte un timestamp Unix in data e una data in timestamp", "timestamp, unix, ts, epoca, data"),
        ("Processi: processi · processo <nome> · termina <nome>", "Elenco con CPU e memoria, ricerca per nome, termine con conferma", "processi, termina, uccidi, cpu, memoria, task"),
        ("File: file recenti · file <nome> · cerca file <nome>", "File recenti e ricerca per nome nelle cartelle scelte; Tab → Apri cartella", "file, recenti, cerca, trova, cartella, documento"),
        ("Estensioni: comandi delle estensioni installate", "Aggiungono comandi propri (cartella Estensioni nelle impostazioni)", "estensioni, estensione, plugin, script"),
        ("Tasti: ↑↓ scegli · Invio esegui · Tab azioni · Esc indietro o chiudi · ? aiuto", "Scorciatoie da tastiera del launcher", "tasti, scorciatoie, tastiera, invio, tab, esc"),
    ];
    ENTRIES
        .iter()
        .map(|(title, subtitle, keywords)| ExtensionItem {
            title: (*title).to_owned(),
            subtitle: (*subtitle).to_owned(),
            icon: "?".to_owned(),
            action: ExtensionItemAction::Copy {
                text: format!("{title} — {subtitle} · Parole chiave: {keywords}"),
            },
        })
        .collect()
}

// ---------------------------------------------------------------- risultati dinamici

use crate::launcher::{CmdAction, ResultItem};

/// Limiti di titolo e sottotitolo dei risultati dinamici: il testo intero
/// resta in `copy`, quindi Tab → «Copia» lo dà sempre completo.
const TOOL_TITLE_MAX: usize = 80;
const TOOL_SUBTITLE_MAX: usize = 120;

fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let kept: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

#[allow(clippy::too_many_arguments)]
fn tool_item(
    id: String,
    title: String,
    subtitle: String,
    icon: &str,
    category: &str,
    keywords: &[&str],
    action: CmdAction,
    copy: Option<String>,
    score: f64,
    order: &mut usize,
) -> ResultItem {
    let item = ResultItem {
        id,
        title: one_line(&title, TOOL_TITLE_MAX),
        subtitle: one_line(&subtitle, TOOL_SUBTITLE_MAX),
        icon: icon.to_owned(),
        category: category.to_owned(),
        keywords: keywords.iter().map(|word| (*word).to_owned()).collect(),
        action,
        secondary: Vec::new(),
        copy,
        folder: None,
        admin: None,
        needs_confirm: false,
        title_hits: Vec::new(),
        subtitle_hits: Vec::new(),
        score,
        order: *order,
        recent: None,
    };
    *order += 1;
    item
}

/// Risultati dinamici dei comandi in più, riconosciuti dal testo scritto.
/// Restituisce anche se almeno un comando ha risposto (per non mostrare il
/// suggerimento «Chiedi a NOKK» sopra un comando valido).
pub fn dynamic_items(
    raw: &str,
    _root: &Value,
    now: chrono::DateTime<Local>,
    order: &mut usize,
) -> (Vec<ResultItem>, bool) {
    let mut items: Vec<ResultItem> = Vec::new();
    let mut matched = false;
    let lower = raw.to_lowercase();

    // Timer e sveglie.
    if let Some(spec) = parse_reminder(raw) {
        matched = true;
        let seconds = spec.seconds_from(now.hour(), now.minute(), now.second());
        let due = now + chrono::Duration::seconds(seconds as i64);
        let is_alarm = spec.kind == ReminderKind::Alarm;
        items.push(tool_item(
            format!("reminder-set:{}", lower),
            spec.label.clone(),
            format!("Avviso alle {} · Invio avvia", due.format("%H:%M")),
            if is_alarm { "SV" } else { "TM" },
            "Timer",
            if is_alarm {
                &["sveglia", "allarme", "alarm", "a", "orario"]
            } else {
                &["timer", "t", "minuti", "conto alla rovescia"]
            },
            CmdAction::SetReminder { spec: spec.clone() },
            Some(spec.label.clone()),
            1480.0,
            order,
        ));
    }

    // Conversioni di unità.
    if let Some(conversion) = parse_conversion(raw) {
        matched = true;
        let text = conversion.text;
        items.push(tool_item(
            format!("convert:{} -> {}", lower, text),
            text.clone(),
            "Conversione di unità · Invio copia".to_owned(),
            "U",
            "Conversioni",
            &[
                "converti",
                "unità",
                "unita",
                "conversione",
                "u",
                "misura",
            ],
            CmdAction::CopyText { text: text.clone() },
            Some(text),
            1470.0,
            order,
        ));
    }

    // Hash di un testo o di un file.
    if let Some((algorithm, is_file, value)) = parse_hash_command(raw) {
        matched = true;
        if is_file {
            items.push(tool_item(
                format!("hashfile:{}:{}", algorithm.label(), lower),
                format!("Calcola {} del file", algorithm.label()),
                format!("{} · Invio calcola", value),
                "#",
                "Hash",
                &["hash", "md5", "sha1", "sha256", "file", "impronta"],
                CmdAction::HashFile {
                    path: value.clone(),
                    algorithm,
                },
                Some(value),
                1465.0,
                order,
            ));
        } else if lower.starts_with("hash ") {
            for (alg, label, score) in [
                (HashAlg::Md5, "MD5", 1464.0),
                (HashAlg::Sha1, "SHA-1", 1460.0),
                (HashAlg::Sha256, "SHA-256", 1456.0),
            ] {
                let hash = hash_text(alg, &value);
                items.push(tool_item(
                    format!("hash:{}:{}", alg.label(), lower),
                    hash.clone(),
                    format!("{label} di «{}» · Invio copia", one_line(&value, 40)),
                    "#",
                    "Hash",
                    &["hash", "md5", "sha1", "sha256", "testo"],
                    CmdAction::CopyText { text: hash.clone() },
                    Some(hash),
                    score,
                    order,
                ));
            }
        } else {
            let hash = hash_text(algorithm, &value);
            items.push(tool_item(
                format!("hash:{}:{}", algorithm.label(), lower),
                hash.clone(),
                format!(
                    "{} di «{}» · Invio copia",
                    algorithm.label(),
                    one_line(&value, 40)
                ),
                "#",
                "Hash",
                &["hash", "md5", "sha1", "sha256", "testo"],
                CmdAction::CopyText { text: hash.clone() },
                Some(hash),
                1465.0,
                order,
            ));
        }
    }

    // JSON.
    if let Some((mode, text)) = parse_json_command(raw) {
        matched = true;
        match transform_json(mode, &text) {
            Ok(output) => {
                let label = if mode == JsonMode::Pretty {
                    "JSON formattato"
                } else {
                    "JSON minificato"
                };
                items.push(tool_item(
                    format!("json:{}:{}", label, lower),
                    format!("{label} · {} caratteri", output.chars().count()),
                    format!("{} · Invio copia", one_line(&output, 80)),
                    "{}",
                    "JSON",
                    &["json", "formatta", "minifica", "valida", "compatto"],
                    CmdAction::CopyText {
                        text: output.clone(),
                    },
                    Some(output),
                    1468.0,
                    order,
                ));
            }
            Err(error) => {
                items.push(tool_item(
                    format!("json-error:{}", lower),
                    "JSON non valido".to_owned(),
                    error.clone(),
                    "!",
                    "JSON",
                    &["json", "formatta", "minifica", "valida", "errore"],
                    CmdAction::CopyText { text: error.clone() },
                    Some(error),
                    1468.0,
                    order,
                ));
            }
        }
    }

    // UUID v4.
    if matches!(lower.as_str(), "uuid" | "uuid v4" | "nuovo uuid" | "genera uuid") {
        matched = true;
        let id = uuid_v4();
        items.push(tool_item(
            format!("uuid:{id}"),
            id.clone(),
            "UUID versione 4 · Invio copia".to_owned(),
            "ID",
            "Generatori",
            &["uuid", "guid", "genera", "identificatore"],
            CmdAction::CopyText { text: id.clone() },
            Some(id),
            1458.0,
            order,
        ));
    }

    // Password casuale.
    if let Some(options) = parse_password(raw) {
        matched = true;
        let password = generate_password(&options);
        let mut parts = vec!["minuscole"];
        if options.uppercase {
            parts.push("maiuscole");
        }
        if options.numbers {
            parts.push("numeri");
        }
        if options.symbols {
            parts.push("simboli");
        }
        items.push(tool_item(
            format!("password:{}:{}", options.length, lower),
            password.clone(),
            format!(
                "Password casuale · {} caratteri ({}) · Invio copia",
                password.chars().count(),
                parts.join(", ")
            ),
            "PW",
            "Generatori",
            &["password", "pass", "genera", "casuale", "simboli"],
            CmdAction::CopyText {
                text: password.clone(),
            },
            Some(password),
            1458.0,
            order,
        ));
    }

    // Timestamp Unix ↔ data.
    if let Some(input) = parse_timestamp_text(raw) {
        if let Some(text) = timestamp_result(&input) {
            matched = true;
            items.push(tool_item(
                format!("timestamp:{}", lower),
                text.clone(),
                "Timestamp Unix ↔ data · Invio copia".to_owned(),
                "TS",
                "Data e ora",
                &["timestamp", "unix", "ts", "data", "epoca"],
                CmdAction::CopyText { text: text.clone() },
                Some(text),
                1470.0,
                order,
            ));
        }
    }

    // «Che giorno era il ...» oppure una data da sola.
    if let Some((date, explicit)) = day_of_week_date(raw) {
        matched = true;
        let text = date_long_it(date);
        items.push(tool_item(
            format!("giorno:{}", date_short_it(date)),
            text.clone(),
            "Giorno della settimana · Invio copia".to_owned(),
            "D",
            "Data e ora",
            &["giorno", "data", "settimana", "che giorno"],
            CmdAction::CopyText { text: text.clone() },
            Some(text),
            if explicit { 1460.0 } else { 1440.0 },
            order,
        ));
    }

    // Differenza fra due date.
    if let Some(diff) = parse_date_diff(raw) {
        matched = true;
        let text = diff.text.clone();
        items.push(tool_item(
            format!("diffdate:{}:{}", date_short_it(diff.from), date_short_it(diff.to)),
            text.clone(),
            format!(
                "Da {} a {} · Invio copia",
                date_short_it(diff.from),
                date_short_it(diff.to)
            ),
            "D",
            "Data e ora",
            &["differenza", "giorni", "tra", "date", "da", "a"],
            CmdAction::CopyText { text: text.clone() },
            Some(text),
            1460.0,
            order,
        ));
    }

    // Ora e data correnti.
    if time_trigger(raw) {
        matched = true;
        let time = time_text(now);
        items.push(tool_item(
            format!("ora:{}", now.format("%H:%M")),
            time.clone(),
            format!("{} · Invio copia", date_text(now)),
            "OR",
            "Data e ora",
            &["ora", "ore", "orologio", "adesso"],
            CmdAction::CopyText { text: time.clone() },
            Some(time),
            1430.0,
            order,
        ));
    }
    if date_trigger(raw) {
        matched = true;
        let date = date_text(now);
        items.push(tool_item(
            format!("data:{}", date_short_it(now.date_naive())),
            date.clone(),
            "Data di oggi · Invio copia".to_owned(),
            "D",
            "Data e ora",
            &["data", "oggi", "giorno", "adesso"],
            CmdAction::CopyText { text: date.clone() },
            Some(date),
            1425.0,
            order,
        ));
    }

    // Processi.
    if let Some(query) = parse_process_query(raw) {
        matched = true;
        match query {
            ProcessQuery::List(filter) => {
                let title = match &filter {
                    Some(name) => format!("Cerca processo «{name}»"),
                    None => "Processi".to_owned(),
                };
                let subtitle = match &filter {
                    Some(_) => "Processi che contengono il nome · Invio apre l'elenco".to_owned(),
                    None => "Elenco processi per CPU e memoria · Invio apre l'elenco".to_owned(),
                };
                items.push(tool_item(
                    format!("processi:{}", lower),
                    title,
                    subtitle,
                    "PR",
                    "Processi",
                    &["processi", "processo", "cpu", "memoria", "task"],
                    CmdAction::ListProcesses {
                        filter: filter.clone(),
                        kill: false,
                    },
                    filter,
                    1408.0,
                    order,
                ));
            }
            ProcessQuery::Kill(filter) => {
                items.push(tool_item(
                    format!("processi-kill:{}", lower),
                    format!("Termina processo «{filter}»"),
                    "Scegli il processo dall'elenco · chiede conferma prima di terminarlo".to_owned(),
                    "X",
                    "Processi",
                    &["termina", "uccidi", "chiudi", "processo", "processi"],
                    CmdAction::ListProcesses {
                        filter: Some(filter.clone()),
                        kill: true,
                    },
                    Some(filter),
                    1405.0,
                    order,
                ));
            }
        }
    }

    // File recenti e ricerca per nome.
    if let Some(query) = parse_file_query(raw) {
        matched = true;
        match query {
            FileQuery::Recent => items.push(tool_item(
                format!("files-recenti:{}", lower),
                "File recenti".to_owned(),
                "I file modificati di recente nelle cartelle scelte · Invio apre l'elenco".to_owned(),
                "F",
                "File",
                &["file", "recenti", "ultimi", "documenti"],
                CmdAction::RecentFiles,
                None,
                1400.0,
                order,
            )),
            FileQuery::Search(name) => items.push(tool_item(
                format!("files-cerca:{}", lower),
                format!("Cerca file «{name}»"),
                "Cerca per nome nelle cartelle scelte · Invio avvia".to_owned(),
                "F",
                "File",
                &["file", "cerca", "trova", "cartella", "nome"],
                CmdAction::SearchFiles { name: name.clone() },
                Some(name),
                1395.0,
                order,
            )),
        }
    }

    // Scrittura negli appunti.
    if let Some(text) = parse_clipboard_write(raw) {
        matched = true;
        items.push(tool_item(
            format!("appunti-scrivi:{}", lower),
            format!("Copia negli appunti: «{}»", one_line(&text, 50)),
            "Scrive il testo negli appunti · Invio copia".to_owned(),
            "C",
            "Appunti",
            &["appunti", "copia", "scrivi", "clipboard", "incolla"],
            CmdAction::CopyText { text: text.clone() },
            Some(text),
            1390.0,
            order,
        ));
    }

    (items, matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "nokk-tools-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fixed_now() -> chrono::DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap()
    }

    #[test]
    fn reminder_queries_are_recognized() {
        let timer = parse_reminder("timer 5 min").unwrap();
        assert_eq!(timer.kind, ReminderKind::Timer);
        assert_eq!(timer.duration, Some(300));
        assert_eq!(timer.label, "Timer 5 min");
        assert_eq!(parse_reminder("t 5m").unwrap().duration, Some(300));
        assert_eq!(parse_reminder("timer 90s").unwrap().duration, Some(90));
        assert_eq!(parse_reminder("timer 2 ore").unwrap().duration, Some(7200));
        assert_eq!(parse_reminder("timer 1 h 30 min").unwrap().duration, Some(5400));
        assert_eq!(parse_reminder("timer 5").unwrap().duration, Some(300));
        assert_eq!(parse_reminder("timer 0"), None);
        assert_eq!(parse_reminder("timer"), None);
        assert_eq!(parse_reminder("timer 5 anni"), None);
        assert_eq!(parse_reminder("timer 99 ore"), None);
        let alarm = parse_reminder("sveglia 7:30").unwrap();
        assert_eq!(alarm.kind, ReminderKind::Alarm);
        assert_eq!(alarm.time, Some((7, 30)));
        assert_eq!(alarm.label, "Sveglia 07:30");
        assert_eq!(parse_reminder("a 07:15").unwrap().time, Some((7, 15)));
        assert_eq!(parse_reminder("alarm 23:59").unwrap().time, Some((23, 59)));
        assert_eq!(parse_reminder("sveglia 25:00"), None);
        assert_eq!(parse_reminder("sveglia 7:70"), None);
        assert_eq!(parse_reminder("ciao"), None);
        assert_eq!(duration_label(300), "5 min");
        assert_eq!(duration_label(5400), "1 h 30 min");
        assert_eq!(duration_label(90), "1 min 30 s");
        assert_eq!(duration_label(45), "45 s");
    }

    #[test]
    fn alarm_seconds_pick_today_or_tomorrow() {
        assert_eq!(seconds_until_alarm(7, 30, 6, 0, 0), 5400);
        assert_eq!(seconds_until_alarm(7, 30, 8, 0, 0), 86_400 - 1800);
        // All'ora esatta la sveglia suona domani.
        assert_eq!(seconds_until_alarm(7, 30, 7, 30, 0), 86_400);
    }

    #[test]
    fn reminders_are_added_listed_and_cancelled() {
        let dir = temp_dir("reminders");
        let config = dir.join("dock.json");
        assert!(load_reminders(&config).is_empty());
        let spec = parse_reminder("timer 5 min").unwrap();
        let reminder = add_reminder(&config, &spec, 10 * 60);
        let now = Local::now().timestamp();
        assert!(reminder.due >= now + 298 && reminder.due <= now + 302);
        let loaded = load_reminders(&config);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].label, "Timer 5 min");
        // Non è ancora scaduto.
        assert!(take_due_reminders(&config, reminder.due - 1).is_empty());
        // Alla scadenza viene tolto dal file.
        let due = take_due_reminders(&config, reminder.due);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, reminder.id);
        assert!(load_reminders(&config).is_empty());
        assert!(!cancel_reminder(&config, "non-esiste"));
        let second = add_reminder(&config, &parse_reminder("sveglia 7:30").unwrap(), 10 * 60);
        assert!(cancel_reminder(&config, &second.id));
        assert!(load_reminders(&config).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unit_conversions_cover_main_units() {
        let text = |query: &str| parse_conversion(query).map(|value| value.text);
        assert_eq!(text("10 km in miglia").as_deref(), Some("10 km = 6.2137 miglia"));
        assert_eq!(text("10km in mi").as_deref(), Some("10 km = 6.2137 miglia"));
        assert_eq!(text("u 10km mi").as_deref(), Some("10 km = 6.2137 miglia"));
        assert_eq!(text("converti 5 kg in lb").as_deref(), Some("5 kg = 11.0231 libbre"));
        assert_eq!(text("72 f in c").as_deref(), Some("72 °F = 22.2222 °C"));
        assert_eq!(text("-40 f in c").as_deref(), Some("-40 °F = -40 °C"));
        assert_eq!(text("0 c in k").as_deref(), Some("0 °C = 273.15 K"));
        assert_eq!(text("1 gb in mb").as_deref(), Some("1 GB = 1024 MB"));
        assert_eq!(text("1 gb in kb").as_deref(), Some("1 GB = 1048576 KB"));
        assert_eq!(text("100 km/h in mph").as_deref(), Some("100 km/h = 62.1371 mph"));
        assert_eq!(text("1 h in min").as_deref(), Some("1 ore = 60 min"));
        assert_eq!(text("1,5 km in m").as_deref(), Some("1.5 km = 1500 m"));
        assert_eq!(text("10 in in cm").as_deref(), Some("10 pollici = 25.4 cm"));
        assert_eq!(text("1.5 m in cm").as_deref(), Some("1.5 m = 150 cm"));
        // Casi limite: unità sconosciute o di categorie diverse.
        assert_eq!(text("10 km in kg"), None);
        assert_eq!(text("10 xx in km"), None);
        assert_eq!(text("10 km"), None);
        assert_eq!(text("km in m"), None);
        assert_eq!(text("u 10"), None);
        assert_eq!(text(""), None);
    }

    #[test]
    fn hashes_match_known_vectors() {
        assert_eq!(hash_text(HashAlg::Md5, "abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hash_text(HashAlg::Md5, ""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            hash_text(HashAlg::Sha1, "abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_text(HashAlg::Sha1, ""),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            hash_text(HashAlg::Sha256, "abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_text(HashAlg::Sha256, ""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // Testo più lungo di un blocco (64 byte).
        assert_eq!(
            hash_text(HashAlg::Sha256, "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn streaming_hashers_match_one_shot_on_any_chunk_split() {
        let data: Vec<u8> = (0..300u32).map(|index| (index * 37 % 251) as u8).collect();
        let splits: [&[usize]; 3] = [
            &[1; 300],
            &[63, 64, 65, 1, 2, 127, 3, 100, 100],
            &[128, 64, 64, 44],
        ];
        for sizes in splits {
            let mut h_md5 = Md5::new();
            let mut h_sha1 = Sha1::new();
            let mut h_sha256 = Sha256::new();
            let mut offset = 0usize;
            for &size in sizes {
                if offset >= data.len() {
                    break;
                }
                let end = (offset + size).min(data.len());
                let part = &data[offset..end];
                h_md5.update(part);
                h_sha1.update(part);
                h_sha256.update(part);
                offset = end;
            }
            if offset < data.len() {
                let rest = &data[offset..];
                h_md5.update(rest);
                h_sha1.update(rest);
                h_sha256.update(rest);
            }
            assert_eq!(h_md5.finalize(), md5(&data));
            assert_eq!(h_sha1.finalize(), sha1(&data));
            assert_eq!(h_sha256.finalize(), sha256(&data));
        }
        // Anche il testo vuoto passa dal buffer a blocchi.
        assert_eq!(Md5::new().finalize(), md5(b""));
        assert_eq!(Sha1::new().finalize(), sha1(b""));
        assert_eq!(Sha256::new().finalize(), sha256(b""));
    }

    #[test]
    fn hash_file_streams_large_files_and_reports_clear_errors() {
        let dir = temp_dir("hash-stream");
        // Vettori noti per un milione di «a» (NIST).
        let big = dir.join("grande.txt");
        std::fs::write(&big, vec![b'a'; 1_000_000]).unwrap();
        assert_eq!(
            hash_file(&big, HashAlg::Md5).unwrap(),
            "7707d6ae4e027c70eea2a935c2296f21"
        );
        assert_eq!(
            hash_file(&big, HashAlg::Sha1).unwrap(),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
        assert_eq!(
            hash_file(&big, HashAlg::Sha256).unwrap(),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
        // File vuoto e file binario: stessi valori del calcolo in un colpo.
        let empty = dir.join("vuoto.bin");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(
            hash_file(&empty, HashAlg::Md5).unwrap(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            hash_file(&empty, HashAlg::Sha256).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let binary: Vec<u8> = (0..200u32).map(|index| (index * 91 % 256) as u8).collect();
        let file = dir.join("dati.bin");
        std::fs::write(&file, &binary).unwrap();
        assert_eq!(hash_file(&file, HashAlg::Md5).unwrap(), hex(&md5(&binary)));
        assert_eq!(hash_file(&file, HashAlg::Sha1).unwrap(), hex(&sha1(&binary)));
        assert_eq!(hash_file(&file, HashAlg::Sha256).unwrap(), hex(&sha256(&binary)));
        // Errori chiari: file che non c'è e percorso che non è un file leggibile.
        let missing = hash_file(&dir.join("manca.bin"), HashAlg::Md5).unwrap_err();
        assert!(missing.contains("File non trovato"), "{missing}");
        #[cfg(not(windows))]
        {
            let folder = hash_file(&dir, HashAlg::Md5).unwrap_err();
            assert!(folder.contains("non leggibile"), "{folder}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_tool_results_are_compact_and_copy_is_complete() {
        let root = json!({});
        let now = fixed_now();
        assert_eq!(one_line("ciao   mondo\nnuova riga", 12), "ciao mondo…");
        assert_eq!(one_line("corto", 12), "corto");

        let mut order = 0usize;
        let (items, _) = dynamic_items("password 128", &root, now, &mut order);
        assert!(items[0].title.chars().count() <= TOOL_TITLE_MAX);
        assert!(items[0].title.ends_with('…'));
        assert_eq!(items[0].copy.as_deref().unwrap().chars().count(), 128);

        let big = format!("{{\"testo\":\"{}\"}}", "parola ".repeat(200));
        let mut order = 0usize;
        let (items, _) = dynamic_items(&format!("json {big}"), &root, now, &mut order);
        assert!(items[0].title.chars().count() <= TOOL_TITLE_MAX);
        assert!(items[0].subtitle.chars().count() <= TOOL_SUBTITLE_MAX);
        assert!(!items[0].title.contains('\n'));
        assert!(!items[0].subtitle.contains('\n'));
        let full = items[0].copy.as_deref().unwrap();
        assert!(full.contains('\n'));
        assert!(full.chars().count() > 1000);

        let mut order = 0usize;
        let (items, _) = dynamic_items("md5 ciao", &root, now, &mut order);
        assert_eq!(items[0].title.chars().count(), 32);
        assert_eq!(items[0].copy.as_deref(), Some(items[0].title.as_str()));
    }

    #[test]
    fn hash_command_reads_text_and_files() {
        assert_eq!(
            parse_hash_command("md5 ciao"),
            Some((HashAlg::Md5, false, "ciao".to_owned()))
        );
        assert_eq!(
            parse_hash_command("sha256 file C:\\tmp\\a.txt"),
            Some((HashAlg::Sha256, true, "C:\\tmp\\a.txt".to_owned()))
        );
        assert_eq!(
            parse_hash_command("hash file \"/tmp/a b.txt\""),
            Some((HashAlg::Sha256, true, "/tmp/a b.txt".to_owned()))
        );
        assert_eq!(parse_hash_command("hash"), None);
        assert_eq!(parse_hash_command("md5 file "), None);
        let dir = temp_dir("hash");
        let file = dir.join("abc.txt");
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(
            hash_file(&file, HashAlg::Md5).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_file(&file, HashAlg::Sha1).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert!(hash_file(&dir.join("manca.txt"), HashAlg::Md5).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uuid_is_version_four_and_unique() {
        for _ in 0..20 {
            let id = uuid_v4();
            assert_eq!(id.len(), 36);
            assert_eq!(id.as_bytes()[14], b'4');
            assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
            assert!(id.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-'));
        }
        assert_ne!(uuid_v4(), uuid_v4());
    }

    #[test]
    fn password_options_and_generation() {
        assert_eq!(parse_password("password"), Some(PasswordOptions::default()));
        let options = parse_password("password 20 simboli").unwrap();
        assert_eq!(options.length, 20);
        assert!(options.symbols);
        assert!(options.uppercase && options.numbers);
        let only = parse_password("password 8 solo minuscole").unwrap();
        assert_eq!(only.length, 8);
        assert!(!only.uppercase && !only.numbers && !only.symbols);
        let no_symbols = parse_password("genera password 12 senza simboli").unwrap();
        assert!(!no_symbols.symbols);
        assert_eq!(parse_password("password 300").unwrap().length, 128);
        assert_eq!(parse_password("password 2").unwrap().length, 4);
        assert_eq!(parse_password("pass"), Some(PasswordOptions::default()));
        assert_eq!(parse_password("passwordx"), None);
        assert_eq!(parse_password("ciao"), None);

        for _ in 0..10 {
            let password = generate_password(&options);
            assert_eq!(password.chars().count(), 20);
            assert!(password.chars().any(|ch| ch.is_ascii_lowercase()));
            assert!(password.chars().any(|ch| ch.is_ascii_uppercase()));
            assert!(password.chars().any(|ch| ch.is_ascii_digit()));
            assert!(password.chars().any(|ch| PASSWORD_SYMBOLS.contains(ch)));
            assert!(password.chars().all(|ch| ch.is_ascii_alphanumeric() || PASSWORD_SYMBOLS.contains(ch)));
        }
        for _ in 0..10 {
            let password = generate_password(&only);
            assert_eq!(password.chars().count(), 8);
            assert!(password.chars().all(|ch| ch.is_ascii_lowercase()));
        }
        // Anche alla lunghezza minima c'è un carattere per ogni gruppo.
        let min = PasswordOptions {
            length: 4,
            uppercase: true,
            numbers: true,
            symbols: true,
        };
        let password = generate_password(&min);
        assert_eq!(password.chars().count(), 4);
        assert!(password.chars().any(|ch| ch.is_ascii_lowercase()));
        assert!(password.chars().any(|ch| ch.is_ascii_uppercase()));
        assert!(password.chars().any(|ch| ch.is_ascii_digit()));
        assert!(password.chars().any(|ch| PASSWORD_SYMBOLS.contains(ch)));
    }

    #[test]
    fn json_format_minify_and_errors() {
        let pretty = transform_json(JsonMode::Pretty, "{\"a\":1,\"b\":[1,2]}").unwrap();
        assert!(pretty.contains('\n'));
        let minified = transform_json(JsonMode::Minify, "{ \"a\" : 1 , \"b\" : [1, 2] }").unwrap();
        assert_eq!(minified, "{\"a\":1,\"b\":[1,2]}");
        let error = transform_json(JsonMode::Pretty, "{rotto").unwrap_err();
        assert!(error.starts_with("JSON non valido"));
        assert_eq!(
            parse_json_command("json {\"a\":1}"),
            Some((JsonMode::Pretty, "{\"a\":1}".to_owned()))
        );
        assert_eq!(
            parse_json_command("minifica json [1, 2]"),
            Some((JsonMode::Minify, "[1, 2]".to_owned()))
        );
        assert_eq!(
            parse_json_command("formatta json {}"),
            Some((JsonMode::Pretty, "{}".to_owned()))
        );
        assert_eq!(parse_json_command("json "), None);
        assert_eq!(parse_json_command("ciao"), None);
        // JSON incollato da un file con BOM.
        assert_eq!(
            transform_json(JsonMode::Minify, "\u{feff}{\"a\": 1}").unwrap(),
            "{\"a\":1}"
        );
    }

    #[test]
    fn dates_weekdays_and_differences() {
        let date = parse_date("12/03/2020").unwrap();
        assert_eq!(date_long_it(date), "giovedì 12 marzo 2020");
        assert_eq!(weekday_it(parse_date("2020-03-12").unwrap()), "giovedì");
        assert_eq!(weekday_it(parse_date("01/01/2024").unwrap()), "lunedì");
        assert_eq!(weekday_it(parse_date("12-03-2020").unwrap()), "giovedì");
        assert_eq!(parse_date("31/02/2020"), None);
        assert_eq!(parse_date("ciao"), None);
        assert_eq!(date_short_it(date), "12/03/2020");

        let diff = parse_date_diff("da 12/03/2020 a 23/12/2026").unwrap();
        assert_eq!(diff.days, 2477);
        assert_eq!(diff.text, "2477 giorni (353 settimane e 6 giorni)");
        assert_eq!(
            parse_date_diff("12/03/2020 - 13/03/2020").unwrap().text,
            "1 giorni"
        );
        assert_eq!(
            parse_date_diff("12/03/2020 12/03/2020").unwrap().text,
            "0 giorni (stesso giorno)"
        );
        assert_eq!(parse_date_diff("12/03/2020"), None);
        assert_eq!(parse_date_diff("ciao"), None);

        let (day, explicit) = day_of_week_date("che giorno era il 12/03/2020").unwrap();
        assert_eq!(day, date);
        assert!(explicit);
        let (day, explicit) = day_of_week_date("12/03/2020").unwrap();
        assert_eq!(day, date);
        assert!(!explicit);
        assert!(day_of_week_date("che giorno era il boh").is_none());
    }

    #[test]
    fn timestamps_and_current_time() {
        let input = parse_timestamp_text("timestamp 1700000000").unwrap();
        assert_eq!(input, TimestampInput::Unix(1_700_000_000));
        assert_eq!(
            parse_timestamp_text("1700000000"),
            Some(TimestampInput::Unix(1_700_000_000))
        );
        assert_eq!(
            parse_timestamp_text("timestamp 23/12/2026 14:30"),
            Some(TimestampInput::Date(
                NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
                14,
                30
            ))
        );
        assert_eq!(parse_timestamp_text("timestamp"), None);
        assert_eq!(parse_timestamp_text("timestamp ciao"), None);
        let text = timestamp_result(&TimestampInput::Unix(1_700_000_000)).unwrap();
        assert!(text.contains("14/11/2023 22:13:20 UTC"));
        let date = NaiveDate::from_ymd_opt(2023, 11, 14).unwrap();
        let expected = Local
            .with_ymd_and_hms(2023, 11, 14, 22, 13, 0)
            .single()
            .unwrap()
            .timestamp();
        let text = timestamp_result(&TimestampInput::Date(date, 22, 13)).unwrap();
        assert!(text.contains(&format!("timestamp Unix: {expected}")));
        assert!(text.starts_with("martedì 14 novembre 2023"));

        let now = fixed_now();
        assert_eq!(time_text(now), "10:00:00");
        assert_eq!(date_text(now), "mercoledì 23 dicembre 2026");
        assert!(time_trigger("che ore sono"));
        assert!(!time_trigger("ora di cena"));
        assert!(date_trigger("oggi"));
        assert!(!date_trigger("dati"));
    }

    #[test]
    fn processes_are_filtered_sorted_and_described() {
        let all = vec![
            ProcessInfo { pid: 1, name: "esplora".to_owned(), cpu: 1.0, memory_bytes: 50 * 1_048_576 },
            ProcessInfo { pid: 2, name: "chrome".to_owned(), cpu: 12.5, memory_bytes: 800 * 1_048_576 },
            ProcessInfo { pid: 3, name: "chrome helper".to_owned(), cpu: 0.5, memory_bytes: 100 * 1_048_576 },
            ProcessInfo { pid: 4, name: "notepad".to_owned(), cpu: 0.0, memory_bytes: 4 * 1_048_576 },
        ];
        let sorted = filter_processes(&all, None, 10);
        assert_eq!(sorted[0].pid, 2);
        assert_eq!(sorted[3].pid, 4);
        let limited = filter_processes(&all, None, 2);
        assert_eq!(limited.len(), 2);
        let chrome = filter_processes(&all, Some("CHROME"), 10);
        assert_eq!(chrome.len(), 2);
        assert_eq!(chrome[0].pid, 2);
        assert!(filter_processes(&all, Some("manca"), 10).is_empty());
        assert_eq!(format_memory(1024), "1 KB");
        assert_eq!(format_memory(5 * 1024 * 1024), "5 MB");
        assert_eq!(format_memory(2 * 1024 * 1024 * 1024), "2.0 GB");
        assert_eq!(parse_process_query("processi"), Some(ProcessQuery::List(None)));
        assert_eq!(
            parse_process_query("processo chrome"),
            Some(ProcessQuery::List(Some("chrome".to_owned())))
        );
        assert_eq!(
            parse_process_query("termina processo notepad"),
            Some(ProcessQuery::Kill("notepad".to_owned()))
        );
        assert_eq!(parse_process_query("ciao"), None);
        let items = process_list_items(&sorted, false);
        assert_eq!(items.len(), 4);
        assert!(items[0].subtitle.contains("CPU 12.5%"));
        assert!(items[0].subtitle.contains("RAM 800 MB"));
        let kill = process_list_items(&sorted, true);
        assert!(matches!(
            kill[0].action,
            crate::extensions::ExtensionItemAction::KillProcess { pid: 2, .. }
        ));
        assert!(kill[0].title.starts_with("Termina chrome"));
    }

    #[test]
    fn file_search_recent_and_config() {
        let dir = temp_dir("files");
        let sub = dir.join("Documenti");
        std::fs::create_dir_all(sub.join("tema")).unwrap();
        std::fs::write(sub.join("Relazione Finale.txt"), "x").unwrap();
        std::fs::write(sub.join("tema").join("relazione bozza.txt"), "x").unwrap();
        std::fs::write(sub.join("foto.png"), "x").unwrap();
        let folders = vec![dir.clone()];
        let found = search_files(&folders, "RELAZIONE", 10);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|path| path.ends_with("Relazione Finale.txt")));
        assert_eq!(search_files(&folders, "", 10).len(), 0);
        let recent = recent_files(&folders, 2);
        assert_eq!(recent.len(), 2);
        assert!(recent.iter().all(|(path, _)| path.is_file()));
        let items = file_list_items(&found, false);
        assert!(matches!(
            items[0].action,
            crate::extensions::ExtensionItemAction::OpenFile { .. }
        ));

        let mut root = json!({});
        assert_eq!(FilesConfig::raw_text(&root), "");
        FilesConfig::set_text(
            &mut root,
            &format!("{}; {}", sub.display(), dir.join("Altra").display()),
        );
        assert!(FilesConfig::raw_text(&root).contains(&sub.display().to_string()));
        let config = FilesConfig::from_root(&root);
        assert_eq!(config.folders.len(), 2);
        assert_eq!(config.folders[0], sub);
        let fallback = FilesConfig::from_root(&json!({}));
        assert!(!fallback.folders.is_empty());

        assert_eq!(parse_file_query("file recenti"), Some(FileQuery::Recent));
        assert_eq!(
            parse_file_query("file relazione"),
            Some(FileQuery::Search("relazione".to_owned()))
        );
        assert_eq!(
            parse_file_query("cerca file foto"),
            Some(FileQuery::Search("foto".to_owned()))
        );
        assert_eq!(parse_file_query("file "), None);
        assert_eq!(parse_file_query("ciao"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversion_handles_gradi_and_time() {
        let text = |query: &str| parse_conversion(query).map(|value| value.text);
        assert_eq!(text("25 gradi in fahrenheit").as_deref(), Some("25 °C = 77 °F"));
        assert_eq!(text("2 ore in minuti").as_deref(), Some("2 ore = 120 min"));
    }

    #[test]
    fn file_search_includes_folders() {
        let dir = temp_dir("files-folders");
        let sub = dir.join("Documenti");
        std::fs::create_dir_all(sub.join("relazione")).unwrap();
        std::fs::write(sub.join("foto.png"), "x").unwrap();
        let folders = vec![dir.clone()];
        let found = search_files(&folders, "relazione", 10);
        assert!(found.iter().any(|path| path.ends_with("relazione") && path.is_dir()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_write_command() {
        assert_eq!(
            parse_clipboard_write("copia negli appunti ciao mondo"),
            Some("ciao mondo".to_owned())
        );
        assert_eq!(
            parse_clipboard_write("scrivi negli appunti 123"),
            Some("123".to_owned())
        );
        assert_eq!(parse_clipboard_write("copia negli appunti "), None);
        assert_eq!(parse_clipboard_write("appunti"), None);
    }

    #[test]
    fn help_lists_commands_and_keywords() {
        let items = help_items();
        assert!(items.len() >= 20);
        let all: String = items
            .iter()
            .map(|item| match &item.action {
                crate::extensions::ExtensionItemAction::Copy { text } => text.clone(),
                _ => item.title.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "? · Aiuto",
            "timer 5 min",
            "t 5m",
            "sveglia 7:30",
            "u 10km mi",
            "72 f in c",
            "md5 testo",
            "uuid",
            "password 20 simboli",
            "minifica json",
            "che giorno era il 12/03/2020",
            "timestamp 1700000000",
            "termina <nome>",
            "file recenti",
            "copia negli appunti",
            "Parole chiave:",
        ] {
            assert!(all.contains(needle), "manca «{needle}» nell'aiuto");
        }
    }

    #[test]
    fn dynamic_items_cover_the_new_commands() {
        let root = json!({});
        let now = fixed_now();
        let run = |query: &str| {
            let mut order = 0usize;
            dynamic_items(query, &root, now, &mut order)
        };

        let (items, matched) = run("timer 5 min");
        assert!(matched);
        assert!(matches!(items[0].action, CmdAction::SetReminder { .. }));
        assert_eq!(items[0].title, "Timer 5 min");
        assert!(items[0].subtitle.contains("10:05"));

        let (items, matched) = run("t 5m");
        assert!(matched);
        assert_eq!(items[0].title, "Timer 5 min");

        let (items, _) = run("sveglia 7:30");
        assert_eq!(items[0].title, "Sveglia 07:30");
        assert!(items[0].subtitle.contains("domani") || items[0].subtitle.contains("07:30"));

        let (items, matched) = run("10 km in miglia");
        assert!(matched);
        assert_eq!(items[0].title, "10 km = 6.2137 miglia");
        assert_eq!(items[0].copy.as_deref(), Some("10 km = 6.2137 miglia"));

        let (items, _) = run("u 72f c");
        assert_eq!(items[0].title, "72 °F = 22.2222 °C");

        let (items, _) = run("hash ciao");
        assert_eq!(items.len(), 3);
        assert!(items[0].title.contains("md5") == false);
        assert_eq!(items[0].title, hash_text(HashAlg::Md5, "ciao"));

        let (items, _) = run("md5 ciao");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, hash_text(HashAlg::Md5, "ciao"));

        let (items, _) = run("hash file /tmp/a.txt");
        assert!(matches!(items[0].action, CmdAction::HashFile { .. }));

        let (items, _) = run("uuid");
        assert_eq!(items[0].title.len(), 36);
        assert!(matches!(items[0].action, CmdAction::CopyText { .. }));

        let (items, _) = run("password 20 simboli");
        assert_eq!(items[0].title.chars().count(), 20);
        assert!(items[0].subtitle.contains("simboli"));

        let (items, _) = run("json {\"a\":1}");
        assert!(items[0].title.contains("JSON formattato"));
        assert!(items[0].copy.as_deref().unwrap().contains('\n'));

        let (items, _) = run("minifica json { \"a\" : 1 }");
        assert_eq!(items[0].copy.as_deref(), Some("{\"a\":1}"));

        let (items, _) = run("json {rotto");
        assert_eq!(items[0].title, "JSON non valido");

        let (items, _) = run("ora");
        assert_eq!(items[0].title, "10:00:00");
        let (items, _) = run("oggi");
        assert_eq!(items[0].title, "mercoledì 23 dicembre 2026");

        let (items, _) = run("che giorno era il 12/03/2020");
        assert_eq!(items[0].title, "giovedì 12 marzo 2020");

        let (items, _) = run("da 12/03/2020 a 23/12/2026");
        assert_eq!(items[0].title, "2477 giorni (353 settimane e 6 giorni)");

        let (items, _) = run("timestamp 1700000000");
        assert!(items[0].title.contains("14/11/2023 22:13:20 UTC"));

        let (items, _) = run("processi");
        assert!(matches!(items[0].action, CmdAction::ListProcesses { filter: None, kill: false }));
        let (items, _) = run("termina notepad");
        assert!(matches!(items[0].action, CmdAction::ListProcesses { kill: true, .. }));

        let (items, _) = run("file recenti");
        assert!(matches!(items[0].action, CmdAction::RecentFiles));
        let (items, _) = run("file relazione");
        assert!(matches!(items[0].action, CmdAction::SearchFiles { .. }));

        let (items, _) = run("copia negli appunti ciao");
        assert_eq!(items[0].copy.as_deref(), Some("ciao"));

        let (items, matched) = run("ciao");
        assert!(items.is_empty());
        assert!(!matched);
    }

    #[test]
    fn unicode_case_changes_never_panic_the_parsers() {
        // Caratteri la cui minuscola ha una lunghezza diversa: prima facevano
        // tagliare il testo a metà carattere.
        assert_eq!(parse_conversion("10 km ẞ in mi"), None);
        assert_eq!(parse_conversion("10 ẞİ in mi"), None);
        assert_eq!(parse_conversion("10 km in ẞ"), None);
        assert_eq!(parse_conversion("10 km ǅ in mi"), None);
        let mut order = 0usize;
        let (_, matched) = dynamic_items("10 km ẞ in mi", &json!({}), fixed_now(), &mut order);
        assert!(!matched);
        assert_eq!(parse_reminder("timer 5 min ẞ"), None);
        assert_eq!(parse_password("password ẞ"), parse_password("password"));
        assert_eq!(parse_hash_command("md5 ẞ"), Some((HashAlg::Md5, false, "ẞ".to_owned())));
        assert_eq!(parse_file_query("file ẞ"), Some(FileQuery::Search("ẞ".to_owned())));
    }

    #[test]
    fn conversions_read_degree_signs_and_plain_symbols() {
        let text = |query: &str| parse_conversion(query).map(|value| value.text);
        assert_eq!(text("10 °C in °F").as_deref(), Some("10 °C = 50 °F"));
        assert_eq!(text("-40°C in °F").as_deref(), Some("-40 °C = -40 °F"));
        assert_eq!(text("10 °c in k").as_deref(), Some("10 °C = 283.15 K"));
        assert_eq!(
            text("10 celsius in fahrenheit").as_deref(),
            Some("10 °C = 50 °F")
        );
        assert_eq!(text("+5 km in m").as_deref(), Some("5 km = 5000 m"));
        assert_eq!(text("10 km ẞ 20 km in mi"), None);
    }

    #[test]
    fn reminder_ids_are_unique_and_extremes_do_not_overflow() {
        let make = |id: &str, due: i64| Reminder {
            id: id.to_owned(),
            kind: ReminderKind::Timer,
            label: "Timer".to_owned(),
            due,
        };
        let existing = vec![make("100-1", 100), make("100-3", 100)];
        assert_eq!(next_reminder_id(100, &existing), "100-4");
        assert_eq!(next_reminder_id(100, &[]), "100-1");
        assert_eq!(make("x", i64::MIN).remaining(0), "tra 1 s");
        assert_eq!(make("x", i64::MAX).remaining(0).starts_with("tra "), true);
        let _ = make("x", i64::MAX).due_time();
        let _ = make("x", i64::MIN).due_time();
        assert_eq!(
            parse_timestamp_text("timestamp 23/12/2026 25:00"),
            None
        );
        assert_eq!(parse_timestamp_text("timestamp 23/12/2026 boh"), None);
        assert_eq!(
            parse_timestamp_text("timestamp 23/12/2026"),
            Some(TimestampInput::Date(
                NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
                0,
                0
            ))
        );
        assert_eq!(parse_date("01/01/0000"), None);
        assert_eq!(parse_date("31/12/9999").is_some(), true);
        assert_eq!(timestamp_result(&TimestampInput::Unix(i64::MAX)), None);
        assert_eq!(timestamp_result(&TimestampInput::Unix(i64::MIN)), None);
        let last = parse_date("31/12/9999").unwrap();
        assert!(timestamp_result(&TimestampInput::Date(last, 23, 59)).is_some());
    }

    #[test]
    fn overdue_reminders_are_taken_once_and_survivors_stay() {
        let dir = temp_dir("due-once");
        let config = dir.join("dock.json");
        let make = |id: &str, kind: ReminderKind, label: &str, due: i64| Reminder {
            id: id.to_owned(),
            kind,
            label: label.to_owned(),
            due,
        };
        save_reminders(
            &config,
            &[
                make("a", ReminderKind::Timer, "Timer A", 100),
                make("b", ReminderKind::Alarm, "Sveglia B", 100),
                make("c", ReminderKind::Timer, "Timer C", 500),
            ],
        );
        // All'avvio (o a un controllo qualunque) gli scaduti escono una volta
        // sola e il file li perde prima dell'avviso.
        let first = take_due_reminders(&config, 200);
        let ids: Vec<&str> = first.iter().map(|reminder| reminder.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b"]);
        assert!(take_due_reminders(&config, 200).is_empty());
        let left = load_reminders(&config);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "c");
        // Il terzo scade dopo: un solo avviso anche per lui.
        let later = take_due_reminders(&config, 600);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].id, "c");
        assert!(take_due_reminders(&config, 600).is_empty());
        assert!(load_reminders(&config).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_checks_never_duplicate_a_reminder() {
        use std::sync::{Arc, Barrier};
        let dir = temp_dir("due-race");
        let config = dir.join("dock.json");
        let reminders: Vec<Reminder> = (0..40)
            .map(|index| Reminder {
                id: format!("r{index}"),
                kind: ReminderKind::Timer,
                label: format!("Timer {index}"),
                due: 10,
            })
            .collect();
        save_reminders(&config, &reminders);
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let config = config.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                take_due_reminders(&config, 100)
            }));
        }
        let mut ids: Vec<String> = Vec::new();
        for handle in handles {
            ids.extend(handle.join().unwrap().into_iter().map(|reminder| reminder.id));
        }
        ids.sort();
        let total = ids.len();
        ids.dedup();
        assert_eq!(total, 40, "ogni timer scaduto va avvisato una volta");
        assert_eq!(ids.len(), 40, "nessun timer avvisato due volte");
        assert!(load_reminders(&config).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_config_fixes_broken_sections_instead_of_panicking() {
        let mut root = json!({"files": "rotto"});
        FilesConfig::set_text(&mut root, "/tmp/uno");
        assert_eq!(FilesConfig::from_root(&root).folders.len(), 1);
        let mut root = json!({"files": null});
        FilesConfig::set_text(&mut root, "");
        assert_eq!(root["files"]["folders"], json!([]));
    }
}

