//! Dati che la barra mostra: ora, batteria, musica, meteo, appunti.
//!
//! Un solo thread raccoglie tutto e manda uno [`Snapshot`] all'interfaccia:
//! disegnare non deve mai aspettare un processo o la rete. Le fonti sono quelle
//! di sistema già usate dal dock Python (`playerctl`, `xclip`, sysfs,
//! Open-Meteo): se mancano, lo snapshot lo dice invece di restare vuoto.

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike};
use serde_json::Value;

/// Separatore usato nel formato di `playerctl` (come il dock Python).
const SEPARATOR: char = '\x1f';
#[cfg(not(target_os = "windows"))]
const MUSIC_FORMAT: &str = "{{status}}\x1f{{artist}}\x1f{{title}}\x1f{{album}}\x1f{{position}}\x1f{{mpris:length}}\x1f{{mpris:artUrl}}";
/// La copertina si tiene a 128 px: si disegna al massimo a 96.
const ART_SIZE: u32 = 128;
const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
const GEOCODE_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
/// Quanti testi diversi restano nella scheda Appunti.
pub const CLIPBOARD_HISTORY: usize = 6;

const WEEKDAYS: [&str; 7] = [
    "lunedì",
    "martedì",
    "mercoledì",
    "giovedì",
    "venerdì",
    "sabato",
    "domenica",
];
const MONTHS: [&str; 12] = [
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

// ---------------------------------------------------------------- stato

#[derive(Clone, Default, Debug)]
pub struct Music {
    pub active: bool,
    pub status: String,
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Posizione e durata in secondi (0 quando il player non le fornisce).
    pub position: f64,
    pub duration: f64,
    /// Indirizzo della copertina: `file://…` oppure `http(s)://…`.
    pub art: String,
    /// Perché la copertina non c'è, quando il lettore dice che ci sarebbe.
    pub art_error: String,
    /// Perché non c'è musica: playerctl assente, nessun player, errore.
    pub message: String,
}

/// Copertina già decodificata e ridotta, pronta per la texture.
#[derive(Debug)]
pub struct Artwork {
    pub key: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Music {
    pub fn playing(&self) -> bool {
        self.status == "Playing"
    }

    /// Quanta parte della traccia è passata, da 0 a 1.
    pub fn progress(&self) -> Option<f32> {
        if self.duration <= 0.5 {
            return None;
        }
        Some((self.position / self.duration).clamp(0.0, 1.0) as f32)
    }

    /// «1:23 / 3:45», vuoto quando il player non dice la durata.
    pub fn time_text(&self) -> String {
        if self.duration <= 0.5 {
            return String::new();
        }
        format!("{} / {}", clock(self.position), clock(self.duration))
    }

    pub fn line(&self) -> String {
        match (self.artist.is_empty(), self.title.is_empty()) {
            (true, true) => self.message.clone(),
            (true, false) => self.title.clone(),
            (false, true) => self.artist.clone(),
            _ => format!("{} — {}", self.artist, self.title),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub city: String,
    pub temperature: f64,
    pub label: String,
    pub icon: String,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub units: String,
    pub updated: String,
    pub error: String,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            city: String::new(),
            temperature: 0.0,
            label: "—".to_owned(),
            icon: "cloud".to_owned(),
            minimum: None,
            maximum: None,
            units: "metric".to_owned(),
            updated: String::new(),
            error: String::new(),
        }
    }
}

impl Weather {
    pub fn unit_symbol(&self) -> &'static str {
        if self.units == "imperial" {
            "°F"
        } else {
            "°C"
        }
    }

    pub fn temperature_text(&self) -> String {
        format!("{}{}", self.temperature.round() as i64, self.unit_symbol())
    }

    pub fn range_text(&self) -> String {
        match (self.minimum, self.maximum) {
            (Some(min), Some(max)) => {
                format!("min {}° · max {}°", min.round() as i64, max.round() as i64)
            }
            _ => String::new(),
        }
    }
}

/// Stato del computer: CPU, memoria, disco, rete.
#[derive(Clone, Debug)]
pub struct System {
    /// Percentuale di CPU occupata (0–100).
    pub cpu: f32,
    pub ram_used: u64,
    pub ram_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    /// Byte al secondo andati e venuti dall'ultima lettura.
    pub down: u64,
    pub up: u64,
    pub temperature: Option<f32>,
    pub updated: String,
}

impl Default for System {
    fn default() -> Self {
        Self {
            cpu: 0.0,
            ram_used: 0,
            ram_total: 0,
            disk_used: 0,
            disk_total: 0,
            down: 0,
            up: 0,
            temperature: None,
            updated: String::new(),
        }
    }
}

impl System {
    pub fn ram_used_text(&self) -> String {
        format!("{} / {}", bytes_text(self.ram_used), bytes_text(self.ram_total))
    }

    /// Da 0 a 1: quanto della memoria è occupata.
    pub fn ram_fraction(&self) -> f32 {
        if self.ram_total == 0 {
            return 0.0;
        }
        (self.ram_used as f64 / self.ram_total as f64).clamp(0.0, 1.0) as f32
    }

    pub fn disk_free_text(&self) -> String {
        bytes_text(self.disk_total.saturating_sub(self.disk_used))
    }

    /// Da 0 a 1: quanto del disco è occupato.
    pub fn disk_fraction(&self) -> f32 {
        if self.disk_total == 0 {
            return 0.0;
        }
        (self.disk_used as f64 / self.disk_total as f64).clamp(0.0, 1.0) as f32
    }

    pub fn network_text(&self) -> String {
        format!("↓ {} · ↑ {}", rate_text(self.down), rate_text(self.up))
    }

    pub fn temperature_text(&self) -> String {
        match self.temperature {
            Some(value) => format!("{}°C", value.round() as i64),
            None => "—".to_owned(),
        }
    }

    /// Riga della pillola chiusa.
    pub fn line(&self) -> String {
        if self.ram_total == 0 {
            return "Statistiche non disponibili".to_owned();
        }
        format!(
            "CPU {:.0}% · RAM {} · {}",
            self.cpu,
            bytes_text(self.ram_used),
            self.network_text()
        )
    }
}

/// «512 MB», «1,4 GB»: unità leggibili con la virgola italiana.
pub fn bytes_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{} {}", value.round() as u64, UNITS[unit]);
    }
    format!("{:.1} {}", value, UNITS[unit]).replace('.', ",")
}

/// Byte al secondo in «1,2 MB/s».
pub fn rate_text(bytes_per_second: u64) -> String {
    format!("{}/s", bytes_text(bytes_per_second))
}

/// Tutto ciò che serve a disegnare la barra in un colpo solo.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub time: String,
    pub date: String,
    pub battery: Option<u8>,
    pub charging: bool,
    pub music: Music,
    pub weather: Weather,
    pub system: System,
    pub clipboard: Vec<String>,
    /// Copertina del brano in ascolto, uguale per tutte le copie dello snapshot.
    pub art: Option<Arc<Artwork>>,
}

impl Default for Snapshot {
    fn default() -> Self {
        let now = Local::now();
        Self {
            time: format_time(now.hour(), now.minute()),
            date: format_date(now.weekday().num_days_from_monday(), now.day(), now.month()),
            battery: None,
            charging: false,
            music: Music::default(),
            weather: Weather::default(),
            system: System::default(),
            clipboard: Vec::new(),
            art: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WeatherSettings {
    pub city: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub units: String,
    pub refresh: Duration,
}

impl Default for WeatherSettings {
    fn default() -> Self {
        Self {
            city: String::new(),
            latitude: None,
            longitude: None,
            units: "metric".to_owned(),
            refresh: Duration::from_secs(900),
        }
    }
}

impl WeatherSettings {
    pub fn from_value(root: &Value) -> Self {
        let mut settings = Self::default();
        let Some(weather) = root.get("weather").and_then(Value::as_object) else {
            return settings;
        };
        if let Some(city) = weather.get("city").and_then(Value::as_str) {
            settings.city = city.trim().to_owned();
        }
        settings.latitude = weather.get("latitude").and_then(Value::as_f64);
        settings.longitude = weather.get("longitude").and_then(Value::as_f64);
        if let Some(units) = weather.get("units").and_then(Value::as_str) {
            if units == "imperial" {
                settings.units = "imperial".to_owned();
            }
        }
        if let Some(minutes) = weather.get("refresh_minutes").and_then(Value::as_u64) {
            settings.refresh = Duration::from_secs(minutes.clamp(5, 240) * 60);
        }
        settings
    }
}

// ---------------------------------------------------------------- formattazione

pub fn format_time(hour: u32, minute: u32) -> String {
    format!("{hour:02}:{minute:02}")
}

/// «lunedì 29 novembre»: niente locale di sistema, le parole sono qui.
pub fn format_date(weekday: u32, day: u32, month: u32) -> String {
    let weekday = WEEKDAYS[(weekday as usize).min(6)];
    let month = MONTHS[((month.max(1) - 1) as usize).min(11)];
    format!("{weekday} {day} {month}")
}

// ---------------------------------------------------------------- musica

/// Trasforma l'uscita di `playerctl metadata --format` in uno stato.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn parse_music(text: &str) -> Music {
    if text.trim().is_empty() {
        return Music {
            message: "Nessun player attivo".to_owned(),
            ..Music::default()
        };
    }
    let mut parts: Vec<&str> = text.trim_end_matches('\n').split(SEPARATOR).collect();
    while parts.len() < 7 {
        parts.push("");
    }
    let status = parts[0].trim().to_owned();
    let artist = parts[1].trim().to_owned();
    let title = parts[2].trim().to_owned();
    let album = parts[3].trim().to_owned();
    // playerctl dà posizione e durata in microsecondi.
    let position = parts[4].trim().parse::<f64>().unwrap_or(0.0) / 1_000_000.0;
    let duration = parts[5].trim().parse::<f64>().unwrap_or(0.0) / 1_000_000.0;
    let art = parts[6].trim().to_owned();
    let active = !title.is_empty() || !artist.is_empty();
    Music {
        active,
        status: if status.is_empty() {
            "stopped".to_owned()
        } else {
            status
        },
        artist,
        title,
        album,
        position,
        duration,
        art,
        art_error: String::new(),
        message: if active {
            String::new()
        } else {
            "Nessun player attivo".to_owned()
        },
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program).args(args).output();
    match output {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).to_string())
        }
        Ok(output) => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{program} non è installato"))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// JSON dei controlli media di Windows (SMTC) in uno stato.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_smtc(text: &str) -> Music {
    let value: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    let field = |key: &str| -> String {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let title = field("title");
    let artist = field("artist");
    if title.is_empty() && artist.is_empty() {
        return Music {
            message: "Nessun lettore attivo".to_owned(),
            ..Music::default()
        };
    }
    let number = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    Music {
        active: true,
        status: match field("status").as_str() {
            "Playing" => "Playing",
            "Paused" => "Paused",
            _ => "Stopped",
        }
        .to_owned(),
        artist,
        title,
        album: field("album"),
        position: number("position"),
        duration: number("duration"),
        art: field("art"),
        art_error: field("artError"),
        message: String::new(),
    }
}

#[cfg(not(target_os = "windows"))]
fn read_music() -> Music {
    match run("playerctl", &["metadata", "--format", MUSIC_FORMAT]) {
        Ok(text) => parse_music(&text),
        Err(error) => {
            let message = if error.contains("non è installato") {
                "Installa playerctl per i controlli musicali".to_owned()
            } else if error.is_empty() {
                "Nessun player attivo".to_owned()
            } else {
                error
            };
            Music {
                message,
                ..Music::default()
            }
        }
    }
}

/// Salta al secondo indicato del brano in corso.
#[cfg(target_os = "windows")]
pub fn music_seek(seconds: f64) {
    std::thread::spawn(move || crate::media_windows::seek(seconds));
}

#[cfg(not(target_os = "windows"))]
pub fn music_seek(seconds: f64) {
    std::thread::spawn(move || {
        let position = format!("{:.3}", seconds.max(0.0));
        let _ = run("playerctl", &["position", position.as_str()]);
    });
}

/// Comandi di riproduzione: `play-pause`, `next`, `previous`.
#[cfg(target_os = "windows")]
pub fn music_command(action: &str) {
    let action = action.to_owned();
    std::thread::spawn(move || crate::media_windows::command(&action));
}

/// Su Windows c'è PowerShell, non `playerctl`: il suggerimento cambia.
#[cfg(target_os = "windows")]
pub fn controls_hint() -> &'static str {
    "nessun lettore attivo"
}

#[cfg(not(target_os = "windows"))]
pub fn controls_hint() -> &'static str {
    "playerctl per i controlli"
}

#[cfg(not(target_os = "windows"))]
pub fn music_command(action: &str) {
    let action = action.to_owned();
    std::thread::spawn(move || {
        let _ = run("playerctl", &[action.as_str()]);
    });
}

// ---------------------------------------------------------------- batteria

/// Percentuale della batteria e stato di carica, da sysfs su Linux.
pub fn read_battery(root: &Path) -> (Option<u8>, bool) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return (None, false);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("BAT") {
            continue;
        }
        let capacity = std::fs::read_to_string(path.join("capacity"))
            .ok()
            .and_then(|text| text.trim().parse::<u8>().ok());
        if let Some(capacity) = capacity {
            let status = std::fs::read_to_string(path.join("status")).unwrap_or_default();
            return (Some(capacity.min(100)), status.trim() == "Charging");
        }
    }
    (None, false)
}

// ---------------------------------------------------------------- appunti

fn clipboard_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let wayland = std::env::var("WAYLAND_DISPLAY").is_ok();
        let text = if wayland {
            run("wl-paste", &["-n"]).ok()
        } else {
            run("xclip", &["-selection", "clipboard", "-o"]).ok()
        };
        return text.filter(|value| !value.trim().is_empty());
    }
    #[cfg(target_os = "windows")]
    {
        // Lettura nativa: niente processo PowerShell a ogni giro.
        return crate::native::clipboard_text();
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    None
}

/// Aggiunge un testo alla cronologia tenendola corta e senza duplicati.
pub fn push_clipboard(history: &mut Vec<String>, text: &str) {
    let clean = text.trim();
    if clean.is_empty() {
        return;
    }
    let trimmed: String = clean.chars().take(400).collect();
    history.retain(|entry| entry != &trimmed);
    history.insert(0, trimmed);
    history.truncate(CLIPBOARD_HISTORY);
}

// ---------------------------------------------------------------- meteo

/// Etichetta e icona per un codice WMO (i più comuni).
pub fn describe(code: i64, is_day: bool) -> (&'static str, &'static str) {
    let (label, icon) = match code {
        0 => ("Sereno", "sun"),
        1 => ("Prevalentemente sereno", "sun"),
        2 => ("Parzialmente nuvoloso", "cloud"),
        3 => ("Nuvoloso", "cloud"),
        45 | 48 => ("Nebbia", "fog"),
        51 | 53 | 55 | 56 | 57 => ("Pioviggine", "rain"),
        61 | 63 | 65 | 66 | 67 => ("Pioggia", "rain"),
        71 | 73 | 75 | 77 => ("Neve", "snow"),
        80 | 81 | 82 => ("Rovesci", "rain"),
        85 | 86 => ("Rovesci di neve", "snow"),
        95 | 96 | 99 => ("Temporale", "storm"),
        _ => ("—", "cloud"),
    };
    if !is_day && icon == "sun" {
        (label, "moon")
    } else {
        (label, icon)
    }
}

pub fn geocode_url(city: &str) -> String {
    let name: String = city
        .chars()
        .map(|c| if c == ' ' { '+' } else { c })
        .collect();
    format!("{GEOCODE_URL}?name={name}&count=1&language=it&format=json")
}

pub fn forecast_url(latitude: f64, longitude: f64, units: &str) -> String {
    let mut url = format!(
        "{FORECAST_URL}?latitude={latitude:.4}&longitude={longitude:.4}\
         &current=temperature_2m,apparent_temperature,is_day,weather_code,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1"
    );
    if units == "imperial" {
        url.push_str("&temperature_unit=fahrenheit&wind_speed_unit=mph");
    }
    url
}

fn first_float(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Array(items)) => items.first().and_then(Value::as_f64),
        Some(Value::Number(number)) => number.as_f64(),
        _ => None,
    }
}

pub fn parse_geocode(payload: &Value) -> Option<(f64, f64, String)> {
    let first = payload.get("results")?.as_array()?.first()?;
    let latitude = first.get("latitude")?.as_f64()?;
    let longitude = first.get("longitude")?.as_f64()?;
    let name = first
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some((latitude, longitude, name))
}

pub fn parse_weather(payload: &Value, units: &str, city: &str, updated: &str) -> Weather {
    let mut weather = Weather {
        city: city.to_owned(),
        units: units.to_owned(),
        updated: updated.to_owned(),
        ..Weather::default()
    };
    let Some(current) = payload.get("current").and_then(Value::as_object) else {
        weather.error = "Meteo non disponibile.".to_owned();
        return weather;
    };
    let Some(temperature) = current.get("temperature_2m").and_then(Value::as_f64) else {
        weather.error = "Meteo non disponibile.".to_owned();
        return weather;
    };
    weather.temperature = temperature;
    let code = current
        .get("weather_code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let is_day = current
        .get("is_day")
        .and_then(Value::as_i64)
        .map(|value| value != 0)
        .unwrap_or(true);
    let (label, icon) = describe(code, is_day);
    weather.label = label.to_owned();
    weather.icon = icon.to_owned();
    let daily = payload.get("daily");
    weather.minimum = first_float(daily.and_then(|value| value.get("temperature_2m_min")));
    weather.maximum = first_float(daily.and_then(|value| value.get("temperature_2m_max")));
    weather
}

fn fetch_weather(settings: &WeatherSettings, resolved: &mut Option<(f64, f64, String)>) -> Weather {
    let updated = Local::now().format("%H:%M").to_string();
    let (latitude, longitude, city) = match (resolved.clone(), settings.latitude, settings.longitude) {
        (Some(cached), _, _) => cached,
        (None, Some(latitude), Some(longitude)) => {
            let city = if settings.city.is_empty() {
                "NOKK".to_owned()
            } else {
                settings.city.clone()
            };
            *resolved = Some((latitude, longitude, city.clone()));
            (latitude, longitude, city)
        }
        _ if !settings.city.is_empty() => {
            match crate::api::http_json(&geocode_url(&settings.city), Duration::from_secs(12))
                .ok()
                .and_then(|payload| parse_geocode(&payload))
            {
                Some((latitude, longitude, name)) => {
                    *resolved = Some((latitude, longitude, name.clone()));
                    (latitude, longitude, name)
                }
                None => {
                    return Weather {
                        city: settings.city.clone(),
                        updated,
                        error: format!("Città «{}» non trovata.", settings.city),
                        ..Weather::default()
                    };
                }
            }
        }
        _ => {
            return Weather {
                updated,
                error: "Indica la città in dock.json (weather.city).".to_owned(),
                ..Weather::default()
            };
        }
    };
    let url = forecast_url(latitude, longitude, &settings.units);
    match crate::api::http_json(&url, Duration::from_secs(12)) {
        Ok(payload) => parse_weather(&payload, &settings.units, &city, &updated),
        Err(error) => Weather {
            city,
            updated,
            error,
            ..Weather::default()
        },
    }
}

/// Secondi in «m:ss».
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

// ---------------------------------------------------------------- copertina

/// `%20` e simili negli indirizzi `file://` di playerctl.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[index + 1..index + 3], 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Legge la copertina del brano: file locale oppure URL, poi la riduce a 128 px.
/// L'errore dice perché non c'è, così il dock lo può mostrare.
pub fn load_artwork(url: &str) -> Result<Arc<Artwork>, String> {
    if url.is_empty() {
        return Err("nessuna copertina dal lettore".to_owned());
    }
    let bytes = if let Some(path) = url.strip_prefix("file://") {
        std::fs::read(percent_decode(path)).map_err(|error| format!("file non leggibile: {error}"))?
    } else if url.starts_with("http://") || url.starts_with("https://") {
        crate::api::http_bytes(url, Duration::from_secs(8))
            .map_err(|error| format!("download non riuscito: {error}"))?
    } else {
        return Err("indirizzo della copertina non riconosciuto".to_owned());
    };
    let image = image::load_from_memory(&bytes)
        .map_err(|error| format!("immagine non leggibile: {error}"))?
        .to_rgba8();
    let (width, height) = (image.width(), image.height());
    let picture = if width > ART_SIZE || height > ART_SIZE {
        image::imageops::resize(&image, ART_SIZE, ART_SIZE, image::imageops::FilterType::Lanczos3)
    } else {
        image.clone()
    };
    Ok(Arc::new(Artwork {
        key: url.to_owned(),
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
    }))
}

// ------------------------------------------------------- copertina di riserva

/// Ricerca della copertina per artista e titolo, quando il player non ne dà
/// una leggibile. Non è un lusso: i controlli media di Windows espongono un
/// flusso WinRT che PowerShell a volte non riesce a convertire.
const COVER_SEARCH_URL: &str = "https://itunes.apple.com/search";

pub fn cover_search_url(term: &str) -> Option<String> {
    let term = term.trim();
    if term.is_empty() {
        return None;
    }
    Some(format!(
        "{COVER_SEARCH_URL}?term={}&media=music&limit=8",
        encode_term(term)
    ))
}

/// Percent-encoding dei byte UTF-8: «è» diventa `%C3%A8`, lo spazio `%20`.
fn encode_term(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Deezer: stessa idea, ma trova anche catalogo italiano che iTunes non ha.
const DEEZER_SEARCH_URL: &str = "https://api.deezer.com/search";

pub fn deezer_search_url(term: &str) -> Option<String> {
    let term = term.trim();
    if term.is_empty() {
        return None;
    }
    Some(format!(
        "{DEEZER_SEARCH_URL}?q={}&limit=8",
        encode_term(term)
    ))
}

/// Titolo senza parentesi e senza code tipo «- Inedito»: è così che sta nei
/// cataloghi, e con la coda la ricerca spesso non trova niente.
pub fn clean_title(title: &str) -> String {
    let mut kept = String::new();
    let mut depth = 0usize;
    for letter in title.chars() {
        match letter {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => kept.push(letter),
            _ => {}
        }
    }
    let kept = match kept.split_once(" - ") {
        Some((head, _)) => head.to_owned(),
        None => kept,
    };
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Termini da provare, dal più stretto al più largo.
pub fn search_terms(artist: &str, title: &str) -> Vec<String> {
    let clean = clean_title(title);
    let mut terms: Vec<String> = Vec::new();
    for text in [title, clean.as_str()] {
        let term = format!("{} {}", artist.trim(), text.trim());
        let term = term.trim().to_owned();
        if !term.is_empty() && !terms.contains(&term) {
            terms.push(term);
        }
    }
    if !clean.is_empty() && !terms.contains(&clean) {
        terms.push(clean);
    }
    terms
}

/// Copertina a 500 px della prima risposta che è davvero quel brano.
pub fn parse_deezer_cover(payload: &Value, artist: &str, title: &str) -> Option<String> {
    let tracks = payload.get("data")?.as_array()?;
    tracks.iter().find_map(|track| {
        let got_title = track.get("title").and_then(Value::as_str).unwrap_or("");
        let got_artist = track
            .get("artist")
            .and_then(|artist| artist.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !same_track(artist, title, got_artist, got_title) {
            return None;
        }
        let cover = track.get("album")?.get("cover_big")?.as_str()?.trim();
        if cover.is_empty() {
            return None;
        }
        Some(cover.to_owned())
    })
}

/// Copertina a 600 px della prima risposta che è davvero quel brano.
pub fn parse_cover_url(payload: &Value, artist: &str, title: &str) -> Option<String> {
    let tracks = payload.get("results")?.as_array()?;
    tracks.iter().find_map(|track| {
        let got_title = track.get("trackName").and_then(Value::as_str).unwrap_or("");
        let got_artist = track.get("artistName").and_then(Value::as_str).unwrap_or("");
        if !same_track(artist, title, got_artist, got_title) {
            return None;
        }
        let url = track.get("artworkUrl100")?.as_str()?;
        Some(url.replace("100x100", "600x600"))
    })
}

/// Parole di un testo, minuscole e senza punteggiatura: «Bang Bang (feat. X)»
/// diventa `bang bang feat x`.
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for letter in text.chars() {
        if letter.is_alphanumeric() {
            current.extend(letter.to_lowercase());
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn covers(want: &[String], got: &[String]) -> bool {
    if want.is_empty() {
        return false;
    }
    // Una parola sola deve combaciare per intero: «Tedesca» non è «Auto tedesca»,
    // mentre «Bang Bang» sta dentro «Bang Bang (feat. X)» e va bene.
    if want.len() == 1 && got.len() != 1 {
        return false;
    }
    want.iter().all(|word| got.contains(word))
}

/// Vero quando artista e titolo trovati corrispondono a quelli in ascolto:
/// meglio nessuna copertina che quella di un'altra canzone.
pub fn same_track(want_artist: &str, want_title: &str, got_artist: &str, got_title: &str) -> bool {
    let want_title = words(want_title);
    let got_title = words(got_title);
    if want_title.is_empty() || got_title.is_empty() {
        return false;
    }
    let title_ok = covers(&want_title, &got_title) || covers(&got_title, &want_title);
    if !title_ok {
        return false;
    }
    let want_artist = words(want_artist);
    let got_artist = words(got_artist);
    if want_artist.is_empty() || got_artist.is_empty() {
        return true;
    }
    covers(&want_artist, &got_artist) || covers(&got_artist, &want_artist)
}

/// Dove sta la copertina mentre i brani si susseguono.
#[derive(Default)]
struct CoverState {
    /// Indirizzo dell'ultima copertina provata e quella già decodificata.
    key: String,
    art: Option<Arc<Artwork>>,
    /// Traccia per cui si è cercata una copertina, e quella trovata.
    search_key: String,
    search_url: Option<String>,
    searching: bool,
    /// La ricerca per questa traccia è già tornata (anche senza nulla).
    searched: bool,
}

/// Cerca la copertina: prima Deezer (trova anche il catalogo italiano che
/// iTunes non ha), poi iTunes. Va chiamata da un thread: usa la rete.
pub fn search_cover(artist: &str, title: &str) -> Option<String> {
    let terms = search_terms(artist, title);
    for term in &terms {
        let Some(url) = deezer_search_url(term) else {
            continue;
        };
        let Ok(payload) = crate::api::http_json(&url, Duration::from_secs(6)) else {
            continue;
        };
        if let Some(cover) = parse_deezer_cover(&payload, artist, title) {
            return Some(cover);
        }
    }
    for term in &terms {
        let Some(url) = cover_search_url(term) else {
            continue;
        };
        let Ok(payload) = crate::api::http_json(&url, Duration::from_secs(6)) else {
            continue;
        };
        if let Some(cover) = parse_cover_url(&payload, artist, title) {
            return Some(cover);
        }
    }
    None
}

fn drain_covers(rx: &Receiver<(String, Option<String>)>, state: &mut CoverState) {
    while let Ok((key, found)) = rx.try_recv() {
        if key == state.search_key {
            state.search_url = found;
            state.searching = false;
            state.searched = true;
        }
    }
}

/// Aggiunge al brano la copertina: prima quella del player, poi una cercata per
/// artista e titolo. Non blocca: la ricerca sta su un thread suo.
fn prepare_music(
    state: &mut CoverState,
    covers: &Sender<(String, Option<String>)>,
    mut music: Music,
) -> Music {
    let from_player = !music.art.is_empty();
    if !from_player && music.active && !music.title.is_empty() {
        let key = format!("{}|{}", music.artist.trim(), music.title.trim());
        if key != state.search_key {
            state.search_key = key.clone();
            state.search_url = None;
            state.searching = false;
            state.searched = false;
        }
        if state.search_url.is_none() && !state.searching {
            state.searching = true;
            let (artist, title) = (music.artist.clone(), music.title.clone());
            let tx = covers.clone();
            std::thread::spawn(move || {
                let found = search_cover(&artist, &title);
                let _ = tx.send((key, found));
            });
        }
    }
    let wanted = if from_player {
        Some(music.art.clone())
    } else {
        state.search_url.clone()
    };
    match wanted {
        Some(url) => {
            if url != state.key {
                state.key = url.clone();
                match load_artwork(&url) {
                    Ok(loaded) => {
                        state.art = Some(loaded);
                        music.art_error.clear();
                    }
                    Err(reason) => {
                        state.art = None;
                        // Quella del player può non essere ancora scritta: si
                        // riprova alla lettura dopo. Una cercata in rete no.
                        if from_player {
                            state.key.clear();
                        }
                        if std::env::var_os("NOKK_DOCK_DEBUG").is_some() {
                            eprintln!("dock: copertina «{url}» non caricata: {reason}");
                        }
                        music.art_error = reason;
                    }
                }
            }
        }
        None => {
            state.key.clear();
            state.art = None;
            // Ricerca già tornata senza niente: dirlo, invece di lasciare
            // l'errore del player che non c'entra più.
            if !from_player && state.searched {
                music.art_error = "copertina non trovata per questo brano".to_owned();
            }
        }
    }
    music
}

// ---------------------------------------------------------------- ciclo

/// Avvia il thread che aggiorna lo snapshot e restituisce il canale.
///
/// Il primo snapshot arriva subito (ora e batteria), il meteo appena la rete
/// risponde.
/// Ogni quanto si rilegge la musica su Linux. Su Windows un solo processo
/// PowerShell resta vivo e manda una riga ogni 700 ms.
#[cfg(not(target_os = "windows"))]
const MUSIC_EVERY: Duration = Duration::from_secs(2);
/// Ogni quanto il ciclo principale ricompone lo snapshot.
const TICK: Duration = Duration::from_millis(250);
/// Gli appunti costano un processo per lettura: su Windows si va più piano.
#[cfg(target_os = "windows")]
const CLIPBOARD_EVERY: Duration = Duration::from_secs(3);
#[cfg(not(target_os = "windows"))]
const CLIPBOARD_EVERY: Duration = Duration::from_secs(1);
/// Ogni quanto il thread del meteo controlla se è ora di rileggere.
const WEATHER_TICK: Duration = Duration::from_millis(200);

/// Posizione avanzata del tempo trascorso: la barra dei tempi si muove anche
/// tra due letture del player, che possono distare due secondi.
pub fn advance_position(position: f64, duration: f64, elapsed: Duration) -> f64 {
    if duration <= 0.5 {
        return position;
    }
    (position + elapsed.as_secs_f64()).min(duration)
}

/// Avvia il thread che aggiorna lo snapshot e restituisce il canale.
///
/// Il primo snapshot arriva subito (ora e batteria), il meteo appena la rete
/// risponde. Ogni fonte ha il suo thread: una lettura lenta non ferma le altre.
pub fn spawn(settings: WeatherSettings) -> (Receiver<Snapshot>, Sender<WeatherSettings>) {
    let (tx, rx) = mpsc::channel();
    // Il pannello delle impostazioni può cambiare città: il thread la riceve
    // qui e ricomincia dal geocodice.
    let (weather_tx, weather_rx) = mpsc::channel();

    // Musica: brano e copertina insieme, perché la copertina si carica solo
    // quando cambia indirizzo.
    let (music_tx, music_rx) = mpsc::channel::<(Music, Option<Arc<Artwork>>)>();
    std::thread::spawn(move || {
        let mut cover = CoverState::default();
        // La ricerca della copertina viaggia su un thread suo: la rete non deve
        // fermare lo scorrere del brano.
        let (cover_tx, cover_rx) = mpsc::channel::<(String, Option<String>)>();

        // Su Windows le righe arrivano da un processo PowerShell già avviato:
        // niente più secondi di attesa a ogni lettura.
        #[cfg(target_os = "windows")]
        {
            let (lines_tx, lines_rx) = mpsc::channel();
            crate::media_windows::spawn_reader(lines_tx);
            while let Ok(text) = lines_rx.recv() {
                drain_covers(&cover_rx, &mut cover);
                let music = prepare_music(&mut cover, &cover_tx, parse_smtc(&text));
                if music_tx.send((music, cover.art.clone())).is_err() {
                    return;
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        loop {
            drain_covers(&cover_rx, &mut cover);
            let music = prepare_music(&mut cover, &cover_tx, read_music());
            if music_tx.send((music, cover.art.clone())).is_err() {
                return;
            }
            std::thread::sleep(MUSIC_EVERY);
        }
    });

    let (clipboard_tx, clipboard_rx) = mpsc::channel::<Vec<String>>();
    std::thread::spawn(move || {
        let mut history: Vec<String> = Vec::new();
        loop {
            if let Some(text) = clipboard_text() {
                push_clipboard(&mut history, &text);
            }
            if clipboard_tx.send(history.clone()).is_err() {
                return;
            }
            std::thread::sleep(CLIPBOARD_EVERY);
        }
    });

    // Statistiche del computer: lettura nativa, nessun processo da avviare.
    let (system_tx, system_rx) = mpsc::channel::<System>();
    std::thread::spawn(move || {
        // I costruttori di `sysinfo` possono fallire: in quel caso la scheda
        // resta su «Statistiche non disponibili» invece di far cadere il thread.
        let Ok(mut machine) = sysinfo::System::new() else {
            return;
        };
        let Ok(mut disks) = sysinfo::Disks::new_with_refreshed_list() else {
            return;
        };
        let Ok(mut networks) = sysinfo::Networks::new_with_refreshed_list() else {
            return;
        };
        let Ok(mut components) = sysinfo::Components::new_with_refreshed_list() else {
            return;
        };
        let mut next_components = Instant::now() + Duration::from_secs(15);
        loop {
            machine.refresh_cpu_usage();
            machine.refresh_memory();
            disks.refresh(true);
            networks.refresh(true);
            // La temperatura su Windows passa da WMI: è la lettura più lenta
            // di tutte e basta ogni tanto, non a ogni giro.
            if next_components <= Instant::now() {
                components.refresh(true);
                next_components = Instant::now() + Duration::from_secs(15);
            }
            let (disk_used, disk_total) =
                disks
                    .iter()
                    .fold((0u64, 0u64), |(used, total), disk| {
                        (
                            used + disk.total_space().saturating_sub(disk.available_space()),
                            total + disk.total_space(),
                        )
                    });
            let (down, up) = networks
                .values()
                .fold((0u64, 0u64), |(down, up), network| {
                    (down + network.received(), up + network.transmitted())
                });
            let temperature = components
                .iter()
                .filter_map(|component| component.temperature())
                .fold(None::<f32>, |best, value| {
                    Some(best.map_or(value, |known| known.max(value)))
                });
            let system = System {
                cpu: machine.global_cpu_usage(),
                ram_used: machine.used_memory(),
                ram_total: machine.total_memory(),
                disk_used,
                disk_total,
                down,
                up,
                temperature,
                updated: Local::now().format("%H:%M:%S").to_string(),
            };
            if system_tx.send(system).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });

    // Meteo: la rete può metterci secondi, quindi vive per conto suo.
    let (weather_snapshot_tx, weather_snapshot_rx) = mpsc::channel::<Weather>();
    std::thread::spawn(move || {
        let mut settings = settings;
        let mut resolved: Option<(f64, f64, String)> = None;
        let mut next = Instant::now();
        let mut weather = Weather::default();
        loop {
            while let Ok(updated) = weather_rx.try_recv() {
                settings = updated;
                resolved = None;
                next = Instant::now();
            }
            if Instant::now() >= next {
                weather = fetch_weather(&settings, &mut resolved);
                next = Instant::now() + settings.refresh;
            }
            if weather_snapshot_tx.send(weather.clone()).is_err() {
                return;
            }
            std::thread::sleep(WEATHER_TICK);
        }
    });

    std::thread::spawn(move || {
        let mut snapshot = Snapshot::default();
        let mut last_tick = Instant::now();
        let mut next_battery = Instant::now();
        loop {
            while let Ok(weather) = weather_snapshot_rx.try_recv() {
                snapshot.weather = weather;
            }
            while let Ok((music, art)) = music_rx.try_recv() {
                snapshot.music = music;
                snapshot.art = art;
            }
            while let Ok(clipboard) = clipboard_rx.try_recv() {
                snapshot.clipboard = clipboard;
            }
            while let Ok(system) = system_rx.try_recv() {
                snapshot.system = system;
            }
            let now = Local::now();
            snapshot.time = format_time(now.hour(), now.minute());
            snapshot.date = format_date(now.weekday().num_days_from_monday(), now.day(), now.month());

            if Instant::now() >= next_battery {
                let (battery, charging) = read_battery(Path::new("/sys/class/power_supply"));
                snapshot.battery = battery;
                snapshot.charging = charging;
                next_battery = Instant::now() + Duration::from_secs(5);
            }
            // Il minutaggio scorre col tempo, non a ogni lettura del player.
            let elapsed = last_tick.elapsed();
            last_tick = Instant::now();
            if snapshot.music.playing() {
                snapshot.music.position = advance_position(
                    snapshot.music.position,
                    snapshot.music.duration,
                    elapsed,
                );
            }
            if tx.send(snapshot.clone()).is_err() {
                return;
            }
            std::thread::sleep(TICK);
        }
    });
    (rx, weather_tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_and_date_are_italian() {
        assert_eq!(format_time(9, 5), "09:05");
        assert_eq!(format_date(0, 29, 11), "lunedì 29 novembre");
        assert_eq!(format_date(6, 1, 1), "domenica 1 gennaio");
    }

    #[test]
    fn position_and_length_become_progress_and_times() {
        let text = "Playing\x1fDaft Punk\x1fInstant Crush\x1fRAM\x1f123000000\x1f337000000\x1ffile:///tmp/cover.png";
        let music = parse_music(text);
        assert!((music.position - 123.0).abs() < 0.01);
        assert!((music.duration - 337.0).abs() < 0.01);
        let progress = music.progress().expect("progresso");
        assert!((progress - 0.365).abs() < 0.01);
        assert_eq!(music.time_text(), "2:03 / 5:37");
        assert_eq!(music.art, "file:///tmp/cover.png");
    }

    #[test]
    fn sizes_and_rates_are_readable() {
        assert_eq!(bytes_text(512), "512 B");
        assert_eq!(bytes_text(1536), "1,5 KB");
        assert_eq!(bytes_text(6 * 1024 * 1024 * 1024), "6,0 GB");
        assert_eq!(rate_text(2 * 1024 * 1024), "2,0 MB/s");
    }

    #[test]
    fn a_missing_cover_is_searched_by_artist_and_title() {
        let term = search_terms("Sfera Ebbasta", "Bang Bang");
        let url = cover_search_url(&term[0]).expect("ricerca");
        assert!(url.contains("term=Sfera%20Ebbasta%20Bang%20Bang"), "{url}");
        assert!(url.contains("media=music"), "{url}");
        // Le lettere accentate finiscono in UTF-8 percent-encoded.
        let accented = cover_search_url("Måneskin Città").expect("ricerca");
        assert!(accented.contains("Citt%C3%A0"), "{accented}");
        assert_eq!(cover_search_url("   "), None);
    }

    #[test]
    fn deezer_is_asked_for_a_cover_too() {
        let terms = search_terms("Paky", "Auto tedesca");
        assert_eq!(
            terms,
            vec!["Paky Auto tedesca".to_owned(), "Auto tedesca".to_owned()]
        );
        let url = deezer_search_url(&terms[0]).expect("ricerca");
        assert!(url.contains("q=Paky%20Auto%20tedesca"), "{url}");
        let url = deezer_search_url("Sfera Ebbasta Bang Bang").expect("ricerca");
        assert!(url.contains("limit=8"), "{url}");
        let payload: Value = serde_json::from_str(
            r#"{"data":[{"title":"Ohne Benzin","artist":{"name":"Domiziana"},"album":{"cover_big":"https://sbagliata.jpg"}},{"title":"Auto tedesca","artist":{"name":"Paky"},"album":{"cover_big":"https://cdn-images.dzcdn.net/images/cover/a77a/500x500-000000-80-0-0.jpg"}}],"total":2}"#,
        )
        .unwrap();
        // La prima risposta è un'altra canzone: si scarta, non si usa.
        assert_eq!(
            parse_deezer_cover(&payload, "Paky", "Auto tedesca").as_deref(),
            Some("https://cdn-images.dzcdn.net/images/cover/a77a/500x500-000000-80-0-0.jpg")
        );
        assert_eq!(parse_deezer_cover(&payload, "Paky", "Altra canzone"), None);
        let empty: Value = serde_json::from_str(r#"{"data":[],"total":0}"#).unwrap();
        assert_eq!(parse_deezer_cover(&empty, "Paky", "Auto tedesca"), None);
        let broken: Value = serde_json::from_str(r#"{"error":{"type":"Exception"}}"#).unwrap();
        assert_eq!(parse_deezer_cover(&broken, "Paky", "Auto tedesca"), None);
    }

    #[test]
    fn the_search_answer_becomes_a_bigger_cover() {
        let payload: Value = serde_json::from_str(
            r#"{"resultCount":2,"results":[{"trackName":"Bang Bang","artistName":"Nancy Sinatra","artworkUrl100":"https://sbagliata/100x100bb.jpg"},{"trackName":"Bang Bang","artistName":"Sfera Ebbasta","artworkUrl100":"https://is1-ssl.mzstatic.com/a/100x100bb.jpg"}]}"#,
        )
        .unwrap();
        assert_eq!(
            parse_cover_url(&payload, "Sfera Ebbasta", "Bang Bang").as_deref(),
            Some("https://is1-ssl.mzstatic.com/a/600x600bb.jpg")
        );
        let empty: Value = serde_json::from_str(r#"{"results":[]}"#).unwrap();
        assert_eq!(parse_cover_url(&empty, "Sfera Ebbasta", "Bang Bang"), None);
    }

    #[test]
    fn the_messy_title_is_searched_without_the_tail() {
        assert_eq!(clean_title("Niente Canzoni D'Amore - Inedito"), "Niente Canzoni D'Amore");
        assert_eq!(clean_title("Auto tedesca (feat. X)"), "Auto tedesca");
        assert_eq!(clean_title("  Bando  "), "Bando");
        let terms = search_terms("Marracash", "Niente Canzoni D'Amore - Inedito");
        assert_eq!(
            terms,
            vec![
                "Marracash Niente Canzoni D'Amore - Inedito".to_owned(),
                "Marracash Niente Canzoni D'Amore".to_owned(),
                "Niente Canzoni D'Amore".to_owned(),
            ]
        );
        // Un artista vuoto non lascia un termine con lo spazio davanti.
        assert_eq!(search_terms("", "Bando"), vec!["Bando".to_owned()]);
    }

    #[test]
    fn a_found_track_must_be_the_one_playing() {
        assert!(same_track("Sfera Ebbasta", "Bang Bang", "Sfera Ebbasta", "Bang Bang"));
        // Parentesi, maiuscole e punteggiatura non contano.
        assert!(same_track("sfera ebbasta", "bang bang", "Sfera Ebbasta", "Bang Bang (feat. X)"));
        // Artista diverso: è un'altra canzone con lo stesso titolo.
        assert!(!same_track("Sfera Ebbasta", "Bang Bang", "Nancy Sinatra", "Bang Bang"));
        // Titolo diverso, anche quando una parola sola combacia.
        assert!(!same_track("Paky", "Auto tedesca", "Paky", "Tedesca"));
        assert!(!same_track("Paky", "Auto tedesca", "Paky", "Auto"));
        assert!(!same_track("Paky", "  ", "Paky", "Auto tedesca"));
    }

    #[test]
    fn live_machine_statistics_are_not_empty() {
        // `sysinfo` funziona anche qui: se cambia API il test lo dice subito.
        let Ok(mut machine) = sysinfo::System::new() else {
            return;
        };
        machine.refresh_memory();
        assert!(machine.total_memory() > 0);
        assert!(machine.used_memory() <= machine.total_memory());
    }

    #[test]
    fn system_shares_become_fractions() {
        let system = System {
            cpu: 12.4,
            ram_used: 8 * 1024 * 1024,
            ram_total: 16 * 1024 * 1024,
            disk_used: 100,
            disk_total: 400,
            ..System::default()
        };
        assert!((system.ram_fraction() - 0.5).abs() < 0.001);
        assert!((system.disk_fraction() - 0.25).abs() < 0.001);
        assert_eq!(system.disk_free_text(), "300 B");
        assert_eq!(system.temperature_text(), "—");
        assert!(system.line().contains("CPU 12%"));
        // Senza memoria la scheda non finge numeri.
        assert_eq!(System::default().line(), "Statistiche non disponibili");
    }

    #[test]
    fn position_advances_between_reads() {
        assert!((advance_position(10.0, 200.0, Duration::from_millis(500)) - 10.5).abs() < 0.001);
        assert_eq!(advance_position(199.0, 200.0, Duration::from_secs(5)), 200.0);
        assert_eq!(advance_position(5.0, 0.0, Duration::from_secs(1)), 5.0);
    }

    #[test]
    fn a_track_without_length_has_no_progress() {
        let music = parse_music("Playing\x1fToto\x1fAfrica\x1fToto IV\x1f0\x1f\x1f");
        assert!(music.progress().is_none());
        assert_eq!(music.time_text(), "");
    }

    #[test]
    fn file_urls_are_decoded() {
        assert_eq!(percent_decode("/tmp/Mia%20Musica/cover.png"), "/tmp/Mia Musica/cover.png");
        assert_eq!(percent_decode("/tmp/50%25.png"), "/tmp/50%.png");
        assert_eq!(percent_decode("senza-percentuali"), "senza-percentuali");
    }

    #[test]
    fn artwork_is_read_from_a_file_url() {
        let path = std::env::temp_dir().join(format!("nokk-art-test-{}.png", std::process::id()));
        let pixel = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        pixel.save(&path).expect("scrittura png");
        let url = format!("file://{}", path.display());
        let art = load_artwork(&url).expect("copertina");
        assert_eq!(art.key, url);
        assert_eq!((art.width, art.height), (4, 4));
        assert_eq!(art.rgba.len(), 4 * 4 * 4);
        assert!(load_artwork("").is_err());
        // Il motivo arriva con l'errore, così il dock lo può mostrare.
        let missing = load_artwork("file:///percorso/che/non/esiste.png").unwrap_err();
        assert!(missing.contains("file non leggibile"), "{missing}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn metadata_becomes_a_track() {
        let text = format!("Playing\x1fDaft Punk\x1fInstant Crush\x1fRAM\x1f337000000\x1f");
        let music = parse_music(&text);
        assert!(music.active);
        assert!(music.playing());
        assert_eq!(music.artist, "Daft Punk");
        assert_eq!(music.title, "Instant Crush");
        assert_eq!(music.line(), "Daft Punk — Instant Crush");
    }

    #[test]
    fn empty_metadata_says_no_player() {
        let music = parse_music("");
        assert!(!music.active);
        assert_eq!(music.message, "Nessun player attivo");
    }

    #[test]
    fn missing_fields_do_not_break_parsing() {
        let music = parse_music(&format!("Paused\x1f\x1fSolo titolo"));
        assert!(music.active);
        assert_eq!(music.album, "");
        assert_eq!(music.line(), "Solo titolo");
    }

    #[test]
    fn battery_is_read_from_sysfs() {
        let root = std::env::temp_dir().join(format!("nokk-bat-{}", std::process::id()));
        let battery = root.join("BAT0");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "72\n").unwrap();
        std::fs::write(battery.join("status"), "Charging\n").unwrap();
        let (level, charging) = read_battery(&root);
        assert_eq!(level, Some(72));
        assert!(charging);
        let (none, _) = read_battery(Path::new("/nonexistent"));
        assert_eq!(none, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clipboard_history_keeps_latest_and_drops_duplicates() {
        let mut history = vec!["vecchio".to_owned(), "altro".to_owned()];
        push_clipboard(&mut history, "nuovo");
        assert_eq!(history[0], "nuovo");
        push_clipboard(&mut history, "nuovo");
        assert_eq!(history.iter().filter(|entry| *entry == "nuovo").count(), 1);
        push_clipboard(&mut history, "   ");
        assert_eq!(history[0], "nuovo");
    }

    #[test]
    fn weather_codes_become_labels_and_icons() {
        assert_eq!(describe(0, true), ("Sereno", "sun"));
        assert_eq!(describe(0, false), ("Sereno", "moon"));
        assert_eq!(describe(61, true), ("Pioggia", "rain"));
        assert_eq!(describe(95, true), ("Temporale", "storm"));
    }

    #[test]
    fn forecast_payload_is_read() {
        let payload: Value = serde_json::from_str(
            r#"{"current":{"temperature_2m":18.4,"weather_code":3,"is_day":1},
                "daily":{"temperature_2m_min":[11.2],"temperature_2m_max":[21.9]}}"#,
        )
        .unwrap();
        let weather = parse_weather(&payload, "metric", "Roma", "10:30");
        assert_eq!(weather.temperature_text(), "18°C");
        assert_eq!(weather.label, "Nuvoloso");
        assert_eq!(weather.city, "Roma");
        assert_eq!(weather.range_text(), "min 11° · max 22°");
        assert!(weather.error.is_empty());
    }

    #[test]
    fn imperial_units_change_the_symbol() {
        let payload: Value = serde_json::from_str(r#"{"current":{"temperature_2m":65.0}}"#).unwrap();
        let weather = parse_weather(&payload, "imperial", "", "");
        assert_eq!(weather.temperature_text(), "65°F");
    }

    #[test]
    fn geocode_picks_the_first_result() {
        let payload: Value = serde_json::from_str(
            r#"{"results":[{"latitude":41.89,"longitude":12.48,"name":"Roma"}]}"#,
        )
        .unwrap();
        assert_eq!(parse_geocode(&payload), Some((41.89, 12.48, "Roma".to_owned())));
        let empty: Value = serde_json::from_str(r#"{"results":[]}"#).unwrap();
        assert_eq!(parse_geocode(&empty), None);
    }
}

#[cfg(test)]
mod smtc_tests {
    use super::*;

    #[test]
    fn smtc_json_becomes_a_track() {
        let track = parse_smtc(
            r#"{"status":"Playing","artist":"Daft Punk","title":"Instant Crush","album":"Random Access Memories","position":63,"duration":337.2,"art":"file://C:/Temp/nokk-art-1.png"}"#,
        );
        assert!(track.active);
        assert!(track.playing());
        assert_eq!(track.artist, "Daft Punk");
        assert_eq!(track.title, "Instant Crush");
        assert_eq!(track.album, "Random Access Memories");
        assert!(track.time_text().contains("5:37"), "{}", track.time_text());
        assert_eq!(track.art, "file://C:/Temp/nokk-art-1.png");
    }

    #[test]
    fn an_empty_smtc_session_is_reported_as_no_player() {
        let track = parse_smtc("{}");
        assert!(!track.active);
        assert_eq!(track.message, "Nessun lettore attivo");
    }

    #[test]
    fn a_paused_smtc_session_is_not_playing() {
        let track = parse_smtc(r#"{"status":"Paused","artist":"A","title":"T"}"#);
        assert!(track.active);
        assert!(!track.playing());
        assert_eq!(track.status, "Paused");
    }
}
