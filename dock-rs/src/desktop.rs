//! Controllo del desktop dentro la dock, senza server NOKK.
//!
//! Su Windows usa solo API di sistema (Win32, WinRT OCR tramite PowerShell):
//! niente servizi a pagamento e niente account. Le azioni passano sempre dalle
//! impostazioni (`nokk.desktop` in `dock.json`):
//!
//! - `off`: nessuna azione parte;
//! - `ask`: la dock chiede conferma prima di ogni azione;
//! - `on`: l'azione parte subito.
//!
//! Accanto a `dock.json` restano il log breve delle ultime azioni
//! (`desktop-log.json`) e il segnale di arresto immediato (`desktop-stop`).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// Quante azioni restano nel log breve.
pub const MAX_LOG: usize = 20;

// ---------------------------------------------------------------- modalità

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopMode {
    Off,
    Ask,
    On,
}

impl DesktopMode {
    pub const ALL: [DesktopMode; 3] = [DesktopMode::Off, DesktopMode::Ask, DesktopMode::On];

    pub fn key(self) -> &'static str {
        match self {
            DesktopMode::Off => "off",
            DesktopMode::Ask => "ask",
            DesktopMode::On => "on",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DesktopMode::Off => "Spento",
            DesktopMode::Ask => "Chiedi prima",
            DesktopMode::On => "Acceso",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            DesktopMode::Ask => {
                "La dock chiede conferma nel pannello «Chiedi a NOKK» prima di ogni azione sul desktop."
            }
            DesktopMode::On => "La dock esegue le azioni sul desktop senza chiedere conferma.",
            DesktopMode::Off => {
                "La dock non esegue azioni sul desktop e, se glielo chiedi, risponde che il controllo è spento."
            }
        }
    }

    /// `off` se manca o non è valida.
    pub fn from_key(value: &str) -> Self {
        match value.trim() {
            "ask" => DesktopMode::Ask,
            "on" => DesktopMode::On,
            _ => DesktopMode::Off,
        }
    }

    /// Legge `nokk.desktop`; spento se manca.
    pub fn from_root(root: &Value) -> Self {
        root.get("nokk")
            .and_then(|nokk| nokk.get("desktop"))
            .and_then(Value::as_str)
            .map(Self::from_key)
            .unwrap_or(DesktopMode::Off)
    }

    pub fn from_file(config_path: &Path) -> Self {
        std::fs::read_to_string(config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .map(|root| Self::from_root(&root))
            .unwrap_or(DesktopMode::Off)
    }

    pub fn write_to(self, root: &mut Value) {
        if !root.is_object() {
            *root = json!({});
        }
        if !root.get("nokk").is_some_and(Value::is_object) {
            root["nokk"] = json!({});
        }
        root["nokk"]["desktop"] = Value::String(self.key().to_owned());
    }
}

// ---------------------------------------------------------------- azioni

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Screenshot,
    ReadScreen,
    MoveMouse { x: i32, y: i32 },
    Click { x: Option<i32>, y: Option<i32> },
    TypeText { text: String, submit: bool },
    PressKey { combo: String },
    OpenApp { name: String },
    OpenUrl { url: String },
    PlayPlaylist { name: String },
    FocusWindow { title: String },
    ListWindows,
    Wait { seconds: f32 },
    WhatsApp { contact: String, message: String },
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub action: Action,
    pub summary: String,
}

/// Esito del controllo delle impostazioni prima di eseguire un'azione.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    Refused(String),
    Confirm(Request),
    Run(Request),
}

/// Vero solo se le impostazioni permettono di eseguire l'azione.
/// `approved` è `Some(true)` solo dopo che l'utente ha confermato.
pub fn allowed(mode: DesktopMode, approved: Option<bool>) -> bool {
    match mode {
        DesktopMode::Off => false,
        DesktopMode::Ask => approved == Some(true),
        DesktopMode::On => true,
    }
}

pub fn refused_message() -> String {
    "Il controllo del desktop è spento. Accendilo in Impostazioni → Controllo del desktop della dock.".to_owned()
}

pub fn gate(mode: DesktopMode, request: Request) -> Gate {
    if request.action == Action::Stop {
        // «Ferma» deve funzionare sempre, anche a controllo spento.
        return Gate::Run(request);
    }
    if !allowed(mode, Some(true)) {
        return Gate::Refused(refused_message());
    }
    if allowed(mode, None) {
        Gate::Run(request)
    } else {
        Gate::Confirm(request)
    }
}

// ---------------------------------------------------------------- percorsi

pub fn log_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("desktop-log.json")
}

pub fn stop_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("desktop-stop")
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- arresto

/// Scrive il segnale di arresto: ogni azione in corso si ferma al controllo
/// successivo (al massimo entro pochi millisecondi).
pub fn request_stop(config_path: &Path) {
    let _ = std::fs::write(stop_path(config_path), now_nanos().to_string());
}

/// Vero se è stato chiesto «Ferma» dopo l'inizio dell'azione.
pub fn stop_requested(config_path: &Path, started: u128) -> bool {
    std::fs::read_to_string(stop_path(config_path))
        .ok()
        .and_then(|text| text.trim().parse::<u128>().ok())
        .is_some_and(|stamp| stamp >= started)
}

/// Pausa interrompibile: controlla «Ferma» ogni 25 ms.
pub fn pause(seconds: f32, config_path: &Path, started: u128) -> Result<(), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs_f32(seconds.max(0.0));
    loop {
        if stop_requested(config_path, started) {
            return Err(stopped_message());
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(());
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
}

pub fn stopped_message() -> String {
    "Azione interrotta con «Ferma».".to_owned()
}

// ---------------------------------------------------------------- log

#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub time: String,
    pub summary: String,
    pub ok: bool,
    pub detail: String,
}

fn read_log_values(config_path: &Path) -> Vec<Value> {
    std::fs::read_to_string(log_path(config_path))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

pub fn append_log(config_path: &Path, summary: &str, ok: bool, detail: &str) {
    let mut entries = read_log_values(config_path);
    let time = chrono::Local::now().format("%H:%M:%S").to_string();
    entries.push(json!({
        "time": time,
        "summary": summary,
        "ok": ok,
        "detail": detail.chars().take(200).collect::<String>(),
    }));
    let start = entries.len().saturating_sub(MAX_LOG);
    let tail: Vec<Value> = entries[start..].to_vec();
    if let Ok(text) = serde_json::to_string_pretty(&tail) {
        let _ = std::fs::write(log_path(config_path), text);
    }
}

/// Ultime azioni, dalla più recente.
pub fn recent_log(config_path: &Path, limit: usize) -> Vec<LogEntry> {
    let mut list: Vec<LogEntry> = read_log_values(config_path)
        .into_iter()
        .map(|value| LogEntry {
            time: value
                .get("time")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            summary: value
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
            detail: value
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
        .collect();
    list.reverse();
    list.truncate(limit);
    list
}

// ---------------------------------------------------------------- lettura comandi

fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn strip_prefix_ci<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    if raw.len() >= prefix.len() && raw[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(raw[prefix.len()..].trim_start_matches(|c: char| c == ':' || c.is_whitespace()))
    } else {
        None
    }
}

/// Toglie un articolo italiano davanti al nome di un'app («il blocco note»).
/// Toglie solo una parola intera: «lampada» resta «lampada».
fn strip_article(text: &str) -> &str {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    for article in ["il", "lo", "la", "i", "gli", "le", "un", "uno", "una"] {
        if let Some(rest) = lower.strip_prefix(article) {
            if rest.starts_with(char::is_whitespace) {
                let stripped = trimmed[article.len()..].trim_start();
                if !stripped.is_empty() {
                    return stripped;
                }
            }
        }
    }
    for article in ["l'", "l\u{2019}"] {
        if lower.starts_with(article) {
            let stripped = trimmed[article.len()..].trim_start();
            if !stripped.is_empty() {
                return stripped;
            }
        }
    }
    trimmed
}

fn numbers(text: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || (ch == '-' && current.is_empty()) {
            current.push(ch);
        } else if !current.is_empty() {
            if let Ok(value) = current.parse::<i32>() {
                out.push(value);
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        if let Ok(value) = current.parse::<i32>() {
            out.push(value);
        }
    }
    out
}

fn base_name(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_owned())
}

/// Riconosce un comando per il desktop scritto o detto in italiano.
/// `None` significa che il testo va a NOKK come domanda normale.
pub fn parse(input: &str) -> Option<Request> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = compact(raw);

    // Arresto immediato.
    if matches!(
        lower.as_str(),
        "ferma" | "stop" | "ferma tutto" | "ferma l'azione" | "ferma azione" | "annulla azione"
    ) {
        return Some(Request {
            action: Action::Stop,
            summary: "Interrompere l'azione in corso".to_owned(),
        });
    }

    // Lettura dello schermo (OCR) prima dello screenshot.
    if (lower.starts_with("leggi") && lower.contains("schermo"))
        || lower.starts_with("cosa c'è sullo schermo")
        || lower.starts_with("cosa c'e sullo schermo")
        || lower == "ocr"
        || lower.starts_with("ocr ")
        || lower.starts_with("leggi il testo")
    {
        return Some(Request {
            action: Action::ReadScreen,
            summary: "Leggere il testo sullo schermo (OCR)".to_owned(),
        });
    }

    // Screenshot.
    if lower.contains("screenshot")
        || lower.contains("cattura lo schermo")
        || lower.contains("cattura schermo")
        || lower.contains("fai uno scatto")
        || lower.contains("salva lo schermo")
    {
        return Some(Request {
            action: Action::Screenshot,
            summary: "Catturare lo schermo".to_owned(),
        });
    }

    // Muovi il mouse.
    if lower.starts_with("muovi il mouse")
        || lower.starts_with("sposta il mouse")
        || lower.starts_with("muovi mouse")
        || lower.starts_with("sposta mouse")
    {
        let nums = numbers(&lower);
        if nums.len() >= 2 {
            let (x, y) = (nums[0], nums[1]);
            return Some(Request {
                action: Action::MoveMouse { x, y },
                summary: format!("Muovere il mouse a {x}, {y}"),
            });
        }
        return None;
    }

    // Clic.
    if lower == "clicca" || lower == "click" || lower == "clicca qui" {
        return Some(Request {
            action: Action::Click { x: None, y: None },
            summary: "Cliccare nella posizione attuale del mouse".to_owned(),
        });
    }
    if lower.starts_with("clicca ") || lower.starts_with("click ") {
        let nums = numbers(&lower);
        if nums.len() >= 2 {
            let (x, y) = (nums[0], nums[1]);
            return Some(Request {
                action: Action::Click { x: Some(x), y: Some(y) },
                summary: format!("Cliccare a {x}, {y}"),
            });
        }
    }

    // Scrivi testo.
    for prefix in ["scrivi", "digita", "testo"] {
        if let Some(mut text) = strip_prefix_ci(raw, prefix) {
            if prefix == "testo" && !raw[..prefix.len()].eq_ignore_ascii_case("testo ") {
                continue;
            }
            let mut submit = false;
            let lower_text = text.to_lowercase();
            for suffix in [" e premi invio", " poi premi invio", " e invia", ", premi invio"] {
                if lower_text.ends_with(suffix) {
                    text = text[..text.len() - suffix.len()].trim_end();
                    submit = true;
                    break;
                }
            }
            if !text.is_empty() {
                return Some(Request {
                    action: Action::TypeText {
                        text: text.to_owned(),
                        submit,
                    },
                    summary: format!("Scrivere «{}»", truncate(text, 60)),
                });
            }
        }
    }

    // Tasto o combinazione.
    if let Some(combo) = strip_prefix_ci(raw, "premi ") {
        if !combo.is_empty() {
            return Some(Request {
                action: Action::PressKey {
                    combo: combo.trim().to_owned(),
                },
                summary: format!("Premere «{}»", combo.trim()),
            });
        }
    }

    // Metti in primo piano una finestra.
    for prefix in [
        "metti in primo piano ",
        "porta in primo piano ",
        "attiva la finestra ",
        "vai sulla finestra ",
    ] {
        if let Some(title) = strip_prefix_ci(raw, prefix) {
            if !title.is_empty() {
                return Some(Request {
                    action: Action::FocusWindow {
                        title: title.trim().to_owned(),
                    },
                    summary: format!("Portare in primo piano «{}»", title.trim()),
                });
            }
        }
    }

    // Elenco finestre.
    if lower == "elenca le finestre"
        || lower == "elenca finestre"
        || lower == "quali finestre sono aperte"
        || lower == "finestre aperte"
    {
        return Some(Request {
            action: Action::ListWindows,
            summary: "Elencare le finestre aperte".to_owned(),
        });
    }

    // Riproduci una playlist su Spotify.
    if let Some(name) = playlist_command(raw) {
        return Some(Request {
            action: Action::PlayPlaylist { name: name.clone() },
            summary: if name.is_empty() {
                "Riprodurre una playlist su Spotify".to_owned()
            } else {
                format!("Riprodurre la playlist «{name}» su Spotify")
            },
        });
    }

    // Apri app o sito.
    for prefix in ["apri ", "lancia ", "avvia "] {
        if let Some(rest) = strip_prefix_ci(raw, prefix) {
            let target = rest.trim();
            if target.is_empty() {
                continue;
            }
            let target_lower = target.to_lowercase();
            let is_url = target_lower.starts_with("http://")
                || target_lower.starts_with("https://")
                || target_lower.starts_with("www.")
                || target_lower.starts_with("il sito ")
                || target_lower.starts_with("sito ");
            if is_url {
                let cleaned = target
                    .trim_start_matches(|c: char| c.is_whitespace())
                    .to_owned();
                let cleaned_lower = cleaned.to_lowercase();
                let value = if let Some(index) = cleaned_lower.find("sito ") {
                    cleaned[index + 5..].trim().to_owned()
                } else if let Some(index) = cleaned_lower.find("il sito ") {
                    cleaned[index + 8..].trim().to_owned()
                } else {
                    cleaned
                };
                let url = if value.starts_with("http://") || value.starts_with("https://") {
                    value
                } else {
                    format!("https://{value}")
                };
                return Some(Request {
                    action: Action::OpenUrl { url: url.clone() },
                    summary: format!("Aprire il sito {url}"),
                });
            }
            let name = strip_article(target);
            return Some(Request {
                action: Action::OpenApp {
                    name: name.to_owned(),
                },
                summary: format!("Aprire l'app «{name}»"),
            });
        }
    }

    // Aspetta.
    if let Some(rest) = strip_prefix_ci(raw, "aspetta ") {
        let nums = numbers(&rest.to_lowercase());
        if let Some(value) = nums.first() {
            let seconds = (*value as f32).clamp(0.0, 15.0);
            return Some(Request {
                action: Action::Wait { seconds },
                summary: format!("Aspettare {seconds:.0} secondi"),
            });
        }
    }

    // WhatsApp.
    for prefix in [
        "invia un messaggio whatsapp a ",
        "manda un messaggio whatsapp a ",
        "invia messaggio whatsapp a ",
        "whatsapp a ",
    ] {
        if let Some(rest) = strip_prefix_ci(raw, prefix) {
            if let Some((contact, message)) = split_contact(rest) {
                return Some(Request {
                    action: Action::WhatsApp {
                        contact: contact.clone(),
                        message: message.clone(),
                    },
                    summary: format!("Inviare un messaggio WhatsApp a {contact}"),
                });
            }
        }
    }

    None
}

/// Nome della playlist da un comando tipo «riproduci la playlist X su Spotify».
/// `None` se il testo non è un comando playlist; una stringa vuota vuol dire
/// che il nome manca (l'errore compare quando l'azione parte).
fn playlist_command(input: &str) -> Option<String> {
    let raw = input.trim();
    let lower = raw.to_lowercase();
    let stems = [
        "riproduci la playlist",
        "riproduci playlist",
        "metti la playlist",
        "metti playlist",
        "avvia la playlist",
        "avvia playlist",
        "suona la playlist",
        "suona playlist",
        "play the playlist",
        "play playlist",
    ];
    for stem in stems {
        if let Some(rest) = lower.strip_prefix(stem) {
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let mut name = raw[stem.len()..].trim();
            for suffix in ["su spotify", "on spotify"] {
                let lower_name = name.to_lowercase();
                if lower_name == suffix || lower_name.ends_with(&format!(" {suffix}")) {
                    name = name[..name.len() - suffix.len()].trim_end();
                    break;
                }
            }
            let name = name
                .trim_matches(|ch| ch == '"' || ch == '\u{201c}' || ch == '\u{201d}' || ch == '«' || ch == '»')
                .trim();
            return Some(name.to_owned());
        }
    }
    None
}

fn split_contact(text: &str) -> Option<(String, String)> {
    let split = text
        .split_once(':')
        .or_else(|| {
            let lower = text.to_lowercase();
            lower.find(" dicendo ").map(|index| {
                (&text[..index], &text[index + " dicendo ".len()..])
            })
        })
        .or_else(|| {
            let lower = text.to_lowercase();
            lower.find(" scrivendo ").map(|index| {
                (&text[..index], &text[index + " scrivendo ".len()..])
            })
        })?;
    let contact = split.0.trim().to_owned();
    let message = split.1.trim().to_owned();
    if contact.is_empty() || message.is_empty() {
        None
    } else {
        Some((contact, message))
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        let short: String = text.chars().take(limit.saturating_sub(1)).collect();
        format!("{short}…")
    }
}

// ---------------------------------------------------------------- esecuzione

/// Esegue un'azione già autorizzata dalle impostazioni e la registra nel log.
pub fn execute(request: &Request, config_path: &Path) -> Result<String, String> {
    if request.action == Action::Stop {
        request_stop(config_path);
        append_log(config_path, &request.summary, true, "Arresto richiesto.");
        return Ok("Arresto richiesto: l'azione in corso si ferma subito.".to_owned());
    }
    let started = now_nanos();
    let outcome = run_action(&request.action, config_path, started);
    match outcome {
        Ok(message) => {
            append_log(config_path, &request.summary, true, &message);
            Ok(message)
        }
        Err(message) => {
            append_log(config_path, &request.summary, false, &message);
            Err(message)
        }
    }
}

/// Registra nel log una richiesta rifiutata (controllo spento o «No»).
pub fn log_refused(config_path: &Path, summary: &str, reason: &str) {
    append_log(config_path, summary, false, reason);
}

fn run_action(action: &Action, config_path: &Path, started: u128) -> Result<String, String> {
    if stop_requested(config_path, started) {
        return Err(stopped_message());
    }
    match action {
        Action::Stop => Ok(request_stop_and_message(config_path)),
        Action::Wait { seconds } => {
            let seconds = seconds.clamp(0.0, 15.0);
            pause(seconds, config_path, started)?;
            Ok(format!("Aspettato {seconds:.1} secondi."))
        }
        Action::PlayPlaylist { name } if name.trim().is_empty() => {
            Err("Indica il nome della playlist da riprodurre su Spotify.".to_owned())
        }
        #[cfg(windows)]
        _ => win::run(action, config_path, started),
        #[cfg(not(windows))]
        _ => Err("Il controllo del desktop funziona solo su Windows.".to_owned()),
    }
}

fn request_stop_and_message(config_path: &Path) -> String {
    request_stop(config_path);
    "Arresto richiesto: l'azione in corso si ferma subito.".to_owned()
}

// ---------------------------------------------------------------- nomi contatti (comuni)

#[derive(Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
    pub text: String,
}

#[allow(dead_code)]
fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|ch| match ch {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

#[allow(dead_code)]
fn name_tokens(text: &str) -> Vec<String> {
    fold(text)
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[allow(dead_code)]
fn edit_distance(first: &str, second: &str) -> usize {
    let second_chars: Vec<char> = second.chars().collect();
    let mut previous: Vec<usize> = (0..=second_chars.len()).collect();
    for (i, left) in first.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, right) in second_chars.iter().enumerate() {
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + usize::from(left != *right)),
            );
        }
        previous = current;
    }
    previous.last().copied().unwrap_or(0)
}

/// Quanto il testo letto assomiglia al nome chiesto: (punteggio, somiglianza).
#[allow(dead_code)]
fn name_score(requested: &str, candidate: &str) -> (f64, f64) {
    let wanted = name_tokens(requested);
    let heard = name_tokens(candidate);
    if wanted.is_empty() || heard.is_empty() {
        return (0.0, 0.0);
    }
    let req = wanted.join(" ");
    let cand = heard.join(" ");
    let common = longest_common_subsequence(&req, &cand);
    let sequence = 2.0 * common as f64 / (req.chars().count() + cand.chars().count()).max(1) as f64;
    if req == cand {
        return (100.0, 1.0);
    }
    let mut matched = 0.0;
    let mut total = 0.0;
    for word in &wanted {
        total += word.chars().count() as f64;
        let mut best = 0.0_f64;
        for other in &heard {
            if other == word {
                best = best.max(1.0);
            } else if other.starts_with(word.as_str()) || word.starts_with(other.as_str()) {
                let wl = word.chars().count() as f64;
                let ol = other.chars().count() as f64;
                best = best.max(0.55 + 0.35 * wl.min(ol) / wl.max(ol));
            } else if word.chars().count() >= 4 && other.chars().count() >= 4 {
                let longest = word.chars().count().max(other.chars().count());
                let allowed = if longest < 7 { 1 } else { 2 };
                let distance = edit_distance(word, other);
                if distance <= allowed {
                    best = best.max(0.8 - 0.05 * (distance as f64 - 1.0));
                }
            }
        }
        matched += best * word.chars().count() as f64;
    }
    let mut token_score = if total > 0.0 { matched / total * 100.0 } else { 0.0 };
    if cand.contains(&req) {
        token_score = token_score.max(88.0 + 12.0 * req.chars().count() as f64 / cand.chars().count().max(1) as f64);
    }
    (token_score.max(sequence * 90.0), sequence)
}

#[allow(dead_code)]
fn longest_common_subsequence(first: &str, second: &str) -> usize {
    let a: Vec<char> = first.chars().collect();
    let b: Vec<char> = second.chars().collect();
    let mut previous = vec![0usize; b.len() + 1];
    for ca in &a {
        let mut current = vec![0usize; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            current[j + 1] = if ca == cb {
                previous[j] + 1
            } else {
                previous[j + 1].max(current[j])
            };
        }
        previous = current;
    }
    previous[b.len()]
}

#[allow(dead_code)]
fn display_name(text: &str) -> String {
    let time_words = [
        "ieri", "oggi", "lun", "mar", "mer", "gio", "ven", "sab", "dom", "lunedì", "martedì",
        "mercoledì", "giovedì", "venerdì", "sabato", "domenica",
    ];
    let kept: Vec<&str> = text
        .split_whitespace()
        .filter(|word| {
            let digits = word.chars().filter(|ch| ch.is_ascii_digit()).count();
            let separators = word
                .chars()
                .filter(|ch| *ch == ':' || *ch == '.' || *ch == '/')
                .count();
            let is_time = separators == 1 && digits >= 2 && digits <= 4 && word.len() <= 8;
            let is_date = word.contains('/') && digits >= 3;
            !(is_time || is_date || word.chars().all(|ch| ch.is_ascii_digit()))
                && !time_words.contains(&fold(word).as_str())
        })
        .collect();
    if kept.is_empty() {
        text.trim().to_owned()
    } else {
        kept.join(" ")
    }
}

/// Toglie le anteprime dei messaggi dalla lista chat di WhatsApp.
#[allow(dead_code)]
fn drop_preview_lines(lines: &[OcrLine]) -> Vec<OcrLine> {
    lines
        .iter()
        .filter(|line| {
            !lines.iter().any(|other| {
                !std::ptr::eq(*line, other) && (16..=38).contains(&(line.y1 - other.y1))
            })
        })
        .cloned()
        .collect()
}

// ---------------------------------------------------------------- Spotify

/// Vero se il campo «app» dei metadati media indica Spotify.
#[allow(dead_code)]
fn is_spotify_app(app: &str) -> bool {
    app.to_lowercase().contains("spotify")
}

/// Esito della verifica che i media in riproduzione siano di Spotify.
#[derive(Clone, Debug, PartialEq)]
enum PlaybackState {
    SpotifyPlaying(String),
    OtherApp(String),
    NoSpotify,
    NotPlaying,
}

/// Legge i metadati media (JSON) e dice se sta suonando Spotify.
/// `spotify_window_active` è il ripiego quando i metadati non hanno il campo
/// «app»: vale solo se la finestra in primo piano è di `spotify.exe`.
#[allow(dead_code)]
fn spotify_playback(meta: &str, spotify_window_active: bool) -> PlaybackState {
    let Ok(value) = serde_json::from_str::<Value>(meta.trim()) else {
        return PlaybackState::NotPlaying;
    };
    if value.get("status").and_then(Value::as_str) != Some("Playing") {
        return PlaybackState::NotPlaying;
    }
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let app = value
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !app.is_empty() {
        if is_spotify_app(app) {
            PlaybackState::SpotifyPlaying(title)
        } else {
            PlaybackState::OtherApp(app.to_owned())
        }
    } else if spotify_window_active {
        PlaybackState::SpotifyPlaying(title)
    } else {
        PlaybackState::NoSpotify
    }
}

/// Centro del pulsante «Riproduci»/«Play» trovato dall'OCR nella pagina
/// della playlist. `None` se non c'è: allora si usa la posizione proporzionale.
#[allow(dead_code)]
fn play_button_line(lines: &[OcrLine]) -> Option<(i32, i32)> {
    let mut best: Option<(i32, i32, i32, i32)> = None; // (punteggio, -y, centro x, centro y)
    for line in lines {
        let folded = fold(&line.text);
        let cleaned: String = folded
            .chars()
            .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
            .collect();
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let score = if words.len() == 1 && matches!(words[0], "riproduci" | "play") {
            2
        } else if matches!(words[0], "riproduci" | "play")
            && words.len() <= 3
            && words[1..]
                .iter()
                .all(|word| matches!(*word, "playlist" | "ora" | "il" | "la" | "the" | "now"))
        {
            1
        } else {
            continue;
        };
        let cx = (line.x1 + line.x2) / 2;
        let cy = (line.y1 + line.y2) / 2;
        let candidate = (score, -line.y1, cx, cy);
        if best.map_or(true, |current| candidate > current) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, cx, cy)| (cx, cy))
}

/// Ordina le lettere che l'OCR confonde con i numeri («1v1» letto «ivi»).
#[allow(dead_code)]
fn ocr_key(word: &str) -> String {
    word.chars()
        .map(|ch| match ch {
            '0' => 'o',
            '1' | 'l' | 'i' | '|' => 'i',
            '2' => 'z',
            '3' => 'e',
            '4' => 'a',
            '5' => 's',
            '6' => 'g',
            '7' => 't',
            '8' => 'b',
            other => other,
        })
        .collect()
}

/// Vero se la riga letta dall'OCR riporta esattamente il nome della playlist
/// (maiuscole, accenti, punteggiatura e spazi in più ignorati; «1» e «i/l»
/// confusi dall'OCR valgono uguali).
#[allow(dead_code)]
fn line_matches_playlist_name(name: &str, line: &str) -> bool {
    let wanted: Vec<String> = name_tokens(name).iter().map(|t| ocr_key(t)).collect();
    let heard: Vec<String> = name_tokens(line).iter().map(|t| ocr_key(t)).collect();
    if wanted.is_empty() || wanted.len() != heard.len() {
        return false;
    }
    fn place(index: usize, wanted: &[String], heard: &[String], used: &mut [bool]) -> bool {
        if index == wanted.len() {
            return true;
        }
        for (i, word) in heard.iter().enumerate() {
            if !used[i] && *word == wanted[index] {
                used[i] = true;
                if place(index + 1, wanted, heard, used) {
                    return true;
                }
                used[i] = false;
            }
        }
        false
    }
    let mut used = vec![false; heard.len()];
    place(0, &wanted, &heard, &mut used)
}

/// Riga dei risultati di ricerca che riporta il nome della playlist.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
struct PlaylistRow {
    x: i32,
    y: i32,
    text: String,
    playlist_badge: bool,
}

/// Cerca nell'elenco dei risultati (non nella barra di ricerca in alto e non
/// nelle sezioni laterali) le righe che riportano il nome chiesto. Prima le
/// righe con il badge «Playlist» sulla stessa riga, poi dall'alto in basso.
#[allow(dead_code)]
fn playlist_rows(
    name: &str,
    lines: &[OcrLine],
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Vec<PlaylistRow> {
    let x_min = left + width * 24 / 100;
    let x_max = left + width * 72 / 100;
    let y_min = top + height * 20 / 100;
    let y_max = top + height * 96 / 100;
    let badge_x = left + width * 55 / 100;
    let mut rows: Vec<PlaylistRow> = Vec::new();
    for line in lines {
        let cx = (line.x1 + line.x2) / 2;
        let cy = (line.y1 + line.y2) / 2;
        if line.x1 < x_min || line.x1 > x_max || cy < y_min || cy > y_max {
            continue;
        }
        if !line_matches_playlist_name(name, &line.text) {
            continue;
        }
        let badge = lines.iter().any(|other| {
            other.x1 >= badge_x
                && other.y1 <= line.y2 + 12
                && other.y2 >= line.y1 - 12
                && fold(&other.text)
                    .split_whitespace()
                    .any(|word| word == "playlist")
        });
        rows.push(PlaylistRow {
            x: cx,
            y: cy,
            text: line.text.clone(),
            playlist_badge: badge,
        });
    }
    rows.sort_by(|a, b| b.playlist_badge.cmp(&a.playlist_badge).then(a.y.cmp(&b.y)));
    let mut unique: Vec<PlaylistRow> = Vec::new();
    for row in rows {
        let key = fold(&row.text);
        if !unique.iter().any(|seen| fold(&seen.text) == key) {
            unique.push(row);
        }
    }
    unique
}

/// Vero se la pagina aperta è proprio quella della playlist chiesta: il nome
/// compare nell'intestazione (a sinistra e in alto, non nella barra laterale)
/// e vicino c'è l'etichetta «Playlist».
#[allow(dead_code)]
fn playlist_page_matches(
    name: &str,
    lines: &[OcrLine],
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> bool {
    let x_min = left + width * 8 / 100;
    let x_max = left + width * 72 / 100;
    let title = lines.iter().find(|line| {
        let cx = (line.x1 + line.x2) / 2;
        let cy = (line.y1 + line.y2) / 2;
        line.x1 >= x_min
            && cx < x_max
            && cy > top + height * 10 / 100
            && cy < top + height * 60 / 100
            && line_matches_playlist_name(name, &line.text)
    });
    let Some(title) = title else {
        return false;
    };
    lines.iter().any(|line| {
        line.x1 >= x_min
            && line.x1 < x_max
            && line.y2 <= title.y2 + 12
            && line.y1 >= title.y1 - 170
            && fold(&line.text)
                .split_whitespace()
                .any(|word| word == "playlist")
    })
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    use super::{
        base_name, display_name, drop_preview_lines, fold, name_score, pause,
        play_button_line, playlist_page_matches, playlist_rows, spotify_playback, stop_requested,
        stopped_message, strip_article, Action, OcrLine, PlaybackState, PlaylistRow,
    };
    use std::path::Path;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;

    type Hwnd = *mut c_void;
    type Handle = *mut c_void;
    type EnumWindowsProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
        fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
        fn GetForegroundWindow() -> Hwnd;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn BringWindowToTop(hwnd: Hwnd) -> i32;
        fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn GetWindowTextW(hwnd: Hwnd, buffer: *mut u16, max: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn EnumWindows(callback: EnumWindowsProc, lparam: isize) -> i32;
        fn OpenClipboard(hwnd: Hwnd) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: Handle) -> Handle;
        fn GetClipboardData(format: u32) -> Handle;
        fn CloseClipboard() -> i32;
        fn GetDesktopWindow() -> Hwnd;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
        fn GlobalLock(handle: Handle) -> *mut c_void;
        fn GlobalUnlock(handle: Handle) -> i32;
        fn GlobalFree(handle: Handle) -> Handle;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            buffer: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: Hwnd,
            verb: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn window_title(hwnd: Hwnd) -> String {
        unsafe {
            let length = GetWindowTextLengthW(hwnd);
            if length <= 0 {
                return String::new();
            }
            let mut buffer = vec![0u16; (length + 1) as usize];
            let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), length + 1);
            String::from_utf16_lossy(&buffer[..copied.max(0) as usize])
        }
    }

    static FOUND_WINDOWS: Mutex<Vec<(isize, String)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn collect_window(hwnd: Hwnd, _lparam: isize) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let title = window_title(hwnd).trim().to_owned();
                if !title.is_empty() {
                    if let Ok(mut list) = FOUND_WINDOWS.lock() {
                        list.push((hwnd as isize, title));
                    }
                }
            }
        }
        1
    }

    fn list_windows() -> Vec<(isize, String)> {
        if let Ok(mut list) = FOUND_WINDOWS.lock() {
            list.clear();
        }
        unsafe {
            EnumWindows(collect_window, 0);
        }
        FOUND_WINDOWS.lock().map(|list| list.clone()).unwrap_or_default()
    }

    fn foreground_title() -> String {
        unsafe { window_title(GetForegroundWindow()) }
    }

    fn is_foreground(hwnd: Hwnd) -> bool {
        unsafe { GetForegroundWindow() == hwnd }
    }

    fn bring_to_front(hwnd: Hwnd) {
        unsafe {
            ShowWindow(hwnd, 9); // SW_RESTORE
            std::thread::sleep(std::time::Duration::from_millis(100));
            let foreground = GetForegroundWindow();
            let foreground_thread = GetWindowThreadProcessId(foreground, std::ptr::null_mut());
            let current_thread = GetCurrentThreadId();
            let mut attached = false;
            if foreground_thread != 0 && foreground_thread != current_thread {
                attached = AttachThreadInput(current_thread, foreground_thread, 1) != 0;
            }
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if attached {
                AttachThreadInput(current_thread, foreground_thread, 0);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            if !is_foreground(hwnd) {
                keybd_event(0x12, 0, 0, 0);
                keybd_event(0x12, 0, KEYEVENTF_KEYUP, 0);
                SetForegroundWindow(hwnd);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }

    fn focus_window(
        needle: &str,
        timeout: f32,
        config_path: &Path,
        started: u128,
    ) -> Result<Option<String>, String> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Err("Indica il titolo della finestra da mettere in primo piano.".to_owned());
        }
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_secs_f32(timeout.clamp(0.5, 20.0));
        loop {
            if stop_requested(config_path, started) {
                return Err(stopped_message());
            }
            for (hwnd, title) in list_windows() {
                if title.to_lowercase().contains(&needle) {
                    bring_to_front(hwnd as Hwnd);
                    return Ok(Some(title));
                }
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            pause(0.25, config_path, started)?;
        }
    }

    fn window_rect(title_part: &str) -> Option<(Hwnd, Rect)> {
        let needle = title_part.to_lowercase();
        for (hwnd, title) in list_windows() {
            if title.to_lowercase().contains(&needle) {
                let mut rect = Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                let ok = unsafe { GetWindowRect(hwnd as Hwnd, &mut rect) };
                if ok != 0 {
                    return Some((hwnd as Hwnd, rect));
                }
                return None;
            }
        }
        None
    }

    /// Nome dell'eseguibile di un processo, in minuscolo (es. «spotify.exe»).
    fn process_file_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let handle = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if handle.is_null() {
                return None;
            }
            let mut buffer = vec![0u16; 512];
            let mut length = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
            CloseHandle(handle);
            if ok == 0 || length == 0 {
                return None;
            }
            let path = String::from_utf16_lossy(&buffer[..length as usize]);
            Some(
                path.rsplit(['\\', '/'])
                    .next()
                    .unwrap_or("")
                    .to_lowercase(),
            )
        }
    }

    /// Finestra principale di un'app cercata per nome di processo.
    /// Serve per Spotify: il titolo della finestra diventa il nome del brano.
    fn app_window(
        file_name: &str,
        timeout: f32,
        config_path: &Path,
        started: u128,
    ) -> Result<Option<Hwnd>, String> {
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_secs_f32(timeout.clamp(0.5, 20.0));
        loop {
            if stop_requested(config_path, started) {
                return Err(stopped_message());
            }
            for (hwnd, _title) in list_windows() {
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(hwnd as Hwnd, &mut pid);
                }
                if process_file_name(pid).as_deref() == Some(file_name) {
                    return Ok(Some(hwnd as Hwnd));
                }
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            pause(0.25, config_path, started)?;
        }
    }

    /// Vero se la finestra in primo piano appartiene a `spotify.exe`.
    fn foreground_is_spotify() -> bool {
        unsafe {
            let hwnd = GetForegroundWindow();
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            process_file_name(pid).as_deref() == Some("spotify.exe")
        }
    }

    fn hwnd_rect(hwnd: Hwnd) -> Option<Rect> {
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let ok = unsafe { GetWindowRect(hwnd, &mut rect) };
        if ok == 0 {
            return None;
        }
        Some(rect)
    }

    // ------------------------------------------------------------ appunti

    fn open_clipboard() -> bool {
        for _ in 0..20 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    fn set_clipboard(text: &str) -> Result<(), String> {
        let data: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = data.len() * 2;
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if handle.is_null() {
                return Err("Memoria insufficiente per gli appunti.".to_owned());
            }
            let pointer = GlobalLock(handle) as *mut u16;
            if pointer.is_null() {
                GlobalFree(handle);
                return Err("Memoria insufficiente per gli appunti.".to_owned());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), pointer, data.len());
            GlobalUnlock(handle);
            if !open_clipboard() {
                GlobalFree(handle);
                return Err("Appunti occupati da un altro programma.".to_owned());
            }
            EmptyClipboard();
            let result = SetClipboardData(CF_UNICODETEXT, handle);
            CloseClipboard();
            if result.is_null() {
                GlobalFree(handle);
                return Err("Scrittura negli appunti non riuscita.".to_owned());
            }
        }
        Ok(())
    }

    fn get_clipboard() -> Option<String> {
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                CloseClipboard();
                return None;
            }
            let pointer = GlobalLock(handle) as *const u16;
            let text = if pointer.is_null() {
                None
            } else {
                let mut length = 0usize;
                while *pointer.add(length) != 0 && length < 1_000_000 {
                    length += 1;
                }
                Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                    pointer, length,
                )))
            };
            GlobalUnlock(handle);
            CloseClipboard();
            text
        }
    }

    // ------------------------------------------------------------ tastiera e mouse

    fn vk(name: &str) -> Option<u8> {
        let key = name.trim().to_lowercase();
        let code = match key.as_str() {
            "enter" | "invio" => 0x0D,
            "tab" => 0x09,
            "esc" | "escape" => 0x1B,
            "backspace" => 0x08,
            "delete" | "canc" => 0x2E,
            "space" | "spazio" => 0x20,
            "up" | "su" => 0x26,
            "down" | "giu" | "giù" => 0x28,
            "left" | "sinistra" => 0x25,
            "right" | "destra" => 0x27,
            "home" => 0x24,
            "end" | "fine" => 0x23,
            "ctrl" | "control" => 0x11,
            "alt" => 0x12,
            "shift" => 0x10,
            "f1" => 0x70,
            "f2" => 0x71,
            "f3" => 0x72,
            "f4" => 0x73,
            "f5" => 0x74,
            "f6" => 0x75,
            "f7" => 0x76,
            "f8" => 0x77,
            "f9" => 0x78,
            "f10" => 0x79,
            "f11" => 0x7A,
            "f12" => 0x7B,
            _ => {
                let mut chars = key.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) if ch.is_ascii_alphanumeric() => ch.to_ascii_uppercase() as u8,
                    _ => return None,
                }
            }
        };
        Some(code)
    }

    fn press_keys(
        combo: &str,
        config_path: &Path,
        started: u128,
    ) -> Result<(), String> {
        let parts: Vec<&str> = combo
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() || parts.len() > 4 {
            return Err("Combinazione di tasti non valida.".to_owned());
        }
        let mut codes = Vec::new();
        for part in parts {
            codes.push(vk(part).ok_or_else(|| format!("Tasto non riconosciuto: {part}"))?);
        }
        let mut pressed: Vec<u8> = Vec::new();
        let result = (|| -> Result<(), String> {
            for code in &codes {
                if stop_requested(config_path, started) {
                    return Err(stopped_message());
                }
                unsafe { keybd_event(*code, 0, 0, 0) };
                pressed.push(*code);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(())
        })();
        for code in pressed.into_iter().rev() {
            unsafe { keybd_event(code, 0, KEYEVENTF_KEYUP, 0) };
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        result
    }

    fn paste(text: &str, config_path: &Path, started: u128) -> Result<(), String> {
        let previous = get_clipboard();
        set_clipboard(text)?;
        pause(0.15, config_path, started)?;
        let result = press_keys("ctrl+v", config_path, started);
        let _ = pause(0.2, config_path, started);
        if let Some(previous) = previous {
            let _ = set_clipboard(&previous);
        }
        result
    }

    fn click_at(x: i32, y: i32, config_path: &Path, started: u128) -> Result<(), String> {
        unsafe {
            SetCursorPos(x, y);
        }
        pause(0.1, config_path, started)?;
        unsafe {
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        }
        pause(0.05, config_path, started)?;
        unsafe {
            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
        }
        Ok(())
    }

    // ------------------------------------------------------------ app e finestre

    /// Pulsante grande «Play» della pagina playlist, in millesimi del
    /// rettangolo della finestra Spotify (100‰ da sinistra, 419‰ dall'alto:
    /// centro misurato del pulsante verde). Si usa solo come ultimo ripiego,
    /// dopo il controllo del nome della pagina.
    const PLAY_BUTTON_X_PER_MILLE: i32 = 100;
    const PLAY_BUTTON_Y_PER_MILLE: i32 = 419;

    fn play_playlist(name: &str, config_path: &Path, started: u128) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Indica il nome della playlist da riprodurre su Spotify.".to_owned());
        }
        // 1. Spotify aperto e in primo piano (cercato per processo: il titolo
        //    della finestra cambia e diventa il nome del brano in ascolto).
        let mut found_window = app_window("spotify.exe", 2.0, config_path, started)?;
        let mut opened_now = false;
        if found_window.is_none() {
            open_app("spotify")?;
            // L'avvio a freddo di Spotify può superare gli 8 secondi: aspetta
            // fino a 20 secondi la finestra prima di dire che non c'è.
            found_window = app_window("spotify.exe", 20.0, config_path, started)?;
            opened_now = found_window.is_some();
        }
        let Some(mut hwnd) = found_window else {
            return Err("Spotify non trovato: controlla che sia aperto o installato.".to_owned());
        };
        bring_to_front(hwnd);
        // Dopo un avvio a freddo la finestra compare prima che l'interfaccia
        // sia pronta: aspetta, altrimenti Ctrl+K e la ricerca vanno persi.
        pause(if opened_now { 4.0 } else { 0.4 }, config_path, started)?;
        if !is_foreground(hwnd) {
            bring_to_front(hwnd);
            pause(0.3, config_path, started)?;
        }
        // 2. Cerca la playlist: Ctrl+K, incolla il nome e aspetta i risultati.
        press_keys("ctrl+k", config_path, started)?;
        pause(0.5, config_path, started)?;
        paste(name, config_path, started)?;
        pause(1.4, config_path, started)?;
        // 3. Legge l'elenco dei risultati, sceglie la riga con il nome giusto
        //    (non la prima a caso), la apre e controlla la pagina.
        let mut tried_rows: Vec<String> = Vec::new();
        let mut opened_page: Option<(Rect, Vec<OcrLine>)> = None;
        'search: for scan in 0..3 {
            let Some(first) = hwnd_rect(hwnd) else {
                return Err("Finestra di Spotify non trovata dopo la ricerca.".to_owned());
            };
            let first_width = (first.right - first.left).max(1);
            let first_height = (first.bottom - first.top).max(1);
            if first_width < 300 || first_height < 200 || first.left < -10000 {
                // La finestra si è ridotta a icona: prova a riprenderla.
                if let Ok(Some(other)) = app_window("spotify.exe", 1.0, config_path, started) {
                    hwnd = other;
                    bring_to_front(hwnd);
                    pause(0.8, config_path, started)?;
                }
            }
            let Some(rect) = hwnd_rect(hwnd) else {
                return Err("Finestra di Spotify non trovata dopo la ricerca.".to_owned());
            };
            let width = (rect.right - rect.left).max(1);
            let height = (rect.bottom - rect.top).max(1);
            if width < 300 || height < 200 || rect.left < -10000 {
                continue;
            }
            let lines = ocr_lines(rect.left, rect.top, width, height, config_path, started)?;
            let rows = playlist_rows(name, &lines, rect.left, rect.top, width, height);
            let pending: Vec<PlaylistRow> = rows
                .into_iter()
                .filter(|row| !tried_rows.contains(&fold(&row.text)))
                .collect();
            if pending.is_empty() {
                if scan == 2 {
                    break;
                }
                // La riga giusta non è visibile: scorri l'elenco dei risultati.
                unsafe {
                    SetCursorPos(
                        rect.left + width * 48 / 100,
                        rect.top + height * 55 / 100,
                    );
                }
                pause(0.15, config_path, started)?;
                unsafe {
                    mouse_event(MOUSEEVENTF_WHEEL, 0, 0, (-120 * 4i32) as u32, 0);
                }
                pause(0.8, config_path, started)?;
                continue;
            }
            for row in pending {
                tried_rows.push(fold(&row.text));
                click_at(row.x, row.y, config_path, started)?;
                pause(2.2, config_path, started)?;
                let mut ok = false;
                for check in 0..2 {
                    if check == 1 {
                        pause(0.7, config_path, started)?;
                    }
                    let Some(page_rect) = hwnd_rect(hwnd) else { break };
                    let w = (page_rect.right - page_rect.left).max(1);
                    let h = (page_rect.bottom - page_rect.top).max(1);
                    let page =
                        ocr_lines(page_rect.left, page_rect.top, w, h, config_path, started)?;
                    if playlist_page_matches(name, &page, page_rect.left, page_rect.top, w, h) {
                        opened_page = Some((page_rect, page));
                        ok = true;
                        break;
                    }
                }
                if ok {
                    break 'search;
                }
                // Pagina sbagliata: torna ai risultati con una nuova ricerca e
                // prova un'altra riga, se c'è.
                press_keys("ctrl+k", config_path, started)?;
                pause(0.5, config_path, started)?;
                press_keys("ctrl+a", config_path, started)?;
                pause(0.1, config_path, started)?;
                paste(name, config_path, started)?;
                pause(1.4, config_path, started)?;
                break;
            }
        }
        let Some((rect, lines)) = opened_page else {
            if tried_rows.is_empty() {
                return Err(format!(
                    "Playlist «{name}» non trovata su Spotify: controlla il nome."
                ));
            }
            return Err(format!(
                "Ho trovato «{name}» nella ricerca, ma la pagina aperta non è quella playlist: nessuna azione avviata."
            ));
        };
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        // 4. Clic sul pulsante di riproduzione: prima il pulsante trovato
        //    dall'OCR («Riproduci»/«Play»); solo se non c'è, e dopo aver
        //    controllato il nome della pagina, la posizione nella finestra.
        let click = match play_button_line(&lines) {
            Some(point) => point,
            None => {
                let dx = (width * PLAY_BUTTON_X_PER_MILLE / 1000).min((width - 10).max(1));
                let dy = (height * PLAY_BUTTON_Y_PER_MILLE / 1000).min((height - 10).max(1));
                (rect.left + dx, rect.top + dy)
            }
        };
        // 5. Conferma che Spotify stia suonando. Se il clic non avvia la
        //    riproduzione, riprova una volta sulla stessa posizione.
        let mut other_app: Option<String> = None;
        for attempt in 0..2 {
            click_at(click.0, click.1, config_path, started)?;
            let wait = if attempt == 0 { 2.5 } else { 5.0 };
            let deadline = std::time::Instant::now()
                + std::time::Duration::from_secs_f32(wait);
            loop {
                if stop_requested(config_path, started) {
                    return Err(stopped_message());
                }
                if let Ok(meta) = crate::media_windows::metadata() {
                    match spotify_playback(&meta, foreground_is_spotify()) {
                        PlaybackState::SpotifyPlaying(title) => {
                            if title.is_empty() {
                                return Ok(format!("Playlist «{name}» avviata su Spotify."));
                            }
                            return Ok(format!(
                                "Playlist «{name}» avviata su Spotify: {title}."
                            ));
                        }
                        PlaybackState::OtherApp(app) => other_app = Some(app),
                        PlaybackState::NoSpotify | PlaybackState::NotPlaying => {}
                    }
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
                pause(0.6, config_path, started)?;
            }
            if attempt == 0 {
                pause(0.3, config_path, started)?;
            }
        }
        if let Some(app) = other_app {
            return Err(format!(
                "Playlist «{name}» non avviata: i media in riproduzione sono di «{app}», non di Spotify."
            ));
        }
        Err(format!(
            "Ho aperto la playlist «{name}» e cliccato su Riproduci, ma Spotify non risulta in riproduzione."
        ))
    }

    fn open_app(name: &str) -> Result<String, String> {
        let raw = strip_article(name);
        if raw.is_empty() {
            return Err("Indica quale app aprire.".to_owned());
        }
        let key = raw.to_lowercase();
        let known: Option<(&str, &str)> = match key.as_str() {
            "whatsapp" => Some(("appid", "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")),
            "telegram" => Some(("appid", "38833FF26BA1D.UnigramPreview_g9c9v27vpyspw!App")),
            "spotify" => Some(("appid", "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify")),
            "discord" => Some(("appid", "com.squirrel.Discord.Discord")),
            "chrome" | "google chrome" => Some(("appid", "Chrome")),
            "edge" | "microsoft edge" => Some(("appid", "MSEdge")),
            "notepad" | "blocco note" | "blocconote" => Some(("exe", "notepad.exe")),
            "calculator" | "calcolatrice" => Some(("exe", "calc.exe")),
            "paint" => Some(("exe", "mspaint.exe")),
            "esplora file" | "file explorer" => Some(("exe", "explorer.exe")),
            "cmd" | "terminale" => Some(("exe", "cmd.exe")),
            "impostazioni" | "settings" => Some((
                "appid",
                "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            )),
            _ => None,
        };
        if let Some((kind, target)) = known {
            let mut command = if kind == "appid" {
                let mut cmd = Command::new("explorer.exe");
                cmd.arg(format!("shell:AppsFolder\\{target}"));
                cmd
            } else {
                let mut cmd = Command::new("cmd");
                cmd.args(["/c", "start", "", target]);
                cmd
            };
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|error| format!("Non riesco ad aprire {raw}: {error}"))?;
            return Ok(key);
        }
        if Path::new(raw).exists() {
            let verb = wide("open");
            let file = wide(raw);
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                )
            };
            if result as isize > 32 {
                return Ok(raw.to_owned());
            }
            return Err(format!("Non riesco ad aprire «{raw}»."));
        }
        let mut command = Command::new("cmd");
        command
            .args(["/c", "start", "", raw])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|_| {
                format!(
                    "App non conosciuta: {raw}. Puoi indicare notepad, calcolatrice, paint, esplora file, chrome, edge, whatsapp, spotify, telegram, discord, impostazioni oppure il percorso completo."
                )
            })?;
        Ok(base_name(raw))
    }

    fn open_url(url: &str) -> Result<String, String> {
        let value = url.trim();
        if !(value.to_lowercase().starts_with("http://")
            || value.to_lowercase().starts_with("https://"))
        {
            return Err("Indirizzo web non valido: servono http:// o https://.".to_owned());
        }
        let verb = wide("open");
        let file = wide(value);
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize > 32 {
            Ok(value.to_owned())
        } else {
            Err(format!("Non riesco ad aprire l'indirizzo {value}."))
        }
    }

    // ------------------------------------------------------------ OCR

    const OCR_SCRIPT: &str = r#"param([int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0)
# Legge il testo in una zona dello schermo con il motore OCR di Windows.
# Stampa una riga per ogni riga di testo: x1<TAB>y1<TAB>x2<TAB>y2<TAB>testo
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
if ($W -le 0 -or $H -le 0) {
    $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $X = $bounds.X; $Y = $bounds.Y; $W = $bounds.Width; $H = $bounds.Height
}
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Storage.StorageFile, Windows.Foundation, ContentType = WindowsRuntime]
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq "AsTask" -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq "IAsyncOperation``1"
})[0]
function Await($operation, $type) {
    $asTask = $asTaskGeneric.MakeGenericMethod($type)
    $task = $asTask.Invoke($null, @($operation))
    $null = $task.Wait(-1)
    $task.Result
}
$path = Join-Path $env:TEMP ("nokk-ocr-" + $PID + ".png")
$bitmap = New-Object System.Drawing.Bitmap $W, $H
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.CopyFromScreen($X, $Y, 0, 0, (New-Object System.Drawing.Size $W, $H))
$bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
$graphics.Dispose()
$bitmap.Dispose()
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if ($null -eq $engine) {
    [Console]::Error.WriteLine("Motore OCR di Windows non disponibile.")
    exit 1
}
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$software = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$result = Await ($engine.RecognizeAsync($software)) ([Windows.Media.Ocr.OcrResult])
foreach ($line in $result.Lines) {
    $words = $line.Words
    if ($words.Count -eq 0) { continue }
    $minX = [double]::MaxValue; $minY = [double]::MaxValue; $maxX = 0.0; $maxY = 0.0
    foreach ($word in $words) {
        $r = $word.BoundingRect
        if ($r.X -lt $minX) { $minX = $r.X }
        if ($r.Y -lt $minY) { $minY = $r.Y }
        if ($r.X + $r.Width -gt $maxX) { $maxX = $r.X + $r.Width }
        if ($r.Y + $r.Height -gt $maxY) { $maxY = $r.Y + $r.Height }
    }
    Write-Output ("{0}`t{1}`t{2}`t{3}`t{4}" -f [int]($X + $minX), [int]($Y + $minY), [int]($X + $maxX), [int]($Y + $maxY), $line.Text)
}
$stream.Dispose()
Remove-Item $path -ErrorAction SilentlyContinue
"#;

    fn ocr_lines(
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        config_path: &Path,
        started: u128,
    ) -> Result<Vec<OcrLine>, String> {
        let script_path = std::env::temp_dir().join("nokk-desktop-ocr.ps1");
        std::fs::write(&script_path, OCR_SCRIPT)
            .map_err(|error| format!("Script OCR non scrivibile: {error}"))?;
        let mut child = Command::new("powershell")
            .arg("-NoProfile")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-File")
            .arg(&script_path)
            .arg(x.to_string())
            .arg(y.to_string())
            .arg(width.to_string())
            .arg(height.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| format!("PowerShell non disponibile per l'OCR: {error}"))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if stop_requested(config_path, started) {
                        let _ = child.kill();
                        return Err(stopped_message());
                    }
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        return Err("OCR non riuscito: tempo scaduto.".to_owned());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => return Err(format!("OCR non riuscito: {error}")),
            }
        }
        let mut stdout = String::new();
        if let Some(mut pipe) = child.stdout.take() {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            stdout = String::from_utf8_lossy(&bytes).to_string();
        }
        let mut lines = Vec::new();
        for line in stdout.lines() {
            let parts: Vec<&str> = line.splitn(5, '\t').collect();
            if parts.len() != 5 {
                continue;
            }
            let parsed: Option<(i32, i32, i32, i32)> = (|| {
                Some((
                    parts[0].trim().parse().ok()?,
                    parts[1].trim().parse().ok()?,
                    parts[2].trim().parse().ok()?,
                    parts[3].trim().parse().ok()?,
                ))
            })();
            if let Some((x1, y1, x2, y2)) = parsed {
                let text = parts[4].trim().to_owned();
                if !text.is_empty() {
                    lines.push(OcrLine {
                        x1,
                        y1,
                        x2,
                        y2,
                        text,
                    });
                }
            }
        }
        Ok(lines)
    }

    fn read_screen(config_path: &Path, started: u128) -> Result<String, String> {
        let lines = ocr_lines(0, 0, 0, 0, config_path, started)?;
        if lines.is_empty() {
            return Ok("Non ho trovato testo sullo schermo.".to_owned());
        }
        let text: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        let joined = text.join("\n");
        let short: String = joined.chars().take(4000).collect();
        Ok(format!("Testo letto dallo schermo:\n{short}"))
    }

    fn screenshot(config_path: &Path) -> Result<String, String> {
        let shot = crate::capture::capture()?;
        let folder = config_path
            .parent()
            .map(|parent| parent.join("screenshots"))
            .unwrap_or_else(|| std::env::temp_dir().join("nokk-screenshots"));
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("Cartella screenshot non scrivibile: {error}"))?;
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_millis())
            .unwrap_or_default();
        let path = folder.join(format!("schermata-{millis}.png"));
        std::fs::write(&path, &shot.bytes)
            .map_err(|error| format!("Screenshot non salvato: {error}"))?;
        Ok(format!(
            "Schermata salvata in {} ({}×{}).",
            path.display(),
            shot.width,
            shot.height
        ))
    }

    // ------------------------------------------------------------ WhatsApp

    fn whatsapp_in_front() -> bool {
        foreground_title().to_lowercase().contains("whatsapp")
    }

    fn whatsapp_clear_search(left: i32, top: i32, config_path: &Path, started: u128) -> Result<(), String> {
        click_at(left + 232, top + 142, config_path, started)?;
        pause(0.25, config_path, started)?;
        press_keys("ctrl+a", config_path, started)?;
        pause(0.1, config_path, started)?;
        press_keys("backspace", config_path, started)?;
        pause(0.2, config_path, started)?;
        press_keys("esc", config_path, started)
    }

    fn whatsapp_header_matches(left: i32, top: i32, names: &[&str], config_path: &Path, started: u128) -> Result<bool, String> {
        let lines = ocr_lines(left + 400, top + 20, 430, 95, config_path, started)?;
        for line in lines {
            for name in names {
                if name_score(name, &line.text).0 >= 65.0 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn whatsapp_open_contact(
        contact: &str,
        config_path: &Path,
        started: u128,
    ) -> Result<(i32, i32, String), String> {
        if !whatsapp_in_front() {
            return Err("WhatsApp non è in primo piano: nessun messaggio è stato inviato.".to_owned());
        }
        let Some((_hwnd, rect)) = window_rect("whatsapp") else {
            return Err("Finestra di WhatsApp non trovata.".to_owned());
        };
        let (left, top, bottom) = (rect.left, rect.top, rect.bottom);
        click_at(left + 232, top + 142, config_path, started)?;
        pause(0.4, config_path, started)?;
        if !whatsapp_in_front() {
            return Err("WhatsApp non è più in primo piano: nessun messaggio è stato inviato.".to_owned());
        }
        press_keys("ctrl+a", config_path, started)?;
        pause(0.1, config_path, started)?;
        paste(contact, config_path, started)?;
        pause(1.8, config_path, started)?;
        if !whatsapp_in_front() {
            return Err("WhatsApp non è più in primo piano: nessun messaggio è stato inviato.".to_owned());
        }
        let list_x = left + 95;
        let list_y = top + 222;
        let list_width = 290;
        let list_height = (bottom - list_y - 8).clamp(120, 720);
        let mut candidates: Vec<(f64, f64, String, i32, i32)> = Vec::new();
        for _attempt in 0..3 {
            let lines = ocr_lines(list_x, list_y, list_width, list_height, config_path, started)?;
            for line in drop_preview_lines(&lines) {
                let (score, sequence) = name_score(contact, &line.text);
                if score >= 65.0 {
                    candidates.push((score, sequence, line.text, line.y1, line.y2));
                }
            }
            if !candidates.is_empty() {
                break;
            }
            pause(0.8, config_path, started)?;
        }
        if candidates.is_empty() {
            let _ = whatsapp_clear_search(left, top, config_path, started);
            return Err(format!(
                "Non ho trovato nessun contatto che assomigli a «{contact}»: nessun messaggio è stato inviato. Controlla il nome del contatto in WhatsApp."
            ));
        }
        candidates.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut chosen_name: Option<String> = None;
        for (_score, _sequence, text, y1, y2) in candidates.iter().take(3) {
            let chosen = display_name(text);
            chosen_name = Some(chosen.clone());
            click_at(left + 232, (y1 + y2) / 2, config_path, started)?;
            pause(1.3, config_path, started)?;
            if !whatsapp_in_front() {
                return Err("WhatsApp non è più in primo piano: nessun messaggio è stato inviato.".to_owned());
            }
            let mut opened = whatsapp_header_matches(left, top, &[contact, &chosen], config_path, started)?;
            if !opened {
                pause(0.7, config_path, started)?;
                opened = whatsapp_header_matches(left, top, &[contact, &chosen], config_path, started)?;
            }
            if opened {
                return Ok((left, bottom, chosen));
            }
        }
        let _ = whatsapp_clear_search(left, top, config_path, started);
        Err(format!(
            "Ho trovato «{}» ma la conversazione non si è aperta: nessun messaggio è stato inviato.",
            chosen_name.unwrap_or_else(|| contact.to_owned())
        ))
    }

    fn whatsapp_send(contact: &str, message: &str, config_path: &Path, started: u128) -> Result<String, String> {
        let contact = contact.split_whitespace().collect::<Vec<_>>().join(" ");
        let message = message.trim();
        if contact.is_empty() {
            return Err("Indica a chi inviare il messaggio.".to_owned());
        }
        if message.is_empty() {
            return Err("Indica il testo del messaggio.".to_owned());
        }
        if message.chars().count() > 3000 {
            return Err("Il messaggio è troppo lungo (massimo 3000 caratteri).".to_owned());
        }
        open_app("whatsapp")?;
        let title = focus_window("whatsapp", 15.0, config_path, started)?;
        if title.is_none() {
            return Err("WhatsApp Desktop non si è aperto. Controlla che sia installato e con l'accesso già fatto.".to_owned());
        }
        pause(1.2, config_path, started)?;
        let (left, bottom, chosen) = whatsapp_open_contact(&contact, config_path, started)?;
        click_at(left + 887, bottom - 59, config_path, started)?;
        pause(0.4, config_path, started)?;
        if !whatsapp_in_front() {
            return Err("WhatsApp non è più in primo piano: nessun messaggio è stato inviato.".to_owned());
        }
        paste(message, config_path, started)?;
        pause(0.4, config_path, started)?;
        if !whatsapp_in_front() {
            let _ = press_keys("ctrl+a", config_path, started);
            let _ = press_keys("backspace", config_path, started);
            return Err("WhatsApp non è più in primo piano: il messaggio non è stato inviato.".to_owned());
        }
        press_keys("enter", config_path, started)?;
        pause(0.5, config_path, started)?;
        Ok(format!(
            "Messaggio inviato a «{chosen}» (contatto più compatibile con «{contact}»)."
        ))
    }

    // ------------------------------------------------------------ azione

    pub fn run(action: &Action, config_path: &Path, started: u128) -> Result<String, String> {
        match action {
            Action::Screenshot => screenshot(config_path),
            Action::ReadScreen => read_screen(config_path, started),
            Action::MoveMouse { x, y } => {
                unsafe {
                    SetCursorPos(*x, *y);
                }
                Ok(format!("Mouse spostato a {x}, {y}."))
            }
            Action::Click { x, y } => {
                let (px, py) = match (x, y) {
                    (Some(x), Some(y)) => (*x, *y),
                    _ => {
                        let mut point = Point { x: 0, y: 0 };
                        unsafe {
                            GetCursorPos(&mut point);
                        }
                        (point.x, point.y)
                    }
                };
                click_at(px, py, config_path, started)?;
                Ok(format!("Clic a {px}, {py}."))
            }
            Action::TypeText { text, submit } => {
                if text.is_empty() {
                    return Err("Indica il testo da scrivere.".to_owned());
                }
                if text.chars().count() > 4000 {
                    return Err("Testo troppo lungo (massimo 4000 caratteri).".to_owned());
                }
                paste(text, config_path, started)?;
                if *submit {
                    pause(0.15, config_path, started)?;
                    press_keys("enter", config_path, started)?;
                }
                Ok(format!("Testo scritto: {}", text.chars().take(200).collect::<String>()))
            }
            Action::PressKey { combo } => {
                press_keys(combo, config_path, started)?;
                Ok(format!("Tasto premuto: {combo}."))
            }
            Action::OpenApp { name } => {
                let opened = open_app(name)?;
                Ok(format!("App aperta: {opened}."))
            }
            Action::OpenUrl { url } => {
                let opened = open_url(url)?;
                Ok(format!("Sito aperto: {opened}."))
            }
            Action::PlayPlaylist { name } => play_playlist(name, config_path, started),
            Action::FocusWindow { title } => match focus_window(title, 8.0, config_path, started)? {
                Some(found) => Ok(format!("Finestra in primo piano: {found}.")),
                None => Err(format!("Finestra non trovata: {title}.")),
            },
            Action::ListWindows => {
                let titles: Vec<String> = list_windows().into_iter().map(|(_, title)| title).take(40).collect();
                if titles.is_empty() {
                    return Ok("Nessuna finestra aperta.".to_owned());
                }
                Ok(format!("Finestre aperte:\n{}", titles.join("\n")))
            }
            Action::WhatsApp { contact, message } => {
                whatsapp_send(contact, message, config_path, started)
            }
            Action::Wait { .. } | Action::Stop => Ok(String::new()),
        }
    }

    // La finestra desktop serve solo a `OpenClipboard(None)`: tenere un
    // riferimento evita avvisi di codice non usato sul puntatore nativo.
    #[allow(dead_code)]
    fn desktop_window() -> Hwnd {
        unsafe { GetDesktopWindow() }
    }
}

// ---------------------------------------------------------------- test

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(name: &str) -> PathBuf {
        // Una cartella per test: log e arresto non si mescolano fra test in parallelo.
        let dir = std::env::temp_dir().join(format!(
            "nokk-desktop-{name}-{}-{}",
            std::process::id(),
            now_nanos()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("dock.json");
        let _ = std::fs::remove_file(log_path(&path));
        let _ = std::fs::remove_file(stop_path(&path));
        path
    }

    #[test]
    fn articles_are_removed_only_before_a_whole_word() {
        assert_eq!(strip_article("il blocco note"), "blocco note");
        assert_eq!(strip_article("lo notepad"), "notepad");
        assert_eq!(strip_article("la calcolatrice"), "calcolatrice");
        assert_eq!(strip_article("l'esplora file"), "esplora file");
        assert_eq!(strip_article("l\u{2019}esplora file"), "esplora file");
        assert_eq!(strip_article("i impostazioni"), "impostazioni");
        assert_eq!(strip_article("gli strumenti"), "strumenti");
        assert_eq!(strip_article("le impostazioni"), "impostazioni");
        assert_eq!(strip_article("un blocco note"), "blocco note");
        assert_eq!(strip_article("una calcolatrice"), "calcolatrice");
        assert_eq!(strip_article("uno notepad"), "notepad");
        assert_eq!(strip_article("blocco note"), "blocco note");
        assert_eq!(strip_article("lampada"), "lampada");
        assert_eq!(strip_article("limone"), "limone");
        assert_eq!(strip_article("il"), "il");
    }

    #[test]
    fn desktop_mode_defaults_to_off_and_round_trips() {
        assert_eq!(DesktopMode::from_root(&json!({})), DesktopMode::Off);
        assert_eq!(DesktopMode::from_root(&json!({"nokk": {"desktop": "boh"}})), DesktopMode::Off);
        assert_eq!(DesktopMode::from_root(&json!({"nokk": {"desktop": "ask"}})), DesktopMode::Ask);
        assert_eq!(DesktopMode::from_root(&json!({"nokk": {"desktop": "on"}})), DesktopMode::On);
        let mut root = json!({"theme": {"preset": "mint"}});
        DesktopMode::Ask.write_to(&mut root);
        assert_eq!(root["nokk"]["desktop"], json!("ask"));
        assert_eq!(root["theme"]["preset"], json!("mint"));
        DesktopMode::Off.write_to(&mut root);
        assert_eq!(DesktopMode::from_root(&root), DesktopMode::Off);
    }

    #[test]
    fn off_never_runs_ask_waits_for_yes_on_runs() {
        assert!(!allowed(DesktopMode::Off, None));
        assert!(!allowed(DesktopMode::Off, Some(true)));
        assert!(!allowed(DesktopMode::Ask, None));
        assert!(!allowed(DesktopMode::Ask, Some(false)));
        assert!(allowed(DesktopMode::Ask, Some(true)));
        assert!(allowed(DesktopMode::On, None));
        assert!(allowed(DesktopMode::On, Some(false)));

        let request = Request {
            action: Action::Click { x: Some(10), y: Some(20) },
            summary: "Cliccare a 10, 20".to_owned(),
        };
        assert!(matches!(gate(DesktopMode::Off, request.clone()), Gate::Refused(_)));
        assert!(matches!(gate(DesktopMode::Ask, request.clone()), Gate::Confirm(_)));
        assert!(matches!(gate(DesktopMode::On, request), Gate::Run(_)));
    }

    #[test]
    fn stop_always_passes_even_when_off() {
        let stop = Request {
            action: Action::Stop,
            summary: "Interrompere l'azione in corso".to_owned(),
        };
        assert!(matches!(gate(DesktopMode::Off, stop.clone()), Gate::Run(_)));
        assert!(matches!(gate(DesktopMode::Ask, stop), Gate::Run(_)));
    }

    #[test]
    fn stop_signal_interrupts_only_actions_started_before_it() {
        let config = temp_config("stop");
        let before = now_nanos();
        assert!(!stop_requested(&config, before));
        request_stop(&config);
        assert!(stop_requested(&config, before));
        // Un'azione nuova parte dopo «Ferma» e non viene fermata dal segnale vecchio.
        let after = now_nanos();
        assert!(!stop_requested(&config, after));
        // La pausa interrompibile si accorge subito del segnale.
        let error = pause(5.0, &config, before).unwrap_err();
        assert!(error.contains("Ferma"));
        let _ = std::fs::remove_file(stop_path(&config));
    }

    #[test]
    fn wait_action_stops_when_ferma_arrives() {
        let config = temp_config("wait");
        let request = Request {
            action: Action::Wait { seconds: 10.0 },
            summary: "Aspettare".to_owned(),
        };
        let stop_from_other_thread = config.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            request_stop(&stop_from_other_thread);
        });
        let started = std::time::Instant::now();
        let result = execute(&request, &config);
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        let log = recent_log(&config, 5);
        assert_eq!(log.len(), 1);
        assert!(!log[0].ok);
        assert!(log[0].detail.contains("Ferma"));
        let _ = std::fs::remove_file(log_path(&config));
        let _ = std::fs::remove_file(stop_path(&config));
    }

    #[test]
    fn log_keeps_only_the_last_actions() {
        let config = temp_config("log");
        for index in 0..(MAX_LOG + 5) {
            append_log(&config, &format!("Azione {index}"), true, "ok");
        }
        let entries = recent_log(&config, 100);
        assert_eq!(entries.len(), MAX_LOG);
        assert_eq!(entries[0].summary, format!("Azione {}", MAX_LOG + 4));
        assert_eq!(entries.last().unwrap().summary, "Azione 5");
        let short = recent_log(&config, 3);
        assert_eq!(short.len(), 3);
        let _ = std::fs::remove_file(log_path(&config));
    }

    #[test]
    fn parses_italian_desktop_commands() {
        assert_eq!(parse("cattura lo schermo").unwrap().action, Action::Screenshot);
        assert_eq!(parse("leggi lo schermo").unwrap().action, Action::ReadScreen);
        assert_eq!(
            parse("muovi il mouse a 800, 400").unwrap().action,
            Action::MoveMouse { x: 800, y: 400 }
        );
        assert_eq!(
            parse("clicca a 500 300").unwrap().action,
            Action::Click { x: Some(500), y: Some(300) }
        );
        assert_eq!(
            parse("clicca").unwrap().action,
            Action::Click { x: None, y: None }
        );
        assert_eq!(
            parse("scrivi: ciao mondo").unwrap().action,
            Action::TypeText { text: "ciao mondo".to_owned(), submit: false }
        );
        assert_eq!(
            parse("premi ctrl+v").unwrap().action,
            Action::PressKey { combo: "ctrl+v".to_owned() }
        );
        assert_eq!(
            parse("apri blocco note").unwrap().action,
            Action::OpenApp { name: "blocco note".to_owned() }
        );
        assert_eq!(
            parse("apri il blocco note").unwrap().action,
            Action::OpenApp { name: "blocco note".to_owned() }
        );
        assert_eq!(
            parse("apri la calcolatrice").unwrap().action,
            Action::OpenApp { name: "calcolatrice".to_owned() }
        );
        assert_eq!(
            parse("apri l'esplora file").unwrap().action,
            Action::OpenApp { name: "esplora file".to_owned() }
        );
        assert_eq!(
            parse("apri il notepad").unwrap().action,
            Action::OpenApp { name: "notepad".to_owned() }
        );
        assert_eq!(
            parse("lancia il blocco note").unwrap().action,
            Action::OpenApp { name: "blocco note".to_owned() }
        );
        assert_eq!(
            parse("avvia la calcolatrice").unwrap().action,
            Action::OpenApp { name: "calcolatrice".to_owned() }
        );
        assert_eq!(
            parse("apri il sito example.com").unwrap().action,
            Action::OpenUrl { url: "https://example.com".to_owned() }
        );
        assert_eq!(
            parse("porta in primo piano notepad").unwrap().action,
            Action::FocusWindow { title: "notepad".to_owned() }
        );
        assert_eq!(parse("elenca le finestre").unwrap().action, Action::ListWindows);
        assert!(matches!(parse("aspetta 3 secondi").unwrap().action, Action::Wait { .. }));
        assert_eq!(
            parse("invia un messaggio whatsapp a Mario: ciao").unwrap().action,
            Action::WhatsApp { contact: "Mario".to_owned(), message: "ciao".to_owned() }
        );
        assert_eq!(parse("Ferma").unwrap().action, Action::Stop);
        assert!(parse("Che tempo fa a Roma?").is_none());
        assert!(parse("spiegami la fotosintesi").is_none());
    }

    #[test]
    fn parses_spotify_playlist_commands() {
        let expected = Action::PlayPlaylist {
            name: "1v1 gay fight".to_owned(),
        };
        for phrase in [
            "riproduci la playlist 1v1 gay fight su spotify",
            "metti la playlist 1v1 gay fight su spotify",
            "avvia la playlist 1v1 gay fight su spotify",
            "riproduci la playlist 1v1 gay fight",
            "play the playlist 1v1 gay fight on spotify",
            "play playlist 1v1 gay fight on spotify",
        ] {
            assert_eq!(parse(phrase).unwrap().action, expected, "{phrase}");
        }
        assert_eq!(
            parse("riproduci la playlist top 10 2024 su Spotify")
                .unwrap()
                .action,
            Action::PlayPlaylist {
                name: "top 10 2024".to_owned()
            }
        );
        assert_eq!(
            parse("metti la playlist \"Chill Mix\" su spotify")
                .unwrap()
                .action,
            Action::PlayPlaylist {
                name: "Chill Mix".to_owned()
            }
        );
        // I comandi di sempre rispondono come prima.
        assert_eq!(
            parse("apri spotify").unwrap().action,
            Action::OpenApp {
                name: "spotify".to_owned()
            }
        );
        assert_eq!(parse("premi ctrl+k").unwrap().action, Action::PressKey { combo: "ctrl+k".to_owned() });
    }

    #[test]
    fn playlist_without_name_reports_a_clear_error() {
        for phrase in [
            "riproduci la playlist",
            "riproduci la playlist su spotify",
            "play the playlist on spotify",
        ] {
            assert_eq!(
                parse(phrase).unwrap().action,
                Action::PlayPlaylist {
                    name: String::new()
                },
                "{phrase}"
            );
        }
        let config = temp_config("playlist-vuota");
        let request = parse("riproduci la playlist").unwrap();
        let error = execute(&request, &config).unwrap_err();
        assert!(error.contains("nome della playlist"), "{error}");
        let _ = std::fs::remove_file(log_path(&config));
    }

    #[test]
    fn play_button_is_found_by_ocr_text() {
        let line = |x1: i32, y1: i32, x2: i32, y2: i32, text: &str| OcrLine {
            x1,
            y1,
            x2,
            y2,
            text: text.to_owned(),
        };
        // Pulsante italiano «Riproduci».
        let lines = vec![
            line(0, 0, 200, 30, "Playlist"),
            line(100, 400, 190, 430, "Riproduci"),
            line(0, 600, 300, 630, "Brano con play nel titolo"),
        ];
        assert_eq!(play_button_line(&lines), Some((145, 415)));
        // Pulsante inglese «Play».
        let lines = vec![
            line(0, 0, 200, 30, "Playlist"),
            line(80, 350, 120, 370, "Play"),
        ];
        assert_eq!(play_button_line(&lines), Some((100, 360)));
        // La parola «Playlist» da sola non è il pulsante.
        let lines = vec![line(0, 0, 200, 30, "Playlist")];
        assert_eq!(play_button_line(&lines), None);
        // Preferisce il pulsante esatto a una riga più lunga che inizia con «Play».
        let lines = vec![
            line(0, 100, 200, 120, "Play playlist"),
            line(50, 300, 90, 320, "Play"),
        ];
        assert_eq!(play_button_line(&lines), Some((70, 310)));
        assert_eq!(play_button_line(&[]), None);
    }

    #[test]
    fn playback_counts_only_spotify_as_started() {
        let spotify_meta = r#"{"status":"Playing","app":"Spotify.exe","title":"Brano"}"#;
        assert_eq!(
            spotify_playback(spotify_meta, false),
            PlaybackState::SpotifyPlaying("Brano".to_owned())
        );
        // Anche l'identificativo del pacchetto Spotify va bene.
        let store_meta = r#"{"status":"Playing","app":"SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify","title":""}"#;
        assert_eq!(
            spotify_playback(store_meta, false),
            PlaybackState::SpotifyPlaying(String::new())
        );
        // Un'altra app in riproduzione non vale come playlist avviata.
        let other_meta = r#"{"status":"Playing","app":"chrome.exe","title":"Video"}"#;
        assert_eq!(
            spotify_playback(other_meta, false),
            PlaybackState::OtherApp("chrome.exe".to_owned())
        );
        assert_eq!(
            spotify_playback(other_meta, true),
            PlaybackState::OtherApp("chrome.exe".to_owned())
        );
        // Senza campo «app» conta solo la finestra Spotify in primo piano.
        let no_app = r#"{"status":"Playing","title":"Brano"}"#;
        assert_eq!(
            spotify_playback(no_app, true),
            PlaybackState::SpotifyPlaying("Brano".to_owned())
        );
        assert_eq!(spotify_playback(no_app, false), PlaybackState::NoSpotify);
        // In pausa o senza metadati non risulta in riproduzione.
        let paused = r#"{"status":"Paused","app":"Spotify.exe","title":"Brano"}"#;
        assert_eq!(spotify_playback(paused, true), PlaybackState::NotPlaying);
        assert_eq!(spotify_playback("{}", true), PlaybackState::NotPlaying);
        assert_eq!(spotify_playback("non json", true), PlaybackState::NotPlaying);
    }

    #[test]
    fn playlist_row_is_picked_by_name() {
        let line = |x1: i32, y1: i32, x2: i32, y2: i32, text: &str| OcrLine {
            x1,
            y1,
            x2,
            y2,
            text: text.to_owned(),
        };
        let (left, top, width, height) = (977, 212, 1585, 1112);
        // La barra di ricerca in alto riporta il nome, ma non è una riga.
        // Prima c'è «Daily Mix 1», poi la playlist giusta con il badge.
        let lines = vec![
            line(1396, 357, 2170, 380, "Q 1v1 gay fight"),
            line(1124, 730, 1336, 760, "Daily Mix 1"),
            line(1460, 421, 1502, 434, "Naviga"),
            line(1460, 548, 1638, 564, "Gay versions of songs"),
            line(1460, 475, 1560, 491, "1v1 gay fight"),
            line(1461, 500, 1494, 511, "Luna e Franz"),
            line(2068, 488, 2118, 502, "Playlist"),
        ];
        let rows = playlist_rows("1v1 gay fight", &lines, left, top, width, height);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].x, 1510);
        assert_eq!(rows[0].y, 483);
        assert!(rows[0].playlist_badge);
        // Maiuscole, spazi in più e «1v1» letto «IVI» dall'OCR vanno bene.
        for title in ["1V1   GAY   Fight", "  IVI gay fight  "] {
            let lines = vec![
                line(1460, 475, 1560, 491, title),
                line(2068, 488, 2118, 502, "Playlist"),
            ];
            let rows = playlist_rows("1v1 gay fight", &lines, left, top, width, height);
            assert_eq!(rows.len(), 1, "{title}");
            assert_eq!((rows[0].x, rows[0].y), (1510, 483), "{title}");
        }
        // Una canzone con lo stesso nome non ha il badge: viene dopo la playlist.
        let lines = vec![
            line(1460, 400, 1560, 416, "1v1 gay fight"),
            line(2070, 405, 2118, 419, "Brano"),
            line(1460, 475, 1560, 491, "1v1 gay fight"),
            line(2068, 488, 2118, 502, "Playlist"),
        ];
        let rows = playlist_rows("1v1 gay fight", &lines, left, top, width, height);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].y, 483);
        // Nessuna riga con il nome chiesto: niente da aprire.
        let lines = vec![
            line(1460, 475, 1560, 491, "Daily Mix 1"),
            line(1460, 548, 1638, 564, "Gay versions of songs"),
            line(2068, 560, 2118, 574, "Playlist"),
        ];
        assert!(playlist_rows("1v1 gay fight", &lines, left, top, width, height).is_empty());
    }

    #[test]
    fn playlist_page_must_show_the_right_playlist() {
        let line = |x1: i32, y1: i32, x2: i32, y2: i32, text: &str| OcrLine {
            x1,
            y1,
            x2,
            y2,
            text: text.to_owned(),
        };
        let (left, top, width, height) = (977, 212, 1585, 1112);
        // Pagina giusta: intestazione «Playlist pubblica» e nome in grande.
        let page = vec![
            line(1385, 387, 1501, 401, "Playlist pubblica"),
            line(1385, 425, 1992, 530, "1v1 gay fight"),
            line(1384, 543, 1478, 554, "gayayayayay"),
        ];
        assert!(playlist_page_matches("1v1 gay fight", &page, left, top, width, height));
        // L'OCR legge «1v1» come «IVI»: va bene lo stesso.
        let page = vec![
            line(1385, 387, 1501, 401, "Playlist pubblica"),
            line(1385, 425, 1992, 530, "IVI gay fight"),
        ];
        assert!(playlist_page_matches("1v1 gay fight", &page, left, top, width, height));
        // Pagina di un'altra playlist: niente da fare.
        let page = vec![
            line(1385, 387, 1501, 401, "Playlist pubblica"),
            line(1385, 425, 1992, 530, "Daily Mix 1"),
        ];
        assert!(!playlist_page_matches("1v1 gay fight", &page, left, top, width, height));
        // Canzone con lo stesso nome: non c'è l'etichetta «Playlist».
        let page = vec![
            line(1385, 387, 1501, 401, "Brano"),
            line(1385, 425, 1992, 530, "1v1 gay fight"),
        ];
        assert!(!playlist_page_matches("1v1 gay fight", &page, left, top, width, height));
        // Il nome compare solo nella barra laterale a destra: non basta.
        let page = vec![
            line(2220, 230, 2420, 250, "1v1 gay fight"),
            line(1385, 387, 1501, 401, "Playlist pubblica"),
            line(1385, 425, 1992, 530, "Daily Mix 1"),
        ];
        assert!(!playlist_page_matches("1v1 gay fight", &page, left, top, width, height));
    }

    #[test]
    fn contact_names_are_matched_loosely() {
        assert!(name_score("Mario Rossi", "Mario Rossi").0 >= 99.0);
        assert!(name_score("Mario", "Maro Rossi").0 >= 65.0);
        assert!(name_score("Mario", "Giulia Bianchi").0 < 65.0);
        assert_eq!(display_name("Mario Rossi 12:30"), "Mario Rossi");
    }
}
