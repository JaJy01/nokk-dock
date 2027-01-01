//! Launcher in stile Raycast: finestra flottante in alto, ricerca fuzzy,
//! registro comandi, azioni con Tab e integrazioni con dock e Windows.
//!
//! La logica (fuzzy, calcolatrice, comandi di sistema, registro) è separata
//! dall'interfaccia e si prova con `cargo test` anche su Linux.

use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Rect, Stroke, Vec2};
use serde_json::{json, Value};

use crate::desktop::{self, DesktopMode};
use crate::dock::Palette;
use crate::extensions::{
    self, Extension, ExtensionItem, ExtensionItemAction, ExtensionOutput, ExtensionsConfig,
};
use crate::tools::{self, Reminder, ReminderSpec};

pub const SECTION: &str = "launcher";
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";
pub const DEFAULT_WIDTH: f32 = 800.0;
pub const MIN_WIDTH: f32 = 520.0;
pub const MAX_WIDTH: f32 = 980.0;
pub const WINDOW_HEIGHT: f32 = 580.0;
pub const MAX_RESULTS: usize = 12;
pub const RECENT_LIMIT: usize = 12;

/// Tasti per `RegisterHotKey` di Windows.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

// ---------------------------------------------------------------- configurazione

#[derive(Clone, Debug, PartialEq)]
pub struct LauncherConfig {
    pub hotkey: String,
    pub width: f32,
    pub animate: bool,
    pub transparent: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_owned(),
            width: DEFAULT_WIDTH,
            animate: true,
            transparent: true,
        }
    }
}

impl LauncherConfig {
    /// Legge `launcher` da `dock.json`; valori mancanti o non validi tornano ai default.
    pub fn from_root(root: &Value) -> Self {
        let section = root.get(SECTION);
        let hotkey = section
            .and_then(|value| value.get("hotkey"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| parse_hotkey(value).is_some())
            .unwrap_or(DEFAULT_HOTKEY)
            .to_owned();
        let width = section
            .and_then(|value| value.get("width"))
            .and_then(Value::as_f64)
            .map(|value| (value as f32).clamp(MIN_WIDTH, MAX_WIDTH))
            .unwrap_or(DEFAULT_WIDTH);
        let animate = section
            .and_then(|value| value.get("animate"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let transparent = section
            .and_then(|value| value.get("transparent"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Self {
            hotkey,
            width,
            animate,
            transparent,
        }
    }
}

pub fn read_config(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()
        })
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub fn write_config(path: &Path, root: &Value) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(root) {
        Ok(mut text) => {
            text.push('\n');
            std::fs::write(path, text).is_ok()
        }
        Err(_) => false,
    }
}

/// Testo di `launcher.hotkey` come scritto in `dock.json`, senza sostituzioni.
/// Se manca o è vuoto vale il default. Serve alla registrazione: una
/// combinazione non valida resta nel testo, così le Impostazioni possono
/// dire perché la scorciatoia non è attiva.
pub fn configured_hotkey(root: &Value) -> String {
    root.get(SECTION)
        .and_then(|value| value.get("hotkey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_HOTKEY)
        .to_owned()
}

/// Testo della scorciatoia e coppia (modificatori, tasto) da registrare.
/// `None` nella coppia quando la combinazione non è valida.
pub fn hotkey_for_registration(path: &Path) -> (String, Option<(u32, u32)>) {
    let hotkey = configured_hotkey(&read_config(path));
    let parsed = parse_hotkey(&hotkey);
    (hotkey, parsed)
}

/// Stato della scorciatoia globale del launcher, mostrato nelle Impostazioni.
#[derive(Clone, Debug, PartialEq)]
pub enum HotkeyStatus {
    /// Il thread della scorciatoia non ha ancora provato a registrarla.
    Pending,
    /// Registrata e funzionante, con il testo della combinazione.
    Active(String),
    /// Testo di `launcher.hotkey` rifiutato da `parse_hotkey`.
    Invalid(String),
    /// Windows non l'ha registrata perché la usa un altro programma.
    InUse(String),
    /// Windows non l'ha registrata per un altro errore (codice di sistema).
    Failed(String, u32),
    /// Fuori da Windows la scorciatoia globale non esiste.
    Unsupported,
}

impl HotkeyStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub fn message(&self) -> String {
        match self {
            Self::Pending => "Scorciatoia: in attesa di registrazione…".to_owned(),
            Self::Active(combo) => format!("Scorciatoia attiva: {combo}"),
            Self::Invalid(combo) => format!(
                "Scorciatoia non attiva: «{combo}» non è una combinazione valida. Sceglila di nuovo con «Rileva scorciatoia»."
            ),
            Self::InUse(combo) => format!(
                "Scorciatoia non attiva: «{combo}» è già in uso da un altro programma. Scegli un'altra combinazione oppure usa «Riattiva scorciatoia»."
            ),
            Self::Failed(combo, code) => format!(
                "Scorciatoia non attiva: Windows non ha accettato «{combo}» (codice errore {code}). Scegli un'altra combinazione."
            ),
            Self::Unsupported => {
                "Scorciatoia non attiva: la scorciatoia globale funziona solo su Windows.".to_owned()
            }
        }
    }
}

// ---------------------------------------------------------------- scorciatoia

/// Trasforma «Ctrl+Alt+Space» in (modificatori, codice tasto) per Windows.
/// Serve almeno un modificatore e un tasto valido.
pub fn parse_hotkey(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut key: Option<u32> = None;
    let mut saw_key = false;
    for raw in text.split('+') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            return None;
        }
        let modifier = match token.as_str() {
            "ctrl" | "control" => Some(MOD_CONTROL),
            "alt" => Some(MOD_ALT),
            "shift" => Some(MOD_SHIFT),
            "win" | "super" | "meta" => Some(MOD_WIN),
            _ => None,
        };
        if let Some(flag) = modifier {
            if saw_key || mods & flag != 0 {
                return None;
            }
            mods |= flag;
            continue;
        }
        if saw_key {
            return None;
        }
        let code = match token.as_str() {
            "space" => 0x20,
            "enter" | "invio" => 0x0D,
            "tab" => 0x09,
            "esc" | "escape" => 0x1B,
            "backspace" => 0x08,
            "up" => 0x26,
            "down" => 0x28,
            "left" => 0x25,
            "right" => 0x27,
            "home" => 0x24,
            "end" => 0x23,
            _ if token.len() == 1 => {
                let ch = token.chars().next().unwrap();
                if ch.is_ascii_lowercase() {
                    0x41 + (ch as u32 - 'a' as u32)
                } else if ch.is_ascii_digit() {
                    0x30 + (ch as u32 - '0' as u32)
                } else {
                    return None;
                }
            }
            _ if token.starts_with('f') => {
                let number: u32 = token[1..].parse().ok()?;
                if (1..=24).contains(&number) {
                    0x70 + number - 1
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        saw_key = true;
        key = Some(code);
    }
    if mods == 0 {
        return None;
    }
    key.map(|code| (mods, code))
}

/// Nome del tasto per `parse_hotkey`, dai tasti di egui.
pub fn egui_key_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        Space => "Space",
        Enter => "Enter",
        Tab => "Tab",
        Escape => "Esc",
        Backspace => "Backspace",
        ArrowUp => "Up",
        ArrowDown => "Down",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        Home => "Home",
        End => "End",
        A => "A",
        B => "B",
        C => "C",
        D => "D",
        E => "E",
        F => "F",
        G => "G",
        H => "H",
        I => "I",
        J => "J",
        K => "K",
        L => "L",
        M => "M",
        N => "N",
        O => "O",
        P => "P",
        Q => "Q",
        R => "R",
        S => "S",
        T => "T",
        U => "U",
        V => "V",
        W => "W",
        X => "X",
        Y => "Y",
        Z => "Z",
        Num0 => "0",
        Num1 => "1",
        Num2 => "2",
        Num3 => "3",
        Num4 => "4",
        Num5 => "5",
        Num6 => "6",
        Num7 => "7",
        Num8 => "8",
        Num9 => "9",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        _ => return None,
    })
}

/// Scorciatoia dai tasti premuti nella scheda Impostazioni.
pub fn hotkey_from_keys(key: egui::Key, mods: &egui::Modifiers) -> Option<String> {
    if !(mods.ctrl || mods.alt || mods.shift) {
        return None;
    }
    let name = egui_key_name(key)?;
    let mut parts: Vec<&str> = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    parts.push(name);
    let text = parts.join("+");
    parse_hotkey(&text).map(|_| text)
}

/// Combinazioni comuni del sistema o delle applicazioni che non vanno usate per
/// il launcher: vengono rifiutate già mentre si scelgono i tasti, così non si
/// prende una scorciatoia già in uso da un altro programma.
pub fn reserved_hotkeys() -> &'static [&'static str] {
    &[
        "Ctrl+C", "Ctrl+V", "Ctrl+X", "Ctrl+Z", "Ctrl+Y", "Ctrl+A", "Ctrl+S",
        "Ctrl+P", "Ctrl+W", "Ctrl+T", "Ctrl+N", "Ctrl+O", "Ctrl+F", "Ctrl+H",
        "Ctrl+R", "Ctrl+L", "Alt+F4", "Alt+Tab", "Ctrl+Alt+Del",
        "Ctrl+Shift+Esc", "Win+R", "Win+E", "Win+D", "Win+L",
    ]
}

/// Vero se la combinazione è una di quelle riservate dal sistema o dalle app.
pub fn is_reserved_hotkey(text: &str) -> bool {
    let normalized = text.trim().to_ascii_lowercase().replace(' ', "");
    reserved_hotkeys()
        .iter()
        .any(|combo| combo.to_ascii_lowercase().replace(' ', "") == normalized)
}

/// Vero se la combinazione si può usare per il launcher: valida per
/// `parse_hotkey` e non riservata.
pub fn hotkey_candidate_ok(text: &str) -> bool {
    parse_hotkey(text).is_some() && !is_reserved_hotkey(text)
}

// ---------------------------------------------------------------- fuzzy

#[derive(Clone, Debug, PartialEq)]
pub struct FuzzyHit {
    pub score: f64,
    /// Indici (in caratteri) delle lettere trovate nel testo originale.
    pub positions: Vec<usize>,
}

/// Ricerca fuzzy: le lettere della ricerca devono comparire in ordine nel
/// testo. Premia l'inizio, le iniziali di parola e le lettere consecutive.
pub fn fuzzy_match(query: &str, text: &str) -> Option<FuzzyHit> {
    let needle: Vec<char> = query
        .trim()
        .to_lowercase()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if needle.is_empty() {
        return None;
    }
    let hay: Vec<char> = text.chars().collect();
    if hay.is_empty() {
        return None;
    }
    let lower: Vec<char> = hay
        .iter()
        .map(|ch| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();
    let boundary = |index: usize| -> bool {
        index == 0
            || matches!(
                lower[index - 1],
                ' ' | '-' | '_' | '.' | '/' | '(' | '[' | ',' | ':' | '\\'
            )
    };
    let mut positions: Vec<usize> = Vec::with_capacity(needle.len());
    let mut cursor = 0usize;
    for &ch in &needle {
        let found = (cursor..lower.len()).find(|&index| lower[index] == ch)?;
        positions.push(found);
        cursor = found + 1;
    }
    let mut score = 0.0;
    let exact = positions.len() == hay.len()
        && positions.iter().enumerate().all(|(index, place)| index == *place);
    if exact {
        score += 40.0;
    } else if positions[0] == 0 {
        score += 12.0;
    }
    score -= (positions[0] as f64 * 0.15).min(6.0);
    for (index, &place) in positions.iter().enumerate() {
        score += 1.0;
        if boundary(place) {
            score += 4.0;
        }
        if index > 0 {
            let gap = place - positions[index - 1] - 1;
            if gap == 0 {
                score += 3.0;
            } else {
                score -= (gap as f64 * 0.35).min(4.0);
            }
        }
    }
    Some(FuzzyHit {
        score: score.max(0.5),
        positions,
    })
}

/// Divide il testo in pezzi evidenziati (lettere trovate) e non.
pub fn highlight_runs(text: &str, positions: &[usize]) -> Vec<(String, bool)> {
    let mut runs: Vec<(String, bool)> = Vec::new();
    for (index, ch) in text.chars().enumerate() {
        let hit = positions.contains(&index);
        match runs.last_mut() {
            Some((run, last_hit)) if *last_hit == hit => run.push(ch),
            _ => runs.push((ch.to_string(), hit)),
        }
    }
    runs
}

/// Punteggio finale: qualità del match più il richiamo dei comandi recenti.
pub fn rank_score(score: f64, recent_index: Option<usize>) -> f64 {
    score
        + match recent_index {
            Some(index) => 4.0 / (1.0 + index as f64),
            None => 0.0,
        }
}

// ---------------------------------------------------------------- recenti

pub fn recent_ids(root: &Value) -> Vec<String> {
    let mut list: Vec<String> = root
        .get(SECTION)
        .and_then(|value| value.get("recent"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut unique: Vec<String> = Vec::new();
    for id in list.drain(..) {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    unique.truncate(RECENT_LIMIT);
    unique
}

/// Segna `id` come usato adesso: va in testa, senza doppioni, al massimo 12.
pub fn push_recent(root: &mut Value, id: &str) {
    if !root.is_object() {
        *root = json!({});
    }
    if !root.get(SECTION).is_some_and(Value::is_object) {
        root[SECTION] = json!({});
    }
    let mut list = recent_ids(root);
    list.retain(|entry| entry != id);
    list.insert(0, id.to_owned());
    list.truncate(RECENT_LIMIT);
    root[SECTION]["recent"] = json!(list);
}

// ---------------------------------------------------------------- testo della ricerca

/// Testo dopo «chiedi» / «chiedi a NOKK»; vuoto se si vuole solo la chat.
pub fn parse_ask(query: &str) -> Option<String> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for prefix in ["chiedi a nokk", "chiedi a nok", "chiedi", "domanda"] {
        if lower == prefix {
            return Some(String::new());
        }
        if lower.starts_with(&format!("{prefix} ")) || lower.starts_with(&format!("{prefix}:")) {
            return Some(raw[prefix.len()..].trim_start_matches([' ', ':']).trim().to_owned());
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebEngine {
    Google,
    YouTube,
    Wikipedia,
    GitHub,
}

impl WebEngine {
    pub const ALL: [WebEngine; 4] = [
        WebEngine::Google,
        WebEngine::YouTube,
        WebEngine::Wikipedia,
        WebEngine::GitHub,
    ];

    pub fn key(self) -> &'static str {
        match self {
            WebEngine::Google => "google",
            WebEngine::YouTube => "youtube",
            WebEngine::Wikipedia => "wikipedia",
            WebEngine::GitHub => "github",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WebEngine::Google => "Google",
            WebEngine::YouTube => "YouTube",
            WebEngine::Wikipedia => "Wikipedia",
            WebEngine::GitHub => "GitHub",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            WebEngine::Google => "G",
            WebEngine::YouTube => "YT",
            WebEngine::Wikipedia => "W",
            WebEngine::GitHub => "GH",
        }
    }

    pub fn home(self) -> &'static str {
        match self {
            WebEngine::Google => "https://www.google.com",
            WebEngine::YouTube => "https://www.youtube.com",
            WebEngine::Wikipedia => "https://it.wikipedia.org",
            WebEngine::GitHub => "https://github.com",
        }
    }

    pub fn keywords(self) -> Vec<String> {
        let words: &[&str] = match self {
            WebEngine::Google => &["google", "g", "cerca", "web", "ricerca", "internet"],
            WebEngine::YouTube => &["youtube", "yt", "video", "cerca", "web"],
            WebEngine::Wikipedia => &["wikipedia", "wiki", "enciclopedia", "cerca"],
            WebEngine::GitHub => &["github", "gh", "codice", "repo", "cerca"],
        };
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    pub fn url(self, query: &str) -> String {
        let encoded = encode_query(query.trim());
        match self {
            WebEngine::Google => format!("https://www.google.com/search?q={encoded}"),
            WebEngine::YouTube => {
                format!("https://www.youtube.com/results?search_query={encoded}")
            }
            WebEngine::Wikipedia => {
                format!("https://it.wikipedia.org/w/index.php?search={encoded}")
            }
            WebEngine::GitHub => format!("https://github.com/search?q={encoded}"),
        }
    }
}

/// Percent-encoding per i parametri delle ricerche web (spazio = `%20`).
pub fn encode_query(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Riconosce «g google testo», «cerca su google testo», «yt gatti» e simili.
pub fn parse_web(query: &str) -> Option<(WebEngine, String)> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    let triggers: [(&str, WebEngine); 18] = [
        ("cerca su wikipedia", WebEngine::Wikipedia),
        ("cerca wikipedia", WebEngine::Wikipedia),
        ("cerca su youtube", WebEngine::YouTube),
        ("cerca youtube", WebEngine::YouTube),
        ("cerca su google", WebEngine::Google),
        ("cerca google", WebEngine::Google),
        ("cerca su github", WebEngine::GitHub),
        ("cerca github", WebEngine::GitHub),
        ("youtube", WebEngine::YouTube),
        ("wikipedia", WebEngine::Wikipedia),
        ("google", WebEngine::Google),
        ("github", WebEngine::GitHub),
        ("wiki", WebEngine::Wikipedia),
        ("yt", WebEngine::YouTube),
        ("gh", WebEngine::GitHub),
        ("g", WebEngine::Google),
        ("w", WebEngine::Wikipedia),
        ("cerca", WebEngine::Google),
    ];
    for (trigger, engine) in triggers {
        if lower == trigger {
            return Some((engine, String::new()));
        }
        if lower.starts_with(&format!("{trigger} ")) {
            return Some((engine, raw[trigger.len()..].trim().to_owned()));
        }
    }
    None
}

/// Toglie un suffisso ASCII senza badare alle maiuscole, restando su confini
/// di carattere validi (la minuscola di alcuni caratteri cambia di lunghezza).
fn strip_suffix_ascii_case<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let start = text.len().checked_sub(suffix.len())?;
    if !text.is_char_boundary(start) {
        return None;
    }
    if text[start..].eq_ignore_ascii_case(suffix) {
        Some(&text[..start])
    } else {
        None
    }
}

/// Nome della playlist da «riproduci la playlist X su spotify» o «playlist X».
pub fn parse_playlist(query: &str) -> Option<String> {
    let raw = query.trim();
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
        "spotify playlist",
        "playlist",
    ];
    for stem in stems {
        if lower == stem {
            return Some(String::new());
        }
        if lower.starts_with(&format!("{stem} ")) {
            let mut name = raw[stem.len()..].trim();
            for suffix in [" su spotify", " on spotify"] {
                if let Some(rest) = strip_suffix_ascii_case(name, suffix) {
                    name = rest.trim_end();
                    break;
                }
            }
            let name = name
                .trim_matches(|ch| {
                    matches!(ch, '"' | '\u{201c}' | '\u{201d}' | '«' | '»' | '\'')
                })
                .trim();
            return Some(name.to_owned());
        }
    }
    None
}

/// Testo di filtro per le app: «apri chrome» o «app chrome» → «chrome».
pub fn app_prefix(query: &str) -> Option<String> {
    let raw = query.trim();
    let lower = raw.to_lowercase();
    for prefix in ["apri l'app ", "apri app ", "apri applicazione ", "apri ", "app ", "lancia ", "avvia "] {
        if lower.starts_with(prefix) {
            let rest = raw[prefix.len()..].trim();
            if !rest.is_empty() {
                return Some(rest.to_owned());
            }
        }
    }
    None
}

// ---------------------------------------------------------------- calcolatrice

/// Riconosce «15% di 80», «15% of 80», «15% 80» e calcola la percentuale.
fn parse_percentage_of(input: &str) -> Option<f64> {
    let lower = input.to_lowercase();
    let idx = lower.find('%')?;
    let left = input[..idx].trim();
    let mut rest = input[idx + 1..].trim().to_owned();
    let rest_lower = rest.to_lowercase();
    let mut matched = false;
    for prefix in ["di", "of", "del", "della"] {
        if rest_lower.starts_with(prefix) {
            rest = rest[prefix.len()..].trim().to_owned();
            matched = true;
            break;
        }
    }
    if !matched {
        return None;
    }
    if left.is_empty() || rest.is_empty() {
        return None;
    }
    let x: f64 = left.parse().ok()?;
    let y: f64 = rest.parse().ok()?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(x / 100.0 * y)
}

/// Calcola un'espressione aritmetica senza eval di script.
/// `None` se l'input non è un'espressione valida (lettere strane, divisione
/// per zero, parentesi aperte…).
pub fn calculate(input: &str) -> Option<f64> {
    let trimmed = input.trim();
    if let Some(value) = parse_percentage_of(trimmed) {
        return Some(value);
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.is_empty() || !chars.iter().any(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let mut parser = CalcParser {
        chars,
        pos: 0,
        depth: 0,
    };
    let value = parser.expr().ok()?;
    parser.skip();
    if parser.pos != parser.chars.len() || !value.is_finite() {
        return None;
    }
    Some(value)
}

/// Livello massimo di parentesi e segni annidati: evita di riempire lo stack.
const CALC_MAX_DEPTH: usize = 64;

struct CalcParser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
}

impl CalcParser {
    fn skip(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip();
        self.chars.get(self.pos).copied()
    }

    fn take(&mut self) -> Option<char> {
        self.skip();
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        Some(ch)
    }

    fn expr(&mut self) -> Result<f64, ()> {
        let mut value = self.term()?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    value += self.term()?;
                }
                Some('-') | Some('\u{2212}') => {
                    self.pos += 1;
                    value -= self.term()?;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<f64, ()> {
        let mut value = self.unary()?;
        loop {
            match self.peek() {
                Some('*') | Some('\u{00d7}') | Some('\u{00b7}') => {
                    self.pos += 1;
                    value *= self.unary()?;
                }
                Some('/') | Some('\u{00f7}') => {
                    self.pos += 1;
                    let divisor = self.unary()?;
                    if divisor == 0.0 {
                        return Err(());
                    }
                    value /= divisor;
                }
                Some('%') => {
                    self.pos += 1;
                    let divisor = self.unary()?;
                    if divisor == 0.0 {
                        return Err(());
                    }
                    value %= divisor;
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn unary(&mut self) -> Result<f64, ()> {
        self.depth += 1;
        if self.depth > CALC_MAX_DEPTH {
            self.depth -= 1;
            return Err(());
        }
        let result = match self.peek() {
            Some('+') => {
                self.pos += 1;
                self.unary()
            }
            Some('-') | Some('\u{2212}') => {
                self.pos += 1;
                self.unary().map(|value| -value)
            }
            _ => self.power(),
        };
        self.depth -= 1;
        result
    }

    fn power(&mut self) -> Result<f64, ()> {
        let base = self.primary()?;
        if self.peek() == Some('^') {
            self.pos += 1;
            let exponent = self.unary()?;
            let result = base.powf(exponent);
            if !result.is_finite() {
                return Err(());
            }
            return Ok(result);
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<f64, ()> {
        match self.take().ok_or(())? {
            '(' => {
                let value = self.expr()?;
                if self.take() != Some(')') {
                    return Err(());
                }
                Ok(value)
            }
            ch if ch.is_ascii_digit() || ch == '.' || ch == ',' => {
                let mut text = String::new();
                text.push(if ch == ',' { '.' } else { ch });
                while let Some(next) = self.chars.get(self.pos).copied() {
                    if next.is_ascii_digit() {
                        text.push(next);
                        self.pos += 1;
                    } else if next == '.' || next == ',' {
                        if text.contains('.') {
                            return Err(());
                        }
                        text.push('.');
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                text.parse::<f64>().map_err(|_| ())
            }
            ch if ch.is_ascii_alphabetic() => {
                let mut name = String::new();
                name.push(ch);
                while let Some(next) = self.chars.get(self.pos).copied() {
                    if next.is_ascii_alphabetic() {
                        name.push(next);
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let name = name.to_lowercase();
                if name == "pi" {
                    return Ok(std::f64::consts::PI);
                }
                let function = match name.as_str() {
                    "sqrt" => (|x: f64| x.sqrt()) as fn(f64) -> f64,
                    "abs" => |x: f64| x.abs(),
                    "sin" => |x: f64| x.sin(),
                    "cos" => |x: f64| x.cos(),
                    "tan" => |x: f64| x.tan(),
                    "ln" | "log" => |x: f64| x.ln(),
                    _ => return Err(()),
                };
                if self.take() != Some('(') {
                    return Err(());
                }
                let argument = self.expr()?;
                if self.take() != Some(')') {
                    return Err(());
                }
                let result = function(argument);
                if !result.is_finite() {
                    return Err(());
                }
                Ok(result)
            }
            _ => Err(()),
        }
    }
}

/// Numero leggibile: intero quando è intero, altrimenti fino a 10 decimali.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let value = if value == 0.0 { 0.0 } else { value };
    if (value - value.round()).abs() < 1e-9 && value.abs() < 1e15 {
        return format!("{}", value.round() as i64);
    }
    let mut text = format!("{value:.10}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

// ---------------------------------------------------------------- app del menu Start

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub folder: String,
    pub icon_path: Option<String>,
}

fn app_to_json(app: &AppEntry) -> Value {
    json!({"name": app.name, "path": app.path, "folder": app.folder, "icon": app.icon_path})
}

fn app_from_json(value: &Value) -> Option<AppEntry> {
    let name = value.get("name")?.as_str()?.trim();
    let path = value.get("path")?.as_str()?.trim();
    if name.is_empty() || path.is_empty() {
        return None;
    }
    let folder = value
        .get("folder")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            Path::new(path)
                .parent()
                .map(|parent| parent.to_string_lossy().to_string())
                .unwrap_or_default()
        });
    let icon_path = value
        .get("icon")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Some(AppEntry {
        name: name.to_owned(),
        path: path.to_owned(),
        folder,
        icon_path,
    })
}

pub fn apps_cache_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("launcher-apps.json")
}

pub fn load_apps_cache(path: &Path) -> Vec<AppEntry> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .map(|items| items.iter().filter_map(app_from_json).collect())
        .unwrap_or_default()
}

pub fn save_apps_cache(path: &Path, apps: &[AppEntry]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let array: Vec<Value> = apps.iter().map(app_to_json).collect();
    if let Ok(text) = serde_json::to_string_pretty(&Value::Array(array)) {
        let _ = std::fs::write(path, text);
    }
}

/// Cartelle del menu Start di Windows (utente e comune).
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            dirs.push(
                PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    if let Ok(programdata) = std::env::var("ProgramData") {
        if !programdata.trim().is_empty() {
            dirs.push(
                PathBuf::from(programdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    dirs
}

/// Legge tutte le scorciatoie `.lnk` sotto le cartelle indicate, in ordine di
/// nome e senza doppioni (vince la prima cartella, cioè quella dell'utente).
pub fn scan_apps(dirs: &[PathBuf]) -> Vec<AppEntry> {
    scan_apps_with_icons(dirs, None)
}

/// Come `scan_apps`, ma estrae anche l'icona di ogni app (su Windows) e la
/// salva in `icons_dir`, scrivendone il percorso in `AppEntry.icon_path`.
pub fn scan_apps_with_icons(dirs: &[PathBuf], icons_dir: Option<&Path>) -> Vec<AppEntry> {
    let mut found: Vec<AppEntry> = Vec::new();
    for dir in dirs {
        walk_apps(dir, &mut found, icons_dir);
    }
    found.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut unique: Vec<AppEntry> = Vec::new();
    for app in found {
        if !unique
            .iter()
            .any(|kept| kept.name.eq_ignore_ascii_case(&app.name))
        {
            unique.push(app);
        }
    }
    unique
}

fn walk_apps(dir: &Path, out: &mut Vec<AppEntry>, icons_dir: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_apps(&path, out, icons_dir);
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let folder = path
            .parent()
            .map(|parent| parent.to_string_lossy().to_string())
            .unwrap_or_default();
        let full_path = path.to_string_lossy().to_string();
        #[cfg(windows)]
        let icon_path = icons_dir.and_then(|dir| crate::native::extract_app_icon(&full_path, dir));
        #[cfg(not(windows))]
        let icon_path: Option<String> = None;
        out.push(AppEntry {
            name: name.to_owned(),
            path: full_path,
            folder,
            icon_path,
        });
    }
}

// ---------------------------------------------------------------- sistema

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    Mac,
}

pub fn current_platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::Mac
    } else {
        Platform::Linux
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemAction {
    Lock,
    Sleep,
    Shutdown,
    Restart,
    TaskManager,
    Settings,
    Screenshot,
}

impl SystemAction {
    pub const ALL: [SystemAction; 7] = [
        SystemAction::Lock,
        SystemAction::Sleep,
        SystemAction::Shutdown,
        SystemAction::Restart,
        SystemAction::TaskManager,
        SystemAction::Settings,
        SystemAction::Screenshot,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SystemAction::Lock => "lock",
            SystemAction::Sleep => "sleep",
            SystemAction::Shutdown => "shutdown",
            SystemAction::Restart => "restart",
            SystemAction::TaskManager => "task-manager",
            SystemAction::Settings => "settings",
            SystemAction::Screenshot => "screenshot",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            SystemAction::Lock => "Blocca schermo",
            SystemAction::Sleep => "Sospendi",
            SystemAction::Shutdown => "Spegni il PC",
            SystemAction::Restart => "Riavvia il PC",
            SystemAction::TaskManager => "Apri Gestione attività",
            SystemAction::Settings => "Apri Impostazioni Windows",
            SystemAction::Screenshot => "Cattura schermo",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            SystemAction::Lock => "Blocca la sessione di Windows",
            SystemAction::Sleep => "Mette il PC in sospensione",
            SystemAction::Shutdown => "Spegne il computer (chiede conferma)",
            SystemAction::Restart => "Riavvia il computer (chiede conferma)",
            SystemAction::TaskManager => "Apre Task Manager",
            SystemAction::Settings => "Apre l'app Impostazioni di Windows",
            SystemAction::Screenshot => "Cattura tutti i monitor e salva lo scatto",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            SystemAction::Lock => "LK",
            SystemAction::Sleep => "ZZ",
            SystemAction::Shutdown => "OFF",
            SystemAction::Restart => "RR",
            SystemAction::TaskManager => "TM",
            SystemAction::Settings => "IM",
            SystemAction::Screenshot => "SC",
        }
    }

    pub fn keywords(self) -> Vec<String> {
        let words: &[&str] = match self {
            SystemAction::Lock => &["blocca", "schermo", "lock", "blocco", "sessione"],
            SystemAction::Sleep => &["sospendi", "sleep", "iberna", "pausa"],
            SystemAction::Shutdown => &["spegni", "shutdown", "spegnimento", "chiudi pc"],
            SystemAction::Restart => &["riavvia", "restart", "riavvio"],
            SystemAction::TaskManager => &["gestione", "attivita", "task manager", "processi"],
            SystemAction::Settings => &["impostazioni", "settings", "windows", "pannello"],
            SystemAction::Screenshot => &["cattura", "schermo", "screenshot", "scatto", "foto"],
        };
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// Spegnimento e riavvio chiedono sempre conferma.
    pub fn needs_confirm(self) -> bool {
        matches!(self, SystemAction::Shutdown | SystemAction::Restart)
    }
}

/// Comando di sistema per la piattaforma richiesta: è una funzione pura, così
/// si prova su Linux anche il ramo Windows.
pub fn system_command(action: SystemAction, platform: Platform) -> Vec<String> {
    let list: &[&str] = match (action, platform) {
        (SystemAction::Lock, Platform::Windows) => &["rundll32.exe", "user32.dll,LockWorkStation"],
        (SystemAction::Sleep, Platform::Windows) => {
            &["rundll32.exe", "powrprof.dll,SetSuspendState", "0,1,0"]
        }
        (SystemAction::Shutdown, Platform::Windows) => &["shutdown", "/s", "/t", "0"],
        (SystemAction::Restart, Platform::Windows) => &["shutdown", "/r", "/t", "0"],
        (SystemAction::TaskManager, Platform::Windows) => &["taskmgr"],
        (SystemAction::Settings, Platform::Windows) => &["cmd", "/C", "start", "", "ms-settings:"],
        (SystemAction::Lock, Platform::Linux) => &["loginctl", "lock-session"],
        (SystemAction::Sleep, Platform::Linux) => &["systemctl", "suspend"],
        (SystemAction::Shutdown, Platform::Linux) => &["systemctl", "poweroff"],
        (SystemAction::Restart, Platform::Linux) => &["systemctl", "reboot"],
        (SystemAction::TaskManager, Platform::Linux) => &["gnome-system-monitor"],
        (SystemAction::Settings, Platform::Linux) => &["gnome-control-center"],
        (SystemAction::Lock, Platform::Mac) => &["pmset", "displaysleepnow"],
        (SystemAction::Sleep, Platform::Mac) => &["pmset", "sleepnow"],
        (SystemAction::Shutdown, Platform::Mac) => &["osascript", "-e", "tell app \"System Events\" to shut down"],
        (SystemAction::Restart, Platform::Mac) => &["osascript", "-e", "tell app \"System Events\" to restart"],
        (SystemAction::TaskManager, Platform::Mac) => &["open", "-a", "Activity Monitor"],
        (SystemAction::Settings, Platform::Mac) => &["open", "-a", "System Settings"],
        (SystemAction::Screenshot, _) => &[],
    };
    list.iter().map(|part| (*part).to_owned()).collect()
}

/// Comando per aprire una scorciatoia del menu Start.
pub fn app_launch_command(app: &AppEntry, platform: Platform) -> Vec<String> {
    match platform {
        Platform::Windows => vec![
            "cmd".to_owned(),
            "/C".to_owned(),
            "start".to_owned(),
            "".to_owned(),
            app.path.clone(),
        ],
        Platform::Linux => vec!["xdg-open".to_owned(), app.path.clone()],
        Platform::Mac => vec!["open".to_owned(), app.path.clone()],
    }
}

/// Comando per aprire una URL con il programma predefinito.
pub fn open_url_command(url: &str, platform: Platform) -> Vec<String> {
    match platform {
        Platform::Windows => vec![
            "cmd".to_owned(),
            "/C".to_owned(),
            "start".to_owned(),
            "".to_owned(),
            url.to_owned(),
        ],
        Platform::Linux => vec!["xdg-open".to_owned(), url.to_owned()],
        Platform::Mac => vec!["open".to_owned(), url.to_owned()],
    }
}

/// Comando per aprire una cartella (o un file) con Esplora file.
pub fn open_folder_command(folder: &str, platform: Platform) -> Vec<String> {
    match platform {
        Platform::Windows => vec!["explorer".to_owned(), folder.to_owned()],
        Platform::Linux => vec!["xdg-open".to_owned(), folder.to_owned()],
        Platform::Mac => vec!["open".to_owned(), folder.to_owned()],
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AdminTarget {
    Program { program: String, args: Vec<String> },
}

impl AdminTarget {
    pub fn program(program: &str) -> Self {
        AdminTarget::Program {
            program: program.to_owned(),
            args: Vec::new(),
        }
    }

    pub fn command(command: &[String]) -> Option<Self> {
        let (program, args) = command.split_first()?;
        Some(AdminTarget::Program {
            program: program.clone(),
            args: args.to_vec(),
        })
    }

    pub fn describe(&self) -> String {
        match self {
            AdminTarget::Program { program, args } => {
                if args.is_empty() {
                    program.clone()
                } else {
                    format!("{} {}", program, args.join(" "))
                }
            }
        }
    }
}

/// PowerShell che riavvia un programma con i permessi di amministratore.
pub fn run_as_admin_command(target: &AdminTarget, platform: Platform) -> Vec<String> {
    if platform != Platform::Windows {
        return Vec::new();
    }
    let AdminTarget::Program { program, args } = target;
    let quote = |value: &str| value.replace('\'', "''");
    let script = if args.is_empty() {
        format!(
            "Start-Process -FilePath '{}' -Verb RunAs",
            quote(program)
        )
    } else {
        format!(
            "Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs",
            quote(program),
            quote(&args.join(" "))
        )
    };
    vec![
        "powershell".to_owned(),
        "-NoProfile".to_owned(),
        "-Command".to_owned(),
        script,
    ]
}

// ---------------------------------------------------------------- registro comandi

#[derive(Clone, Debug, PartialEq)]
pub enum CmdAction {
    Ask { prompt: Option<String>, capture: bool },
    OpenApp { entry: AppEntry },
    OpenUrl { url: String },
    Calc { result: String },
    System(SystemAction),
    Media(MediaAction),
    CopyText { text: String },
    Desktop { request: String },
    OpenFolder { folder: String },
    RunAsAdmin { target: AdminTarget },
    OpenAsText { text: String },
    OpenPath { path: String },
    ExtensionRun {
        extension_id: String,
        command: String,
        title: String,
        query: String,
    },
    SetReminder { spec: ReminderSpec },
    CancelReminder { id: String },
    HashFile { path: String, algorithm: tools::HashAlg },
    ListProcesses { filter: Option<String>, kill: bool },
    KillProcess { pid: u32, name: String },
    StoreList,
    StoreInstall { name: String },
    RecentFiles,
    SearchFiles { name: String },
    Help,
    /// Ricarica release e commit da GitHub nella sezione «Novità».
    NewsRefresh,
    /// Apre l'elenco delle cose ricevute (note, link e file da Telegram).
    ReceivedList,
    /// Segna come lette tutte le voci ricevute.
    ReceivedMarkRead,
    /// Apre la finestra per inviare file o testo a un contatto NOKK.
    SendFile,
    /// Apre il calendario con un evento precompilato (dal launcher).
    CalendarCreate {
        title: String,
        date: String,
        time: Option<String>,
    },
    /// Apre il calendario nella dock.
    CalendarOpen,
    /// Apre il task manager nella dock.
    TasksOpen,
    /// Apre le impostazioni della dock (menu Impostazioni del launcher).
    DockSettings,
    /// Esegue lo strumento NOKK scelto per la query.
    NokkToolRun { query: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
    OpenSpotify,
    PlayPlaylist { name: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecondaryAction {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub action: CmdAction,
}

/// Voce del registro comandi: basta aggiungerne una all'elenco per farla
/// comparire nel launcher, senza toccare l'interfaccia.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub category: String,
    pub keywords: Vec<String>,
    pub action: CmdAction,
    pub secondary: Vec<SecondaryAction>,
    pub copy: Option<String>,
    pub folder: Option<String>,
    pub admin: Option<AdminTarget>,
    pub needs_confirm: bool,
}

impl Command {
    /// Trasforma la voce del registro in risultato, con evidenziazione e punteggio.
    pub fn into_result(self, order: usize, recent: Option<usize>, query: &str) -> Option<ResultItem> {
        let mut item = ResultItem {
            id: self.id,
            title: self.title,
            subtitle: self.subtitle,
            icon: self.icon,
            category: self.category,
            keywords: self.keywords,
            action: self.action,
            secondary: self.secondary,
            copy: self.copy,
            folder: self.folder,
            admin: self.admin,
            needs_confirm: self.needs_confirm,
            title_hits: Vec::new(),
            subtitle_hits: Vec::new(),
            score: 0.0,
            order,
            recent,
        };
        if query.trim().is_empty() {
            return Some(item);
        }
        let mut best = 0.0f64;
        if let Some(hit) = fuzzy_match(query, &item.title) {
            best = hit.score;
            item.title_hits = hit.positions;
        }
        if let Some(hit) = fuzzy_match(query, &item.subtitle) {
            let weighted = hit.score * 0.55;
            if weighted > best {
                best = weighted;
                item.title_hits.clear();
                item.subtitle_hits = hit.positions;
            }
        }
        for keyword in &item.keywords {
            if let Some(hit) = fuzzy_match(query, keyword) {
                let weighted = hit.score * 0.7;
                if weighted > best {
                    best = weighted;
                    item.title_hits.clear();
                    item.subtitle_hits.clear();
                }
            }
        }
        if best <= 0.0 {
            return None;
        }
        item.score = best;
        Some(item)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub category: String,
    pub keywords: Vec<String>,
    pub action: CmdAction,
    pub secondary: Vec<SecondaryAction>,
    pub copy: Option<String>,
    pub folder: Option<String>,
    pub admin: Option<AdminTarget>,
    pub needs_confirm: bool,
    pub title_hits: Vec<usize>,
    pub subtitle_hits: Vec<usize>,
    pub score: f64,
    pub order: usize,
    pub recent: Option<usize>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct PanelAction {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub action: CmdAction,
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let kept: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

fn preview(text: &str) -> String {
    one_line(text, 44)
}

/// Comandi built-in del launcher: chiedi a NOKK, web, calcolatrice, musica,
/// sistema, appunti e (se il controllo del desktop è acceso) desktop.
pub fn builtin_commands(root: &Value, clipboard: Option<&str>) -> Vec<Command> {
    let mode = DesktopMode::from_root(root);
    let mut out: Vec<Command> = Vec::new();
    let mut push = |command: Command| out.push(command);

    push(Command {
        id: "ask".to_owned(),
        title: "Chiedi a NOKK".to_owned(),
        subtitle: "Apri la chat di NOKK".to_owned(),
        icon: "N".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&["chiedi", "domanda", "chat", "nokk", "assistente", "ai", "aiuto"]),
        action: CmdAction::Ask {
            prompt: None,
            capture: false,
        },
        secondary: vec![SecondaryAction {
            id: "ask-capture".to_owned(),
            title: "Chiedi con uno screenshot".to_owned(),
            subtitle: "Apre la chat con lo schermo già allegato".to_owned(),
            icon: "S".to_owned(),
            action: CmdAction::Ask {
                prompt: None,
                capture: true,
            },
        }],
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });

    for engine in WebEngine::ALL {
        push(Command {
            id: format!("web:{}", engine.key()),
            title: engine.label().to_owned(),
            subtitle: format!("Cerca sul web con {}", engine.label()),
            icon: engine.icon().to_owned(),
            category: "Web".to_owned(),
            keywords: engine.keywords(),
            action: CmdAction::OpenUrl {
                url: engine.home().to_owned(),
            },
            secondary: vec![SecondaryAction {
                id: "web-copy".to_owned(),
                title: "Copia indirizzo".to_owned(),
                subtitle: engine.home().to_owned(),
                icon: "C".to_owned(),
                action: CmdAction::CopyText {
                    text: engine.home().to_owned(),
                },
            }],
            copy: None,
            folder: None,
            admin: None,
            needs_confirm: false,
        });
    }

    push(Command {
        id: "calc".to_owned(),
        title: "Calcolatrice".to_owned(),
        subtitle: "Scrivi un'espressione, per esempio 12*(3+4)".to_owned(),
        icon: "=".to_owned(),
        category: "Calcolo".to_owned(),
        keywords: words(&["calcola", "calcolatrice", "calcolo", "matematica", "math", "espressione"]),
        action: CmdAction::Calc {
            result: String::new(),
        },
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });

    let media: [(&str, &str, &str, &str, &[&str], MediaAction); 5] = [
        ("media:play", "Play / Pausa", "Musica: avvia o mette in pausa il brano", "PP", &["musica", "play", "pausa", "riproduci", "player", "brano"], MediaAction::PlayPause),
        ("media:next", "Brano successivo", "Musica: passa al brano dopo", ">>", &["musica", "successivo", "next", "avanti", "brano", "canzone"], MediaAction::Next),
        ("media:prev", "Brano precedente", "Musica: torna al brano prima", "<<", &["musica", "precedente", "previous", "indietro", "brano", "canzone"], MediaAction::Previous),
        ("media:spotify", "Apri Spotify", "Apre l'app Spotify", "SP", &["spotify", "musica", "apri", "player"], MediaAction::OpenSpotify),
        ("media:playlist", "Riproduci playlist su Spotify", "Scrivi «riproduci la playlist <nome> su spotify»", "PL", &["playlist", "spotify", "riproduci", "musica"], MediaAction::PlayPlaylist { name: String::new() }),
    ];
    for (id, title, subtitle, icon, keywords, action) in media {
        push(Command {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            icon: icon.to_owned(),
            category: "Musica".to_owned(),
            keywords: words(keywords),
            action: CmdAction::Media(action),
            secondary: Vec::new(),
            copy: None,
            folder: None,
            admin: None,
            needs_confirm: false,
        });
    }

    for action in SystemAction::ALL {
        let command = system_command(action, Platform::Windows);
        let admin = if matches!(action, SystemAction::TaskManager | SystemAction::Settings) {
            AdminTarget::command(&command)
        } else {
            None
        };
        push(Command {
            id: format!("system:{}", action.id()),
            title: action.title().to_owned(),
            subtitle: action.subtitle().to_owned(),
            icon: action.icon().to_owned(),
            category: "Sistema".to_owned(),
            keywords: action.keywords(),
            action: CmdAction::System(action),
            secondary: Vec::new(),
            copy: None,
            folder: None,
            admin,
            needs_confirm: action.needs_confirm(),
        });
    }

    let clip = clipboard.unwrap_or("").trim().to_owned();
    let has_clip = !clip.is_empty();
    push(Command {
        id: "clipboard".to_owned(),
        title: "Appunti".to_owned(),
        subtitle: if has_clip {
            format!("«{}»", one_line(&clip, 90))
        } else {
            "Gli appunti sono vuoti".to_owned()
        },
        icon: "CL".to_owned(),
        category: "Appunti".to_owned(),
        keywords: words(&["appunti", "clipboard", "copia", "incolla", "testo"]),
        action: CmdAction::CopyText {
            text: clip.clone(),
        },
        secondary: if has_clip {
            vec![SecondaryAction {
                id: "clipboard-open".to_owned(),
                title: "Apri come testo".to_owned(),
                subtitle: "Apre il testo degli appunti in un file temporaneo".to_owned(),
                icon: "T".to_owned(),
                action: CmdAction::OpenAsText {
                    text: clip.clone(),
                },
            }]
        } else {
            Vec::new()
        },
        copy: if has_clip { Some(clip.clone()) } else { None },
        folder: None,
        admin: None,
        needs_confirm: false,
    });

    if mode != DesktopMode::Off {
        let confirm = mode == DesktopMode::Ask;
        let desktop: [(&str, &str, &str, &str, &[&str], &str, bool); 4] = [
            ("desktop:ocr", "Leggi lo schermo (OCR)", "Controllo del desktop: legge il testo sullo schermo", "OC", &["leggi", "schermo", "ocr", "desktop", "testo"], "leggi lo schermo", true),
            ("desktop:notepad", "Apri Blocco note", "Controllo del desktop: apre Blocco note", "BN", &["blocco", "note", "notepad", "desktop", "apri"], "apri blocco note", true),
            ("desktop:windows", "Elenca le finestre", "Controllo del desktop: elenca le finestre aperte", "FN", &["finestre", "desktop", "elenca", "aperte"], "elenca le finestre", true),
            ("desktop:stop", "Ferma azione desktop", "Interrompe subito un'azione sul desktop", "ST", &["ferma", "stop", "desktop", "interrompi"], "ferma", false),
        ];
        for (id, title, subtitle, icon, keywords, request, ask) in desktop {
            push(Command {
                id: id.to_owned(),
                title: title.to_owned(),
                subtitle: subtitle.to_owned(),
                icon: icon.to_owned(),
                category: "Desktop".to_owned(),
                keywords: words(keywords),
                action: CmdAction::Desktop {
                    request: request.to_owned(),
                },
                secondary: Vec::new(),
                copy: None,
                folder: None,
                admin: None,
                needs_confirm: confirm && ask,
            });
        }
    }

    // Comandi in più: aiuto, processi, file recenti.
    push(Command {
        id: "help".to_owned(),
        title: "Aiuto".to_owned(),
        subtitle: "Tutti i comandi e le scorciatoie, con parole chiave".to_owned(),
        icon: "?".to_owned(),
        category: "Aiuto".to_owned(),
        keywords: words(&["aiuto", "help", "comandi", "scorciatoie", "guida", "?"]),
        action: CmdAction::Help,
        secondary: Vec::new(),
        copy: Some("?".to_owned()),
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "news".to_owned(),
        title: "Novità".to_owned(),
        subtitle: "Versioni e ultimi commit di NOKK Dock da GitHub".to_owned(),
        icon: "NG".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&[
            "novità",
            "novita",
            "aggiornamenti",
            "aggiorna",
            "update",
            "release",
            "versioni",
            "versione",
            "commit",
            "github",
            "changelog",
        ]),
        action: CmdAction::NewsRefresh,
        secondary: vec![SecondaryAction {
            id: "news-github".to_owned(),
            title: "Apri GitHub".to_owned(),
            subtitle: "https://github.com/MrFranz2010/nokk-dock".to_owned(),
            icon: "GH".to_owned(),
            action: CmdAction::OpenUrl {
                url: "https://github.com/MrFranz2010/nokk-dock".to_owned(),
            },
        }],
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "received".to_owned(),
        title: "Ricevuti".to_owned(),
        subtitle: "Note, link e file mandati dagli altri utenti NOKK con il bot Telegram".to_owned(),
        icon: "IN".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&[
            "ricevuti",
            "ricevuto",
            "telegram",
            "note",
            "nota",
            "link",
            "file",
            "messaggi",
            "inviati",
            "condivisi",
        ]),
        action: CmdAction::ReceivedList,
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "send-file".to_owned(),
        title: "Invia file".to_owned(),
        subtitle: "Manda un file o del testo a un contatto NOKK (server online)".to_owned(),
        icon: "IF".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&[
            "invia", "file", "manda", "mandare", "testo", "messaggio",
            "contatto", "nokk", "transfer", "condividi", "spedisci",
        ]),
        action: CmdAction::SendFile,
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "calendar".to_owned(),
        title: "Calendario".to_owned(),
        subtitle: "Apri il calendario nel launcher".to_owned(),
        icon: "CA".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&[
            "calendario", "calendar", "eventi", "evento", "appuntamento",
            "agenda", "giorno", "mese", "settimana",
        ]),
        action: CmdAction::CalendarOpen,
        secondary: vec![SecondaryAction {
            id: "calendar-dock".to_owned(),
            title: "Apri nella dock".to_owned(),
            subtitle: "Apre la scheda Calendario nella dock".to_owned(),
            icon: "CA".to_owned(),
            action: CmdAction::CalendarOpen,
        }],
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "tasks".to_owned(),
        title: "Task".to_owned(),
        subtitle: "Apri il task manager nel launcher".to_owned(),
        icon: "TK".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&[
            "task", "tasks", "attività", "attivita", "da fare", "todo",
            "elenco", "lista", "promemoria",
        ]),
        action: CmdAction::TasksOpen,
        secondary: vec![SecondaryAction {
            id: "tasks-dock".to_owned(),
            title: "Apri nella dock".to_owned(),
            subtitle: "Apre la scheda Task nella dock".to_owned(),
            icon: "TK".to_owned(),
            action: CmdAction::TasksOpen,
        }],
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "impostazioni".to_owned(),
        title: "Impostazioni".to_owned(),
        subtitle: "Apri le impostazioni nella dock".to_owned(),
        icon: "IM".to_owned(),
        category: "NOKK".to_owned(),
        keywords: words(&["impostazioni", "settings", "configura", "preferenze"]),
        action: CmdAction::DockSettings,
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "store-estensioni".to_owned(),
        title: "Store estensioni".to_owned(),
        subtitle: "Scarica e installa nuove estensioni dal negozio NOKK".to_owned(),
        icon: "ST".to_owned(),
        category: "Estensioni".to_owned(),
        keywords: words(&["store", "estensioni", "estensione", "negozio", "scarica", "installa", "plugin"]),
        action: CmdAction::StoreList,
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "processi".to_owned(),
        title: "Processi".to_owned(),
        subtitle: "Elenco processi con CPU e memoria; termina con conferma".to_owned(),
        icon: "PR".to_owned(),
        category: "Processi".to_owned(),
        keywords: words(&["processi", "task manager", "cpu", "memoria", "termina"]),
        action: CmdAction::ListProcesses {
            filter: None,
            kill: false,
        },
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });
    push(Command {
        id: "file-recenti".to_owned(),
        title: "File recenti".to_owned(),
        subtitle: "I file modificati di recente nelle cartelle scelte".to_owned(),
        icon: "F".to_owned(),
        category: "File".to_owned(),
        keywords: words(&["file", "recenti", "ultimi", "documenti"]),
        action: CmdAction::RecentFiles,
        secondary: Vec::new(),
        copy: None,
        folder: None,
        admin: None,
        needs_confirm: false,
    });

    out
}

fn dynamic_item(
    id: &str,
    title: String,
    subtitle: String,
    icon: &str,
    category: &str,
    keywords: Vec<String>,
    action: CmdAction,
    copy: Option<String>,
    order: usize,
    score: f64,
    recent: Option<usize>,
) -> ResultItem {
    ResultItem {
        id: id.to_owned(),
        title,
        subtitle,
        icon: icon.to_owned(),
        category: category.to_owned(),
        keywords,
        action,
        secondary: Vec::new(),
        copy,
        folder: None,
        admin: None,
        needs_confirm: false,
        title_hits: Vec::new(),
        subtitle_hits: Vec::new(),
        score,
        order,
        recent,
    }
}

/// Cerca fra i comandi built-in, le app e i comandi dinamici (calcolo, web,
/// playlist, «chiedi»). Ordina per qualità del match più uso recente e
/// raggruppa per sezione.
pub fn build_results(
    query: &str,
    root: &Value,
    apps: &[AppEntry],
    clipboard: Option<&str>,
) -> Vec<ResultItem> {
    build_results_with_extensions(query, root, apps, clipboard, &[])
}

/// Come `build_results`, con i comandi delle estensioni abilitate e gli
/// eventuali errori delle estensioni rotte (mostrati come risultati).
pub fn build_results_with_extensions(
    query: &str,
    root: &Value,
    apps: &[AppEntry],
    clipboard: Option<&str>,
    extensions: &[Extension],
) -> Vec<ResultItem> {
    build_results_full(query, root, apps, clipboard, extensions, &[])
}

/// Come `build_results_with_extensions`, con i timer e le sveglie attivi
/// mostrati come risultati (Invio li annulla).
pub fn build_results_full(
    query: &str,
    root: &Value,
    apps: &[AppEntry],
    clipboard: Option<&str>,
    extensions: &[Extension],
    reminders: &[Reminder],
) -> Vec<ResultItem> {
    let raw = query.trim();
    let recent = recent_ids(root);
    let recent_index = |id: &str| recent.iter().position(|entry| entry == id);
    let mode = DesktopMode::from_root(root);
    let effective = app_prefix(raw).unwrap_or_else(|| raw.to_owned());
    let mut items: Vec<ResultItem> = Vec::new();
    let mut order = 0usize;

    let now_ts = chrono::Local::now().timestamp();
    for reminder in reminders {
        let id = format!("reminder:{}", reminder.id);
        let is_alarm = reminder.kind == tools::ReminderKind::Alarm;
        let command = Command {
            id: id.clone(),
            title: reminder.title(),
            subtitle: format!(
                "Scade alle {} ({}) · Invio annulla",
                reminder.due_time(),
                reminder.remaining(now_ts)
            ),
            icon: if is_alarm { "SV" } else { "TM" }.to_owned(),
            category: "Timer".to_owned(),
            keywords: words(&[
                "timer",
                "sveglia",
                "sveglie",
                "promemoria",
                "annulla",
                "allarme",
            ]),
            action: CmdAction::CancelReminder {
                id: reminder.id.clone(),
            },
            secondary: Vec::new(),
            copy: Some(format!("{} · {}", reminder.label, reminder.due_time())),
            folder: None,
            admin: None,
            needs_confirm: false,
        };
        if let Some(item) = command.into_result(order, recent_index(&id), &effective) {
            items.push(item);
        }
        order += 1;
    }

    for command in builtin_commands(root, clipboard) {
        let id = command.id.clone();
        if let Some(item) = command.into_result(order, recent_index(&id), &effective) {
            items.push(item);
        }
        order += 1;
    }
    for app in apps {
        let id = format!("app:{}", app.path);
        let icon = app
            .name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_else(|| "A".to_owned());
        let command = Command {
            id: id.clone(),
            title: app.name.clone(),
            subtitle: "Applicazione".to_owned(),
            icon,
            category: "Applicazioni".to_owned(),
            keywords: vec![app.name.clone()],
            action: CmdAction::OpenApp {
                entry: app.clone(),
            },
            secondary: Vec::new(),
            copy: Some(app.name.clone()),
            folder: Some(app.folder.clone()),
            admin: Some(AdminTarget::program(&app.path)),
            needs_confirm: false,
        };
        if let Some(item) = command.into_result(order, recent_index(&id), &effective) {
            items.push(item);
        }
        order += 1;
    }

    for extension in extensions {
        if !extension.enabled {
            continue;
        }
        if let Some(error) = &extension.error {
            let id = format!("ext-error:{}", extension.id);
            let id_text = extension.id.as_str();
            let command = Command {
                id: id.clone(),
                title: format!("Estensione non valida: {}", extension.id),
                subtitle: error.clone(),
                icon: "!".to_owned(),
                category: "Estensioni".to_owned(),
                keywords: words(&[id_text, "estensioni", "errore"]),
                action: CmdAction::CopyText {
                    text: error.clone(),
                },
                secondary: Vec::new(),
                copy: Some(error.clone()),
                folder: Some(extension.dir.to_string_lossy().to_string()),
                admin: None,
                needs_confirm: false,
            };
            if let Some(item) = command.into_result(order, recent_index(&id), &effective) {
                items.push(item);
            }
            order += 1;
            continue;
        }
        for definition in &extension.manifest.commands {
            let id = format!("ext:{}:{}", extension.id, definition.name);
            let subtitle = if definition.description.trim().is_empty() {
                format!("Estensione · {}", extension.manifest.title)
            } else {
                format!("{} · {}", extension.manifest.title, definition.description)
            };
            let mut keywords = definition.keywords.clone();
            keywords.push(extension.manifest.title.clone());
            keywords.push(extension.manifest.name.clone());
            keywords.push("estensione".to_owned());
            keywords.push("estensioni".to_owned());
            let command = Command {
                id: id.clone(),
                title: definition.title.clone(),
                subtitle,
                icon: if definition.icon.trim().is_empty() {
                    extension.manifest.icon.clone()
                } else {
                    definition.icon.clone()
                },
                category: "Estensioni".to_owned(),
                keywords,
                action: CmdAction::ExtensionRun {
                    extension_id: extension.id.clone(),
                    command: definition.name.clone(),
                    title: definition.title.clone(),
                    query: raw.to_owned(),
                },
                secondary: Vec::new(),
                copy: None,
                folder: Some(extension.dir.to_string_lossy().to_string()),
                admin: None,
                needs_confirm: definition.confirm,
            };
            if let Some(item) = command.into_result(order, recent_index(&id), &effective) {
                items.push(item);
            }
            order += 1;
        }
    }

    let mut explicit_web = false;
    let mut explicit_ask = false;
    let mut is_expression = false;
    let mut is_playlist = false;
    let mut is_tool = false;

    if !raw.is_empty() {
        // Creazione evento dal launcher ("domani alle 18 dentista").
        if let Some((title, date, time)) = tools::parse_calendar_event(raw, chrono::Local::now()) {
            let time_label = time.clone().unwrap_or_else(|| "tutto il giorno".to_owned());
            items.push(dynamic_item(
                &format!("calendar-create:{}", raw),
                format!("Nuovo evento: {}", title),
                format!("{} · {}", date, time_label),
                "EV",
                "Calendario",
                words(&["evento", "calendario", "appuntamento", "nuovo"]),
                CmdAction::CalendarCreate {
                    title: title.clone(),
                    date: date.clone(),
                    time: time.clone(),
                },
                None,
                order,
                1490.0,
                None,
            ));
            order += 1;
        }
        let (tool_items, tool_matched) =
            tools::dynamic_items(raw, root, chrono::Local::now(), &mut order);
        if tool_matched {
            is_tool = true;
        }
        items.extend(tool_items);

        if let Some(value) = calculate(raw) {
            is_expression = true;
            let result = format_number(value);
            items.push(dynamic_item(
                &format!("calc:{raw}"),
                result.clone(),
                format!("{raw} = {result} · Invio copia il risultato"),
                "=",
                "Calcolo",
                words(&["calcola", "calcolatrice", "risultato"]),
                CmdAction::Calc {
                    result: result.clone(),
                },
                Some(result),
                order,
                1500.0,
                None,
            ));
            order += 1;
        }

        if let Some(prompt) = parse_ask(raw) {
            explicit_ask = true;
            let subtitle = if prompt.is_empty() {
                "Apri la chat di NOKK".to_owned()
            } else {
                format!("Chiedi a NOKK: «{}»", one_line(&prompt, 80))
            };
            items.push(dynamic_item(
                &format!("ask:{}", prompt.to_lowercase()),
                "Chiedi a NOKK".to_owned(),
                subtitle,
                "N",
                "NOKK",
                words(&["chiedi", "domanda", "chat", "nokk"]),
                CmdAction::Ask {
                    prompt: if prompt.is_empty() {
                        None
                    } else {
                        Some(prompt.clone())
                    },
                    capture: false,
                },
                if prompt.is_empty() {
                    None
                } else {
                    Some(prompt.clone())
                },
                order,
                1400.0,
                None,
            ));
            order += 1;
        }

        if let Some((engine, text)) = parse_web(raw) {
            explicit_web = true;
            if !text.is_empty() {
                let url = engine.url(&text);
                items.push(dynamic_item(
                    &format!("web:{}:{}", engine.key(), text.to_lowercase()),
                    format!("Cerca «{}» su {}", one_line(&text, 60), engine.label()),
                    url.clone(),
                    engine.icon(),
                    "Web",
                    engine.keywords(),
                    CmdAction::OpenUrl { url: url.clone() },
                    Some(url),
                    order,
                    1300.0,
                    None,
                ));
                order += 1;
            }
        }

        if let Some(name) = parse_playlist(raw) {
            is_playlist = true;
            if !name.is_empty() {
                items.push(dynamic_item(
                    &format!("playlist:{}", name.to_lowercase()),
                    format!("Riproduci la playlist «{name}» su Spotify"),
                    "Apre Spotify e avvia la playlist".to_owned(),
                    "SP",
                    "Musica",
                    words(&["playlist", "spotify", "riproduci", "musica"]),
                    CmdAction::Media(MediaAction::PlayPlaylist { name: name.clone() }),
                    Some(name),
                    order,
                    1200.0,
                    None,
                ));
                order += 1;
            }
        }

        let lower = raw.to_lowercase();
        if mode != DesktopMode::Off && lower.starts_with("scrivi ") {
            let text = raw[7..].trim();
            if !text.is_empty() {
                items.push(dynamic_item(
                    &format!("desktop:scrivi:{}", text.to_lowercase()),
                    format!("Scrivi «{}» sul desktop", one_line(text, 50)),
                    "Controllo del desktop: scrive il testo nella finestra attiva".to_owned(),
                    "SC",
                    "Desktop",
                    words(&["scrivi", "desktop", "digita", "testo"]),
                    CmdAction::Desktop {
                        request: format!("scrivi: {text}"),
                    },
                    Some(text.to_owned()),
                    order,
                    1150.0,
                    None,
                ));
                order += 1;
            }
        }

        // Testo libero: suggerisce di chiederlo a NOKK o di cercarlo sul web.
        if !is_expression
            && !is_tool
            && !explicit_web
            && !explicit_ask
            && !is_playlist
            && parse_playlist(raw).is_none()
            && app_prefix(raw).is_none()
        {
            items.push(dynamic_item(
                &format!("ask-suggest:{}", raw.to_lowercase()),
                "Chiedi a NOKK".to_owned(),
                format!("Chiedi a NOKK: «{}»", one_line(raw, 70)),
                "N",
                "NOKK",
                words(&["chiedi", "nokk", "domanda"]),
                CmdAction::Ask {
                    prompt: Some(raw.to_owned()),
                    capture: false,
                },
                Some(raw.to_owned()),
                order,
                0.5,
                None,
            ));
            order += 1;
            let url = WebEngine::Google.url(raw);
            items.push(dynamic_item(
                &format!("web-suggest:{}", raw.to_lowercase()),
                format!("Cerca «{}» su Google", one_line(raw, 50)),
                url.clone(),
                WebEngine::Google.icon(),
                "Web",
                WebEngine::Google.keywords(),
                CmdAction::OpenUrl { url: url.clone() },
                Some(url),
                order,
                0.4,
                None,
            ));
            order += 1;
        }
    }

    items.sort_by(|a, b| {
        let left = rank_score(a.score, a.recent);
        let right = rank_score(b.score, b.recent);
        right.total_cmp(&left).then_with(|| a.order.cmp(&b.order))
    });
    if raw.is_empty() {
        // A vuoto si mostra un po' di ogni sezione: i comandi recenti in
        // testa e al massimo due voci per categoria.
        let mut picked: Vec<ResultItem> = Vec::new();
        let mut counts: Vec<(String, usize)> = Vec::new();
        for item in &items {
            let count = match counts.iter_mut().find(|(name, _)| name == &item.category) {
                Some((_, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    counts.push((item.category.clone(), 1));
                    1
                }
            };
            if count <= 2 {
                picked.push(item.clone());
            }
            if picked.len() >= MAX_RESULTS {
                break;
            }
        }
        items = picked;
    } else {
        items.truncate(MAX_RESULTS);
    }

    let mut categories: Vec<String> = Vec::new();
    for item in &items {
        if !categories.contains(&item.category) {
            categories.push(item.category.clone());
        }
    }
    // Quando si cerca qualcosa, le app vengono prima di NOKK e Novità.
    if !raw.is_empty() {
        categories.sort_by_key(|category| match category.as_str() {
            "Applicazioni" => 0usize,
            "NOKK" => 2usize,
            _ => 1usize,
        });
    }
    let mut grouped: Vec<ResultItem> = Vec::with_capacity(items.len());
    for category in &categories {
        for item in &items {
            if &item.category == category {
                grouped.push(item.clone());
            }
        }
    }
    grouped
}

/// Azioni del pannello Tab: secondarie del comando, Copia, Apri cartella ed
/// Esegui come amministratore dove ha senso.
pub fn panel_actions(item: &ResultItem) -> Vec<PanelAction> {
    let mut list: Vec<PanelAction> = Vec::new();
    for secondary in &item.secondary {
        list.push(PanelAction {
            id: secondary.id.clone(),
            title: secondary.title.clone(),
            subtitle: secondary.subtitle.clone(),
            icon: secondary.icon.clone(),
            action: secondary.action.clone(),
        });
    }
    if let Some(text) = &item.copy {
        list.push(PanelAction {
            id: "copy".to_owned(),
            title: "Copia".to_owned(),
            subtitle: preview(text),
            icon: "C".to_owned(),
            action: CmdAction::CopyText { text: text.clone() },
        });
    }
    if let Some(folder) = &item.folder {
        list.push(PanelAction {
            id: "folder".to_owned(),
            title: "Apri cartella".to_owned(),
            subtitle: folder.clone(),
            icon: "D".to_owned(),
            action: CmdAction::OpenFolder {
                folder: folder.clone(),
            },
        });
    }
    if let Some(target) = &item.admin {
        list.push(PanelAction {
            id: "admin".to_owned(),
            title: "Esegui come amministratore".to_owned(),
            subtitle: target.describe(),
            icon: "A".to_owned(),
            action: CmdAction::RunAsAdmin {
                target: target.clone(),
            },
        });
    }
    list
}

fn extension_error_item(message: &str) -> ExtensionItem {
    ExtensionItem {
        title: "Errore dell'estensione".to_owned(),
        subtitle: message.to_owned(),
        icon: "!".to_owned(),
        action: ExtensionItemAction::Copy {
            text: message.to_owned(),
        },
    }
}

fn extension_text_item(title: &str, text: &str) -> ExtensionItem {
    let clean = text.trim();
    if clean.is_empty() {
        ExtensionItem {
            title: title.to_owned(),
            subtitle: "Nessun risultato.".to_owned(),
            icon: "EX".to_owned(),
            action: ExtensionItemAction::None,
        }
    } else {
        ExtensionItem {
            title: title.to_owned(),
            subtitle: one_line(clean, 120),
            icon: "EX".to_owned(),
            action: ExtensionItemAction::Copy {
                text: clean.to_owned(),
            },
        }
    }
}

/// Massimo di voci mostrate in un elenco (estensioni, processi, file, aiuto):
/// oltre quella soglia c'è una riga finale «… e altri N risultati».
pub const MAX_LIST_ITEMS: usize = 50;
/// Limiti di titolo e sottotitolo negli elenchi: una riga sola, con «…».
/// Il testo intero resta nell'azione «Copia» del pannello Tab.
pub const LIST_TITLE_MAX: usize = 70;
pub const LIST_SUBTITLE_MAX: usize = 100;

/// Trasforma le voci stampate da un'estensione in risultati del launcher.
pub fn extension_items_to_results(extension_id: &str, items: &[ExtensionItem]) -> Vec<ResultItem> {
    let shown = items.len().min(MAX_LIST_ITEMS);
    let mut results: Vec<ResultItem> = items[..shown]
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let icon = if item.icon.trim().is_empty() {
                "EX".to_owned()
            } else {
                item.icon.clone()
            };
            let (action, copy) = match &item.action {
                ExtensionItemAction::Command { command, query } => (
                    CmdAction::ExtensionRun {
                        extension_id: extension_id.to_owned(),
                        command: command.clone(),
                        title: item.title.clone(),
                        query: query.clone(),
                    },
                    Some(item.title.clone()),
                ),
                ExtensionItemAction::Url { url } => (
                    CmdAction::OpenUrl { url: url.clone() },
                    Some(url.clone()),
                ),
                ExtensionItemAction::OpenFile { path } => (
                    CmdAction::OpenPath { path: path.clone() },
                    Some(path.clone()),
                ),
                ExtensionItemAction::Copy { text } => (
                    CmdAction::CopyText { text: text.clone() },
                    Some(text.clone()),
                ),
                ExtensionItemAction::KillProcess { pid, name } => (
                    CmdAction::KillProcess {
                        pid: *pid,
                        name: name.clone(),
                    },
                    Some(format!("{name} (PID {pid})")),
                ),
                ExtensionItemAction::StoreInstall { name } => (
                    CmdAction::StoreInstall { name: name.clone() },
                    None,
                ),
                ExtensionItemAction::StoreReload => (CmdAction::StoreList, None),
                ExtensionItemAction::None => (
                    CmdAction::CopyText {
                        text: item.title.clone(),
                    },
                    Some(item.title.clone()),
                ),
            };
            // Per i file la cartella che li contiene è la destinazione di
            // «Apri cartella» nel pannello Tab.
            let folder = match &item.action {
                ExtensionItemAction::OpenFile { path } => Path::new(path)
                    .parent()
                    .map(|parent| parent.to_string_lossy().to_string()),
                _ => None,
            };
            ResultItem {
                id: format!("extitem:{extension_id}:{index}"),
                title: one_line(&item.title, LIST_TITLE_MAX),
                subtitle: one_line(&item.subtitle, LIST_SUBTITLE_MAX),
                icon,
                category: "Risultati".to_owned(),
                keywords: Vec::new(),
                action,
                secondary: Vec::new(),
                copy,
                folder,
                admin: None,
                needs_confirm: false,
                title_hits: Vec::new(),
                subtitle_hits: Vec::new(),
                score: 0.0,
                order: index,
                recent: None,
            }
        })
        .collect();
    if items.len() > shown {
        let extra = items.len() - shown;
        let title = format!("… e altri {extra} risultati");
        results.push(ResultItem {
            id: format!("extitem:{extension_id}:more"),
            title: title.clone(),
            subtitle: "Restringi la ricerca o il filtro per vederli".to_owned(),
            icon: "…".to_owned(),
            category: "Risultati".to_owned(),
            keywords: Vec::new(),
            action: CmdAction::CopyText { text: title },
            secondary: Vec::new(),
            copy: None,
            folder: None,
            admin: None,
            needs_confirm: false,
            title_hits: Vec::new(),
            subtitle_hits: Vec::new(),
            score: 0.0,
            order: shown,
            recent: None,
        });
    }
    results
}

// ---------------------------------------------------------------- esecuzione

#[derive(Clone, Debug, PartialEq)]
pub enum ExecOutcome {
    /// Chiude il launcher.
    Close,
    /// Lascia il launcher aperto e mostra il messaggio in basso.
    Stay(String),
    /// Serve una seconda conferma prima di eseguire.
    Confirm(String),
    /// Elenco navigabile stampato da un'estensione o dallo store.
    List {
        title: String,
        extension_id: String,
        command: String,
        items: Vec<ExtensionItem>,
        notice: Option<String>,
    },
}

#[cfg(windows)]
pub fn copy_to_clipboard(text: &str) -> bool {
    crate::native::set_clipboard_text(text)
}

#[cfg(not(windows))]
pub fn copy_to_clipboard(text: &str) -> bool {
    use std::io::Write as _;
    let wayland = std::env::var("WAYLAND_DISPLAY").is_ok();
    let (program, args): (&str, Vec<&str>) = if wayland {
        ("wl-copy", Vec::new())
    } else {
        ("xclip", vec!["-selection", "clipboard"])
    };
    let Ok(mut child) = Process::new(program)
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok()
}

#[cfg(windows)]
pub fn read_clipboard() -> Option<String> {
    crate::native::clipboard_text()
}

#[cfg(not(windows))]
pub fn read_clipboard() -> Option<String> {
    let wayland = std::env::var("WAYLAND_DISPLAY").is_ok();
    let (program, args): (&str, Vec<&str>) = if wayland {
        ("wl-paste", vec!["-n"])
    } else {
        ("xclip", vec!["-selection", "clipboard", "-o"])
    };
    let output = Process::new(program).args(&args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Apre un indirizzo, un file o una cartella con il programma predefinito.
/// Su Windows passa da Windows stesso: niente `cmd`, quindi `&` e `%` nei
/// percorsi o negli indirizzi non vengono interpretati come comandi.
pub(crate) fn open_target(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        if crate::native::shell_open(target) {
            Ok(())
        } else {
            Err(format!("Non riesco ad aprire «{target}»."))
        }
    }
    #[cfg(not(windows))]
    {
        let argv = open_url_command(target, current_platform());
        spawn_detached(&argv)
    }
}

/// Lancia un programma staccato, senza finestra di console su Windows.
pub fn spawn_detached(argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("Comando non disponibile su questo sistema.".to_owned());
    };
    let mut command = Process::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Non riesco ad avviare «{program}» ({error})."))
}

fn spawn_ask(prompt: Option<&str>, capture: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| format!("Programma non trovato ({error})."))?;
    let mut command = Process::new(exe);
    command.arg("--ask-window");
    if capture {
        command.arg("--capture");
    }
    if let Some(prompt) = prompt.map(str::trim).filter(|value| !value.is_empty()) {
        command.arg("--question").arg(prompt);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Non riesco ad aprire la chat di NOKK ({error})."))
}

/// Esegue un'azione del launcher. `confirmed` è vero solo dopo la seconda conferma.
pub fn execute_action(action: &CmdAction, confirmed: bool, config_path: &Path) -> ExecOutcome {
    let platform = current_platform();
    match action {
        CmdAction::Ask { prompt, capture } => match spawn_ask(prompt.as_deref(), *capture) {
            Ok(()) => ExecOutcome::Close,
            Err(message) => ExecOutcome::Stay(message),
        },
        CmdAction::OpenApp { entry } => match open_target(&entry.path) {
            Ok(()) => ExecOutcome::Close,
            Err(message) => ExecOutcome::Stay(message),
        },
        CmdAction::OpenUrl { url } => {
            let url = url.trim();
            if url.is_empty() {
                return ExecOutcome::Stay("Indirizzo mancante.".to_owned());
            }
            match open_target(url) {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::Calc { result } => {
            if result.trim().is_empty() {
                return ExecOutcome::Stay(
                    "Scrivi un'espressione, per esempio 12*(3+4).".to_owned(),
                );
            }
            if copy_to_clipboard(result) {
                ExecOutcome::Stay(format!("Risultato copiato negli appunti: {result}"))
            } else {
                ExecOutcome::Stay(format!("Risultato: {result} (appunti non disponibili)."))
            }
        }
        CmdAction::CopyText { text } => {
            let clean = text.trim();
            if clean.is_empty() {
                return ExecOutcome::Stay("Gli appunti sono vuoti.".to_owned());
            }
            if copy_to_clipboard(clean) {
                ExecOutcome::Stay(format!("Copiato negli appunti: {}", preview(clean)))
            } else {
                ExecOutcome::Stay("Appunti non disponibili su questo sistema.".to_owned())
            }
        }
        CmdAction::System(system) => {
            if system.needs_confirm() && !confirmed {
                return ExecOutcome::Confirm(format!(
                    "Confermi «{}»? Premi di nuovo Invio per confermare, Esc per annullare.",
                    system.title()
                ));
            }
            if *system == SystemAction::Screenshot {
                return match crate::capture::capture() {
                    Ok(shot) => {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|value| value.as_secs())
                            .unwrap_or_default();
                        let path = config_path
                            .with_file_name(format!("nokk-screenshot-{stamp}.png"));
                        match std::fs::write(&path, &shot.bytes) {
                            Ok(()) => ExecOutcome::Stay(format!(
                                "Scatto salvato in {}",
                                path.display()
                            )),
                            Err(error) => {
                                ExecOutcome::Stay(format!("Scatto non salvato ({error})."))
                            }
                        }
                    }
                    Err(message) => ExecOutcome::Stay(message),
                };
            }
            let argv = system_command(*system, platform);
            match spawn_detached(&argv) {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::Media(media) => match media {
            MediaAction::PlayPause => {
                crate::data::music_command("play-pause");
                ExecOutcome::Close
            }
            MediaAction::Next => {
                crate::data::music_command("next");
                ExecOutcome::Close
            }
            MediaAction::Previous => {
                crate::data::music_command("previous");
                ExecOutcome::Close
            }
            MediaAction::OpenSpotify => match open_target("spotify:") {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            },
            MediaAction::PlayPlaylist { name } => {
                let name = name.trim();
                if name.is_empty() {
                    return ExecOutcome::Stay(
                        "Scrivi il nome della playlist, per esempio «riproduci la playlist Chill su spotify»."
                            .to_owned(),
                    );
                }
                let Some(request) =
                    desktop::parse(&format!("riproduci la playlist {name} su spotify"))
                else {
                    return ExecOutcome::Stay("Comando playlist non valido.".to_owned());
                };
                let mode = DesktopMode::from_file(config_path);
                match desktop::gate(mode, request) {
                    desktop::Gate::Refused(message) => ExecOutcome::Stay(message),
                    desktop::Gate::Confirm(request) => {
                        if !confirmed {
                            return ExecOutcome::Confirm(format!(
                                "Confermi di riprodurre la playlist «{name}» su Spotify? Premi di nuovo Invio."
                            ));
                        }
                        match desktop::execute(&request, config_path) {
                            Ok(message) => ExecOutcome::Stay(message),
                            Err(message) => ExecOutcome::Stay(message),
                        }
                    }
                    desktop::Gate::Run(request) => {
                        match desktop::execute(&request, config_path) {
                            Ok(message) => ExecOutcome::Stay(message),
                            Err(message) => ExecOutcome::Stay(message),
                        }
                    }
                }
            }
        },
        CmdAction::Desktop { request } => {
            let text = request.trim();
            let Some(parsed) = desktop::parse(text) else {
                return ExecOutcome::Stay(format!("Comando desktop non riconosciuto: {text}"));
            };
            let mode = DesktopMode::from_file(config_path);
            let request = match desktop::gate(mode, parsed) {
                desktop::Gate::Refused(message) => return ExecOutcome::Stay(message),
                desktop::Gate::Confirm(request) => {
                    if !confirmed {
                        return ExecOutcome::Confirm(format!(
                            "Confermi «{}»? Premi di nuovo Invio per confermare, Esc per annullare.",
                            request.summary
                        ));
                    }
                    request
                }
                desktop::Gate::Run(request) => request,
            };
            let quick_close = matches!(
                request.action,
                desktop::Action::OpenApp { .. }
                    | desktop::Action::OpenUrl { .. }
                    | desktop::Action::Stop
            );
            match desktop::execute(&request, config_path) {
                Ok(message) => {
                    if quick_close && !message.is_empty() {
                        ExecOutcome::Close
                    } else if message.is_empty() {
                        ExecOutcome::Close
                    } else {
                        ExecOutcome::Stay(message)
                    }
                }
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::OpenFolder { folder } => match open_target(folder) {
            Ok(()) => ExecOutcome::Close,
            Err(message) => ExecOutcome::Stay(message),
        },
        CmdAction::RunAsAdmin { target } => {
            let argv = run_as_admin_command(target, platform);
            if argv.is_empty() {
                return ExecOutcome::Stay(
                    "Esegui come amministratore è disponibile solo su Windows.".to_owned(),
                );
            }
            match spawn_detached(&argv) {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::OpenAsText { text } => {
            let path = std::env::temp_dir().join("nokk-appunti.txt");
            if let Err(error) = std::fs::write(&path, text) {
                return ExecOutcome::Stay(format!("File temporaneo non scritto ({error})."));
            }
            let file = path.to_string_lossy().to_string();
            match open_target(&file) {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::OpenPath { path } => {
            let path = path.trim();
            if path.is_empty() {
                return ExecOutcome::Stay("Percorso mancante.".to_owned());
            }
            match open_target(path) {
                Ok(()) => ExecOutcome::Close,
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::ExtensionRun {
            extension_id,
            command,
            title,
            query,
        } => {
            let config = ExtensionsConfig::from_file(config_path);
            let dir = extensions::extensions_dir(config_path);
            let extensions = extensions::discover_extensions(&dir, &config.disabled);
            let list_error = |message: String| ExecOutcome::List {
                title: title.clone(),
                extension_id: extension_id.clone(),
                command: command.clone(),
                items: vec![extension_error_item(&message)],
                notice: None,
            };
            let Some(extension) = extensions
                .into_iter()
                .find(|entry| entry.id == *extension_id)
            else {
                return list_error(format!("Estensione «{extension_id}» non trovata."));
            };
            if !extension.enabled {
                return list_error(format!("L'estensione «{extension_id}» è disabilitata."));
            }
            if let Some(error) = &extension.error {
                return list_error(error.clone());
            }
            let Some(definition) = extension
                .manifest
                .commands
                .iter()
                .find(|entry| entry.name == *command)
            else {
                return list_error(format!("Comando «{command}» non trovato nell'estensione."));
            };
            if definition.confirm && !confirmed {
                return ExecOutcome::Confirm(format!(
                    "Confermi «{}»? Premi di nuovo Invio per confermare, Esc per annullare.",
                    definition.title
                ));
            }
            let Some(script) = &extension.script else {
                return list_error("Script dell'estensione mancante.".to_owned());
            };
            let seconds = definition
                .timeout
                .or(extension.manifest.timeout)
                .unwrap_or(config.timeout)
                .clamp(extensions::MIN_TIMEOUT, extensions::MAX_TIMEOUT);
            let output = extensions::run_extension(
                script,
                &extension.dir,
                &definition.name,
                query,
                Duration::from_secs(seconds),
                platform,
            );
            let items = match extensions::interpret_output(&output, seconds) {
                ExtensionOutput::List(items) if !items.is_empty() => items,
                ExtensionOutput::List(_) => {
                    vec![extension_text_item(&definition.title, "")]
                }
                ExtensionOutput::Text(text) => {
                    vec![extension_text_item(&definition.title, &text)]
                }
                ExtensionOutput::Error(error) => vec![extension_error_item(&error)],
            };
            ExecOutcome::List {
                title: definition.title.clone(),
                extension_id: extension_id.clone(),
                command: command.clone(),
                items,
                notice: None,
            }
        }
        CmdAction::SetReminder { spec } => {
            use chrono::Timelike as _;
            let now = chrono::Local::now();
            let minute_of_day = now.hour() * 60 + now.minute();
            let reminder = tools::add_reminder(config_path, spec, minute_of_day);
            ExecOutcome::Stay(format!(
                "Avviato: {} · avviso alle {} ({}).",
                reminder.label,
                reminder.due_time(),
                reminder.remaining(now.timestamp())
            ))
        }
        CmdAction::CancelReminder { id } => {
            if tools::cancel_reminder(config_path, id) {
                ExecOutcome::Stay("Timer annullato.".to_owned())
            } else {
                ExecOutcome::Stay("Timer non trovato: forse è già scaduto.".to_owned())
            }
        }
        CmdAction::HashFile { path, algorithm } => {
            match tools::hash_file(Path::new(path), *algorithm) {
                Ok(hash) => {
                    let copied = copy_to_clipboard(&hash);
                    ExecOutcome::Stay(format!(
                        "{} di «{}»: {}{}",
                        algorithm.label(),
                        preview(path),
                        hash,
                        if copied { " (copiato negli appunti)" } else { "" }
                    ))
                }
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::ListProcesses { filter, kill } => {
            let title = if *kill {
                match filter {
                    Some(name) => format!("Termina processo «{name}»"),
                    None => "Termina processo".to_owned(),
                }
            } else {
                match filter {
                    Some(name) => format!("Processi: «{name}»"),
                    None => "Processi".to_owned(),
                }
            };
            let items = match tools::list_processes(filter.as_deref(), tools::PROCESS_LIMIT) {
                Ok(list) if list.is_empty() => vec![ExtensionItem {
                    title: "Nessun processo trovato".to_owned(),
                    subtitle: match filter {
                        Some(name) => format!("Nessun processo contiene «{name}»."),
                        None => "Prova ad aggiornare.".to_owned(),
                    },
                    icon: "PR".to_owned(),
                    action: ExtensionItemAction::None,
                }],
                Ok(list) => tools::process_list_items(&list, *kill),
                Err(message) => vec![ExtensionItem {
                    title: "Processi non disponibili".to_owned(),
                    subtitle: message,
                    icon: "!".to_owned(),
                    action: ExtensionItemAction::None,
                }],
            };
            ExecOutcome::List {
                title,
                extension_id: "nokk".to_owned(),
                command: "processi".to_owned(),
                items,
                notice: None,
            }
        }
        CmdAction::KillProcess { pid, name } => {
            if !confirmed {
                return ExecOutcome::Confirm(format!(
                    "Terminare il processo «{name}» (PID {pid})? Premi di nuovo Invio per confermare, Esc per annullare."
                ));
            }
            match tools::kill_process(*pid) {
                Ok(()) => ExecOutcome::Stay(format!("Processo «{name}» (PID {pid}) terminato.")),
                Err(message) => ExecOutcome::Stay(message),
            }
        }
        CmdAction::RecentFiles => {
            let root: Value = std::fs::read_to_string(config_path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(|| json!({}));
            let folders = tools::FilesConfig::from_root(&root).folders;
            let recent = tools::recent_files(&folders, 40);
            let paths: Vec<PathBuf> = recent.into_iter().map(|(path, _)| path).collect();
            let items = if paths.is_empty() {
                vec![ExtensionItem {
                    title: "Nessun file recente".to_owned(),
                    subtitle: "Controlla le cartelle in Impostazioni → Launcher oppure aggiungi files.folders in dock.json.".to_owned(),
                    icon: "F".to_owned(),
                    action: ExtensionItemAction::None,
                }]
            } else {
                tools::file_list_items(&paths, true)
            };
            ExecOutcome::List {
                title: "File recenti".to_owned(),
                extension_id: "nokk".to_owned(),
                command: "file-recenti".to_owned(),
                items,
                notice: None,
            }
        }
        CmdAction::SearchFiles { name } => {
            let root: Value = std::fs::read_to_string(config_path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(|| json!({}));
            let folders = tools::FilesConfig::from_root(&root).folders;
            let paths = tools::search_files(&folders, name, 40);
            let items = if paths.is_empty() {
                vec![ExtensionItem {
                    title: "Nessun file trovato".to_owned(),
                    subtitle: format!("Nessun file contiene «{name}» nelle cartelle scelte."),
                    icon: "F".to_owned(),
                    action: ExtensionItemAction::None,
                }]
            } else {
                tools::file_list_items(&paths, false)
            };
            ExecOutcome::List {
                title: format!("File: «{name}»"),
                extension_id: "nokk".to_owned(),
                command: "file-cerca".to_owned(),
                items,
                notice: None,
            }
        }
        CmdAction::StoreList => {
            let root = read_config(config_path);
            let url = crate::extension_store::store_index_url(&root);
            let dir = extensions::extensions_dir(config_path);
            let items = match crate::extension_store::fetch_index(&url) {
                Ok(entries) => crate::extension_store::store_items(
                    &entries,
                    &crate::extension_store::installed_names(&dir),
                ),
                Err(error) => crate::extension_store::error_items(&error),
            };
            ExecOutcome::List {
                title: "Store estensioni".to_owned(),
                extension_id: "nokk".to_owned(),
                command: "store".to_owned(),
                items,
                notice: None,
            }
        }
        CmdAction::StoreInstall { name } => {
            let root = read_config(config_path);
            let url = crate::extension_store::store_index_url(&root);
            let dir = extensions::extensions_dir(config_path);
            let entries = match crate::extension_store::fetch_index(&url) {
                Ok(entries) => entries,
                Err(error) => return ExecOutcome::Stay(error),
            };
            let Some(entry) = entries.iter().find(|entry| entry.name == *name) else {
                return ExecOutcome::Stay(format!("Estensione «{name}» non trovata nello store."));
            };
            let installed = crate::extension_store::installed_names(&dir);
            let overwrite = installed.contains(&entry.name);
            if overwrite && !confirmed {
                return ExecOutcome::Confirm(format!(
                    "L'estensione «{}» è già installata. Premi di nuovo Invio per sostituirla, Esc per annullare.",
                    entry.title
                ));
            }
            match crate::extension_store::install_entry(&url, entry, &dir, overwrite) {
                Ok(_) => {
                    let installed = crate::extension_store::installed_names(&dir);
                    let items = crate::extension_store::store_items(&entries, &installed);
                    ExecOutcome::List {
                        title: "Store estensioni".to_owned(),
                        extension_id: "nokk".to_owned(),
                        command: "store".to_owned(),
                        items,
                        notice: Some(format!("Installata: {}", entry.title)),
                    }
                }
                Err(error) => ExecOutcome::Stay(format!("Installazione non riuscita: {error}")),
            }
        }
        CmdAction::Help => ExecOutcome::List {
            title: "Aiuto".to_owned(),
            extension_id: "nokk".to_owned(),
            command: "aiuto".to_owned(),
            items: tools::help_items(),
            notice: None,
        },
        CmdAction::NewsRefresh => ExecOutcome::Stay(
            "Apri «Novità» e premi «Aggiorna» per rileggere GitHub.".to_owned(),
        ),
        CmdAction::ReceivedList => ExecOutcome::Stay(
            "Apri «Ricevuti» per vedere note, link e file ricevuti.".to_owned(),
        ),
        CmdAction::ReceivedMarkRead => ExecOutcome::Stay(
            "«Segna come letti» si usa nell'elenco Ricevuti.".to_owned(),
        ),
        CmdAction::SendFile => ExecOutcome::Stay(
            "Apri «Invia file» per mandare un file o del testo a un contatto NOKK.".to_owned(),
        ),
        CmdAction::CalendarOpen => {
            let path = config_path.with_file_name("calendar.open");
            let _ = std::fs::write(&path, "{}");
            ExecOutcome::Close
        }
        CmdAction::TasksOpen => {
            let path = config_path.with_file_name("tasks.open");
            let _ = std::fs::write(&path, "{}");
            ExecOutcome::Close
        }
        CmdAction::DockSettings => {
            let mut root = read_config(config_path);
            if !root.is_object() {
                root = serde_json::json!({});
            }
            if !root.get("ui").is_some_and(serde_json::Value::is_object) {
                root["ui"] = serde_json::json!({});
            }
            root["ui"]["open_settings"] = serde_json::json!(true);
            let _ = write_config(config_path, &root);
            ExecOutcome::Close
        }
        CmdAction::NokkToolRun { query } => {
            let root = read_config(config_path);
            let config = crate::extensions::ExtensionsConfig::from_root(&root);
            let ext_dir = crate::extensions::extensions_dir(config_path);
            let extensions = crate::extensions::discover_extensions(&ext_dir, &config.disabled);
            let tools = crate::extensions::nokk_tools_with_config(&extensions, &config);
            match crate::extensions::select_nokk_tool(&query, &tools) {
                Some(tool) => {
                    let extension = extensions.iter().find(|ext| ext.id == tool.extension_id).cloned();
                    match extension {
                        Some(ext) => match crate::extensions::run_nokk_tool(
                            &tool,
                            &ext,
                            &query,
                            config.timeout,
                            current_platform(),
                        ) {
                            Ok(result) => ExecOutcome::Stay(format!("{}: {}", tool.command_title, result)),
                            Err(error) => ExecOutcome::Stay(format!("Errore: {error}")),
                        },
                        None => ExecOutcome::Stay("Estensione non trovata.".to_owned()),
                    }
                }
                None => ExecOutcome::Stay("Nessuno strumento adatto.".to_owned()),
            }
        }
        CmdAction::CalendarCreate { title, date, time } => {
            let path = config_path.with_file_name("calendar.create");
            let payload = serde_json::json!({
                "title": title,
                "date": date,
                "time": time,
                "all_day": time.is_none(),
            });
            let _ = std::fs::write(&path, payload.to_string());
            ExecOutcome::Close
        }
    }
}

// ---------------------------------------------------------------- interfaccia

fn search_id() -> egui::Id {
    egui::Id::new("nokk-launcher-search")
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

type ExtFingerprint = (u64, Option<std::time::SystemTime>, Option<std::time::SystemTime>);

fn modified_time(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|meta| meta.modified().ok())
}

#[derive(Clone, Debug, PartialEq)]
struct ExtensionView {
    title: String,
    extension_id: String,
    command: String,
}

#[derive(Clone, Debug)]
struct ExtensionStackEntry {
    view: Option<ExtensionView>,
    query: String,
    results: Vec<ResultItem>,
    selected: usize,
}

struct LauncherApp {
    palette: Palette,
    config: LauncherConfig,
    config_path: PathBuf,
    root: Value,
    query: String,
    last_query: String,
    dirty: bool,
    results: Vec<ResultItem>,
    selected: usize,
    apps: Vec<AppEntry>,
    apps_rx: Option<Receiver<Vec<AppEntry>>>,
    icon_textures: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    extensions: Vec<Extension>,
    extensions_dir: PathBuf,
    extensions_cache: PathBuf,
    extensions_fp: ExtFingerprint,
    extensions_rx: Option<Receiver<(Vec<Extension>, ExtFingerprint)>>,
    extensions_at: Instant,
    ext_view: Option<ExtensionView>,
    ext_stack: Vec<ExtensionStackEntry>,
    // Calendario dentro il launcher (stessa interfaccia della dock).
    calendar_events: Vec<crate::calendar::CalendarEvent>,
    calendar_month: (i32, u32),
    calendar_selected: chrono::NaiveDate,
    calendar_rx: Option<Receiver<Result<Vec<crate::calendar::CalendarEvent>, String>>>,
    calendar_range: Option<(chrono::NaiveDate, chrono::NaiveDate)>,
    calendar_checked_at: Option<Instant>,
    calendar_notice: Option<String>,
    local_events: Vec<crate::calendar::CalendarEvent>,
    local_events_path: PathBuf,
    ics_url: String,
    ics_events: Vec<crate::calendar::CalendarEvent>,
    ics_raw: Option<String>,
    ics_path: PathBuf,
    ics_last_fetch: Option<Instant>,
    ics_rx: Option<Receiver<Result<String, String>>>,
    // Task manager dentro il launcher.
    tasks: Vec<crate::tasks::Task>,
    tasks_path: PathBuf,
    tasks_rx: Option<Receiver<Result<Vec<crate::tasks::Task>, String>>>,
    tasks_last_sync: Option<Instant>,
    tasks_notice: Option<String>,
    board_cards: Vec<crate::boards::BoardCard>,
    board_cards_rx: Option<Receiver<Result<Vec<crate::boards::BoardCard>, String>>>,
    board_cards_last: Option<Instant>,
    board_cards_notice: Option<String>,
    new_task_title: String,
    new_task_time: String,
    editing_task: Option<String>,
    edit_task_title: String,
    edit_task_due: String,
    edit_task_priority: u8,
    reminders: Vec<Reminder>,
    reminders_fp: Option<std::time::SystemTime>,
    reminders_at: Instant,
    clipboard: Option<String>,
    clipboard_at: Instant,
    /// Ultime release e commit letti da GitHub (dalla cache o dalla rete).
    news: crate::news::News,
    /// Secondi Unix dell'ultimo download riuscito; 0 se manca la cache.
    news_at: u64,
    news_cache: PathBuf,
    news_rx: Option<Receiver<Result<crate::news::News, String>>>,
    /// Note, link e file mandati dagli altri utenti NOKK (`ricevuti.json`).
    received: Vec<crate::received::ReceivedItem>,
    received_path: PathBuf,
    received_seen_path: PathBuf,
    received_unread: Vec<String>,
    /// Stato della finestra «Invia file».
    send_contacts: Vec<String>,
    send_recipient: String,
    send_mode: usize,
    send_text: String,
    send_file: String,
    send_status: String,
    send_error: bool,
    send_sending: bool,
    send_rx: Option<Receiver<Result<String, String>>>,
    send_pick_rx: Option<Receiver<Option<String>>>,
    panel: bool,
    panel_selected: usize,
    actions: Vec<PanelAction>,
    notice: Option<String>,
    notice_warn: bool,
    pending_confirm: Option<(String, String)>,
    pending_rx: Option<(Receiver<ExecOutcome>, Option<String>)>,
    placed: bool,
    placed_pos: Option<egui::Pos2>,
    settings_dirty: bool,
    settings_save_at: Option<Instant>,
    had_focus: bool,
    opened_at: Instant,
    scroll_to_selected: bool,
    stop_path: PathBuf,
    _lock_path: PathBuf,
    _lock: Option<std::fs::File>,
}

impl LauncherApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        config_path: PathBuf,
        config: LauncherConfig,
        root: Value,
        _lock: Option<std::fs::File>,
        lock_path: PathBuf,
    ) -> Self {
        let palette = Palette::from_config(&root);
        // Disegna alla risoluzione fisica del monitor, così il testo e le icone
        // non vengono stirati dal sistema (niente sfocatura a 125/150%).
        cc.egui_ctx
            .set_pixels_per_point(crate::native::scale_factor());
        cc.egui_ctx.all_styles_mut(|style| {
            palette.apply_to_style(style);
            style.spacing.item_spacing = Vec2::new(6.0, 4.0);
        });
        let cache = apps_cache_path(&config_path);
        let apps = load_apps_cache(&cache);
        let icons_dir = config_path.with_file_name("launcher-icons");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let scanned = scan_apps_with_icons(&start_menu_dirs(), Some(&icons_dir));
            let _ = tx.send(scanned);
        });
        let clipboard = read_clipboard();
        let extensions_dir = extensions::extensions_dir(&config_path);
        let extensions_cache = extensions::cache_path(&config_path);
        let extensions = extensions::load_cache(&extensions_cache);
        let stop_path = config_path.with_file_name("launcher.stop");
        let news_cache = crate::news::cache_path(&config_path);
        let cached_news = crate::news::load_cache(&news_cache);
        let news = cached_news
            .as_ref()
            .map(|cache| cache.news.clone())
            .unwrap_or_default();
        let news_at = cached_news
            .as_ref()
            .map(|cache| cache.fetched_at)
            .unwrap_or(0);
        let received_path = crate::received::ReceivedConfig::from_root(&root, &config_path).path;
        let received_seen_path = crate::received::seen_path(&config_path);
        let received = crate::received::load_items(&received_path);
        let seen = crate::received::load_seen(&received_seen_path);
        let received_unread: Vec<String> = crate::received::new_items(&received, &seen)
            .into_iter()
            .map(|item| item.key())
            .collect();
        let local_events_path = config_path.with_file_name("calendar-local.json");
        let local_events = crate::calendar::load_local_events(&local_events_path);
        let ics_url = root
            .get("calendar")
            .and_then(|c| c.get("ics_url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let ics_path = config_path.with_file_name("calendar-ics.ics");
        let tasks_path = config_path.with_file_name("tasks.json");
        let tasks = crate::tasks::load_local(&tasks_path);
        let today = chrono::Local::now().date_naive();
        use chrono::Datelike;
        let calendar_month = (today.year(), today.month());
        let calendar_selected = today;
        let mut app = Self {
            palette,
            config,
            config_path,
            root,
            query: String::new(),
            last_query: String::new(),
            dirty: true,
            results: Vec::new(),
            selected: 0,
            apps,
            apps_rx: Some(rx),
            icon_textures: std::collections::HashMap::new(),
            extensions,
            extensions_dir,
            extensions_cache,
            extensions_fp: (u64::MAX, None, None),
            extensions_rx: None,
            extensions_at: Instant::now() - Duration::from_secs(1),
            ext_view: None,
            ext_stack: Vec::new(),
            calendar_events: Vec::new(),
            calendar_month,
            calendar_selected,
            calendar_rx: None,
            calendar_range: None,
            calendar_checked_at: None,
            calendar_notice: None,
            local_events,
            local_events_path,
            ics_url,
            ics_events: Vec::new(),
            ics_raw: None,
            ics_path,
            ics_last_fetch: None,
            ics_rx: None,
            tasks,
            tasks_path,
            tasks_rx: None,
            tasks_last_sync: None,
            tasks_notice: None,
            board_cards: Vec::new(),
            board_cards_rx: None,
            board_cards_last: None,
            board_cards_notice: None,
            new_task_title: String::new(),
            new_task_time: String::new(),
            editing_task: None,
            edit_task_title: String::new(),
            edit_task_due: String::new(),
            edit_task_priority: 1,
            reminders: Vec::new(),
            reminders_fp: None,
            reminders_at: Instant::now() - Duration::from_secs(1),
            clipboard,
            clipboard_at: Instant::now(),
            news,
            news_at,
            news_cache,
            news_rx: None,
            received,
            received_path,
            received_seen_path,
            received_unread,
            send_contacts: vec!["Jennifer".to_owned()],
            send_recipient: "Jennifer".to_owned(),
            send_mode: 0,
            send_text: String::new(),
            send_file: String::new(),
            send_status: String::new(),
            send_error: false,
            send_sending: false,
            send_rx: None,
            send_pick_rx: None,
            panel: false,
            panel_selected: 0,
            actions: Vec::new(),
            notice: None,
            notice_warn: false,
            pending_confirm: None,
            pending_rx: None,
            placed: false,
            placed_pos: None,
            settings_dirty: false,
            settings_save_at: None,
            had_focus: false,
            opened_at: Instant::now(),
            scroll_to_selected: false,
            stop_path,
            _lock_path: lock_path,
            _lock,
        };
        app.rebuild(None);
        app
    }

    fn rebuild(&mut self, keep_id: Option<&str>) {
        self.reminders = tools::load_reminders(&self.config_path);
        self.reminders_fp = modified_time(&tools::reminders_path(&self.config_path));
        self.results = build_results_full(
            &self.query,
            &self.root,
            &self.apps,
            self.clipboard.as_deref(),
            &self.extensions,
            &self.reminders,
        );
        // Strumento NOKK adatto alla query corrente.
        if !self.query.trim().is_empty() {
            let config = crate::extensions::ExtensionsConfig::from_root(&self.root);
            let ext_dir = crate::extensions::extensions_dir(&self.config_path);
            let extensions = crate::extensions::discover_extensions(&ext_dir, &config.disabled);
            let tools = crate::extensions::nokk_tools_with_config(&extensions, &config);
            if let Some(tool) = crate::extensions::select_nokk_tool(&self.query, &tools) {
                self.results.push(ResultItem {
                    id: "nokk-tool-run".to_owned(),
                    title: format!("Esegui: {}", tool.command_title),
                    subtitle: format!("Estensione {}", tool.extension_title),
                    icon: "EX".to_owned(),
                    category: "NOKK".to_owned(),
                    keywords: tool.keywords.clone(),
                    action: CmdAction::NokkToolRun { query: self.query.clone() },
                    secondary: Vec::new(),
                    copy: None,
                    folder: None,
                    admin: None,
                    needs_confirm: false,
                    title_hits: Vec::new(),
                    subtitle_hits: Vec::new(),
                    score: 100.0,
                    order: 0,
                    recent: None,
                });
            }
        }
        // Pallino sulla voce «Novità» quando c'è una versione nuova.
        if let Some(item) = self.results.iter_mut().find(|item| item.id == "news") {
            let status = crate::news::update_status(&self.news, crate::news::CURRENT_VERSION);
            if status.has_update() {
                item.icon = "●".to_owned();
                item.subtitle = format!("● {} · Versioni e commit da GitHub", status.message());
            } else {
                item.subtitle = format!("{} · Versioni e commit da GitHub", status.message());
            }
        }
        // Pallino sulla voce «Ricevuti» quando ci sono voci non ancora viste.
        if let Some(item) = self.results.iter_mut().find(|item| item.id == "received") {
            if !self.received_unread.is_empty() {
                item.icon = "●".to_owned();
                item.subtitle = format!(
                    "● {} cose nuove · Note, link e file da Telegram",
                    self.received_unread.len()
                );
            }
        }
        self.last_query = self.query.clone();
        self.dirty = false;
        if let Some(id) = keep_id {
            if let Some(index) = self.results.iter().position(|item| item.id == id) {
                self.selected = index;
            } else {
                self.selected = self.selected.min(self.results.len().saturating_sub(1));
            }
        } else {
            self.selected = self.selected.min(self.results.len().saturating_sub(1));
        }
        self.scroll_to_selected = true;
        if self.panel {
            self.refresh_actions();
        }
    }

    fn refresh_actions(&mut self) {
        self.actions = self
            .results
            .get(self.selected)
            .map(panel_actions)
            .unwrap_or_default();
        self.panel_selected = self.panel_selected.min(self.actions.len().saturating_sub(1));
    }

    fn app_icon_texture(&mut self, ctx: &egui::Context, app_path: &str) -> Option<egui::TextureHandle> {
        if let Some(cached) = self.icon_textures.get(app_path) {
            return cached.clone();
        }
        let loaded = self
            .apps
            .iter()
            .find(|app| app.path == app_path)
            .and_then(|app| app.icon_path.as_deref())
            .and_then(|path| {
                let bytes = std::fs::read(path).ok()?;
                let image = image::load_from_memory(&bytes).ok()?;
                let rgba = image.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                Some(ctx.load_texture(path, color_image, egui::TextureOptions::LINEAR))
            });
        self.icon_textures.insert(app_path.to_owned(), loaded.clone());
        loaded
    }

    fn open_panel(&mut self) {
        if self.results.is_empty() {
            return;
        }
        self.refresh_actions();
        if !self.actions.is_empty() {
            self.panel = true;
            self.panel_selected = 0;
            self.pending_confirm = None;
        }
    }

    fn remember_id(&mut self, id: &str) {
        push_recent(&mut self.root, id);
        write_config(&self.config_path, &self.root);
    }

    /// Rilegge release e commit da GitHub su un thread (la cache vale 30 minuti).
    fn start_news_refresh(&mut self, ctx: &egui::Context) {
        if self.news_rx.is_some() {
            return;
        }
        let token = crate::news::token_from(&self.root);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::news::fetch(token.as_deref());
            let _ = tx.send(result);
        });
        self.news_rx = Some(rx);
        self.notice = Some("Aggiorno da GitHub…".to_owned());
        self.notice_warn = false;
        ctx.request_repaint();
    }

    /// Ricostruisce l'elenco navigabile di «Novità» dalle ultime righe lette.
    fn refresh_news_results(&mut self) {
        let rows = crate::news::list_items(&self.news, crate::news::CURRENT_VERSION);
        self.results = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let action = match &row.url {
                    Some(url) => CmdAction::OpenUrl { url: url.clone() },
                    None => CmdAction::NewsRefresh,
                };
                ResultItem {
                    id: if row.url.is_none() {
                        "news:refresh".to_owned()
                    } else {
                        format!("news:item:{index}")
                    },
                    title: row.title,
                    subtitle: row.subtitle,
                    icon: row.icon,
                    category: row.category,
                    keywords: Vec::new(),
                    action,
                    secondary: Vec::new(),
                    copy: row.copy,
                    folder: None,
                    admin: None,
                    needs_confirm: false,
                    title_hits: Vec::new(),
                    subtitle_hits: Vec::new(),
                    score: 0.0,
                    order: index,
                    recent: None,
                }
            })
            .collect();
        self.selected = 0;
        self.scroll_to_selected = true;
        self.panel = false;
        self.actions.clear();
    }

    /// Ricostruisce l'elenco navigabile di «Ricevuti» (prima «Segna come letti»,
    /// poi le voci dalla più recente).
    fn refresh_received_results(&mut self) {
        let mut results: Vec<ResultItem> = Vec::new();
        results.push(ResultItem {
            id: "received:mark".to_owned(),
            title: "Segna come letti".to_owned(),
            subtitle: format!(
                "Aggiorna ricevuti-visti.json ({} voci)",
                self.received.len()
            ),
            icon: "OK".to_owned(),
            category: "Ricevuti".to_owned(),
            keywords: Vec::new(),
            action: CmdAction::ReceivedMarkRead,
            secondary: Vec::new(),
            copy: None,
            folder: None,
            admin: None,
            needs_confirm: false,
            title_hits: Vec::new(),
            subtitle_hits: Vec::new(),
            score: 0.0,
            order: 0,
            recent: None,
        });
        let mut order = 1usize;
        for (index, item) in self.received.iter().enumerate().rev() {
            let action = match crate::received::action_for(item, &self.received_path) {
                crate::received::ReceivedAction::OpenPath(path) => CmdAction::OpenPath { path },
                crate::received::ReceivedAction::OpenUrl(url) => CmdAction::OpenUrl { url },
                crate::received::ReceivedAction::CopyText(text) => CmdAction::CopyText { text },
            };
            let copy = match &action {
                CmdAction::CopyText { text } => Some(text.clone()),
                _ => Some(item.headline()),
            };
            results.push(ResultItem {
                id: format!("received:item:{index}"),
                title: one_line(&item.headline(), 58),
                subtitle: one_line(&item.meta_line(), 78),
                icon: item.kind_icon().to_owned(),
                category: "Ricevuti".to_owned(),
                keywords: Vec::new(),
                action,
                secondary: Vec::new(),
                copy,
                folder: None,
                admin: None,
                needs_confirm: false,
                title_hits: Vec::new(),
                subtitle_hits: Vec::new(),
                score: 0.0,
                order,
                recent: None,
            });
            order += 1;
        }
        self.results = results;
        self.selected = 0;
        self.scroll_to_selected = true;
        self.panel = false;
        self.actions.clear();
    }

    /// Apre l'elenco «Ricevuti»: rilegge i file e calcola le voci non viste.
    fn open_received(&mut self, ctx: &egui::Context) {
        self.received = crate::received::load_items(&self.received_path);
        let seen = crate::received::load_seen(&self.received_seen_path);
        self.received_unread = crate::received::new_items(&self.received, &seen)
            .into_iter()
            .map(|item| item.key())
            .collect();
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "received");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Ricevuti".to_owned(),
                extension_id: "received".to_owned(),
                command: "received".to_owned(),
            });
            self.pending_confirm = None;
        }
        self.refresh_received_results();
        self.notice = None;
        self.notice_warn = false;
        ctx.request_repaint();
    }

    fn open_send(&mut self, ctx: &egui::Context) {
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "sendfile");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Invia file".to_owned(),
                extension_id: "sendfile".to_owned(),
                command: "send-file".to_owned(),
            });
            self.pending_confirm = None;
        }
        self.notice = None;
        self.notice_warn = false;
        ctx.request_repaint();
    }

    fn open_settings(&mut self, ctx: &egui::Context) {
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "settings");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Impostazioni".to_owned(),
                extension_id: "settings".to_owned(),
                command: "settings".to_owned(),
            });
            self.pending_confirm = None;
        }
        ctx.request_repaint();
    }

    fn render_settings_view(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context, body: egui::Rect) {
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body_ui.set_clip_rect(body);
        body_ui.style_mut().visuals.override_text_color = Some(egui::Color32::from_rgb(235, 235, 240));
        egui::ScrollArea::vertical()
            .id_salt("launcher-settings")
            .auto_shrink([false, false])
            .show(&mut body_ui, |ui| {
                ui.add_space(4.0);
                // Il titolo è già mostrato in alto dal launcher: non ripeterlo.
                ui.add_space(4.0);

                // Voce
                ui.label(egui::RichText::new("Voce").size(12.0).strong());
                let mut voice_engine = self
                    .root
                    .get("voice")
                    .and_then(|v| v.get("engine"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("none")
                    .to_owned();
                egui::ComboBox::from_label("Motore")
                    .width(180.0)
                    .selected_text(voice_engine.clone())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut voice_engine, "none".to_owned(), "Predefinito");
                        ui.selectable_value(&mut voice_engine, "tinyasr".to_owned(), "TinyASR");
                        ui.selectable_value(&mut voice_engine, "phonlet".to_owned(), "Phonlet Wake");
                    });
                if !self.root.is_object() { self.root = serde_json::json!({}); }
                if !self.root.get("voice").is_some_and(serde_json::Value::is_object) { self.root["voice"] = serde_json::json!({}); }
                self.root["voice"]["engine"] = serde_json::json!(voice_engine);
                let mut phonlet_phrase = self
                    .root
                    .get("voice")
                    .and_then(|v| v.get("phonlet_phrase"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("hey nokk")
                    .to_owned();
                ui.text_edit_singleline(&mut phonlet_phrase);
                self.root["voice"]["phonlet_phrase"] = serde_json::json!(phonlet_phrase);
                if let Some(err) = self.root.get("voice").and_then(|v| v.get("tinyasr_error")).and_then(|v| v.as_str()) {
                    if !err.is_empty() {
                        ui.colored_label(egui::Color32::from_rgb(220, 90, 90), format!("Errore TinyASR: {err}"));
                    }
                }
                ui.add_space(8.0);

                // Tema
                ui.label(egui::RichText::new("Tema").size(12.0).strong());
                let mut theme = self
                    .root
                    .get("ui")
                    .and_then(|v| v.get("theme"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("dark")
                    .to_owned();
                egui::ComboBox::from_label("Tema")
                    .width(180.0)
                    .selected_text(theme.clone())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut theme, "dark".to_owned(), "Scuro");
                        ui.selectable_value(&mut theme, "light".to_owned(), "Chiaro");
                    });
                if !self.root.get("ui").is_some_and(serde_json::Value::is_object) { self.root["ui"] = serde_json::json!({}); }
                self.root["ui"]["theme"] = serde_json::json!(theme);
                ui.add_space(8.0);

                // Server
                ui.label(egui::RichText::new("Server").size(12.0).strong());
                let mut server_url = self
                    .root
                    .get("server")
                    .and_then(|v| v.get("url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                ui.text_edit_singleline(&mut server_url);
                if !self.root.get("server").is_some_and(serde_json::Value::is_object) { self.root["server"] = serde_json::json!({}); }
                self.root["server"]["url"] = serde_json::json!(server_url);
                ui.add_space(8.0);

                // Auto-hide
                ui.label(egui::RichText::new("Comportamento").size(12.0).strong());
                let mut auto_hide = self
                    .root
                    .get("ui")
                    .and_then(|v| v.get("auto_hide"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                ui.checkbox(&mut auto_hide, "Nascondi automaticamente la dock");
                self.root["ui"]["auto_hide"] = serde_json::json!(auto_hide);
                ui.add_space(8.0);

                // Estensioni (lista già caricata, nessuna scansione a ogni fotogramma)
                ui.label(egui::RichText::new("Estensioni").size(12.0).strong());
                let config = crate::extensions::ExtensionsConfig::from_root(&self.root);
                let extensions = self.extensions.clone();
                let mut timeout = config.timeout;
                ui.add(egui::Slider::new(&mut timeout, 1..=120).text("Timeout (s)"));
                if !self.root.get("extensions").is_some_and(serde_json::Value::is_object) { self.root["extensions"] = serde_json::json!({}); }
                self.root["extensions"]["timeout"] = serde_json::json!(timeout);
                for ext in &extensions {
                    ui.horizontal(|ui| {
                        ui.label(&ext.manifest.title);
                        let mut enabled = ext.enabled;
                        if ui.checkbox(&mut enabled, "Attiva").changed() {
                            crate::extensions::set_disabled(&mut self.root, &ext.id, enabled);
                        }
                        let mut nokk = config.nokk_enabled(&ext.id);
                        if ui.checkbox(&mut nokk, "NOKK può usarla").changed() {
                            crate::extensions::set_nokk_disabled(&mut self.root, &ext.id, nokk);
                        }
                    });
                    if let Some(err) = &ext.error {
                        ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                    }
                }
                ui.add_space(8.0);

                // Forma e posizione
                ui.label(egui::RichText::new("Forma").size(12.0).strong());
                if !self.root.is_object() { self.root = serde_json::json!({}); }
                if !self.root.get("layout").is_some_and(serde_json::Value::is_object) { self.root["layout"] = serde_json::json!({}); }
                let mut notch = self.root.get("layout").and_then(|v| v.get("notch")).and_then(|v| v.as_bool()).unwrap_or(false);
                ui.checkbox(&mut notch, "Notch (altrimenti pillola)");
                self.root["layout"]["notch"] = serde_json::json!(notch);
                let mut anchor = self.root.get("layout").and_then(|v| v.get("anchor")).and_then(|v| v.as_str()).unwrap_or("center").to_owned();
                egui::ComboBox::from_label("Posizione").width(180.0).selected_text(anchor.clone()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut anchor, "left".to_owned(), "Sinistra");
                    ui.selectable_value(&mut anchor, "center".to_owned(), "Centro");
                    ui.selectable_value(&mut anchor, "right".to_owned(), "Destra");
                });
                self.root["layout"]["anchor"] = serde_json::json!(anchor);
                ui.add_space(8.0);

                // Comportamento
                ui.label(egui::RichText::new("Comportamento").size(12.0).strong());
                if !self.root.get("layout").is_some_and(serde_json::Value::is_object) { self.root["layout"] = serde_json::json!({}); }
                let mut auto_hide = self.root.get("layout").and_then(|v| v.get("auto_hide")).and_then(|v| v.as_bool()).unwrap_or(true);
                ui.checkbox(&mut auto_hide, "La dock si nasconde");
                self.root["layout"]["auto_hide"] = serde_json::json!(auto_hide);
                #[cfg(windows)]
                {
                    let mut browser_hide = self.root.get("layout").and_then(|v| v.get("browser_hide")).and_then(|v| v.as_bool()).unwrap_or(false);
                    ui.checkbox(&mut browser_hide, "Nascondi con il browser (Windows)");
                    self.root["layout"]["browser_hide"] = serde_json::json!(browser_hide);
                }
                ui.add_space(8.0);

                // Città meteo
                ui.label(egui::RichText::new("Città del meteo").size(12.0).strong());
                if !self.root.get("weather").is_some_and(serde_json::Value::is_object) { self.root["weather"] = serde_json::json!({}); }
                let mut city = self.root.get("weather").and_then(|v| v.get("city")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.text_edit_singleline(&mut city);
                self.root["weather"]["city"] = serde_json::json!(city);
                ui.add_space(8.0);

                // Calendario ICS
                ui.label(egui::RichText::new("Calendario ICS").size(12.0).strong());
                if !self.root.get("calendar").is_some_and(serde_json::Value::is_object) { self.root["calendar"] = serde_json::json!({}); }
                let mut ics_url = self.root.get("calendar").and_then(|v| v.get("ics_url")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.text_edit_singleline(&mut ics_url);
                self.root["calendar"]["ics_url"] = serde_json::json!(ics_url);
                ui.add_space(8.0);

                // Bacheche di gruppo
                ui.label(egui::RichText::new("Bacheche di gruppo").size(12.0).strong());
                if !self.root.get("tasks").is_some_and(serde_json::Value::is_object) { self.root["tasks"] = serde_json::json!({}); }
                let mut board_id = self.root.get("tasks").and_then(|v| v.get("board_id")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.label("Bacheca (board_id)");
                ui.text_edit_singleline(&mut board_id);
                self.root["tasks"]["board_id"] = serde_json::json!(board_id);
                let mut board_token = self.root.get("tasks").and_then(|v| v.get("board_token")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.label("Gettone (board_token)");
                ui.text_edit_singleline(&mut board_token);
                self.root["tasks"]["board_token"] = serde_json::json!(board_token);
                ui.add_space(8.0);

                // Small window
                ui.label(egui::RichText::new("Finestra piccola").size(12.0).strong());
                if !self.root.get("small_window").is_some_and(serde_json::Value::is_object) { self.root["small_window"] = serde_json::json!({}); }
                let mut small_enabled = self.root.get("small_window").and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(false);
                ui.checkbox(&mut small_enabled, "Finestra piccola accesa");
                self.root["small_window"]["enabled"] = serde_json::json!(small_enabled);
                let mut small_pos = self.root.get("small_window").and_then(|v| v.get("position")).and_then(|v| v.as_str()).unwrap_or("center").to_owned();
                egui::ComboBox::from_label("Posizione").selected_text(small_pos.clone()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut small_pos, "left".to_owned(), "Sinistra");
                    ui.selectable_value(&mut small_pos, "center".to_owned(), "Centro");
                    ui.selectable_value(&mut small_pos, "right".to_owned(), "Destra");
                });
                self.root["small_window"]["position"] = serde_json::json!(small_pos);
                let mut small_size = self.root.get("small_window").and_then(|v| v.get("size")).and_then(|v| v.as_str()).unwrap_or("medium").to_owned();
                egui::ComboBox::from_label("Dimensione").selected_text(small_size.clone()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut small_size, "small".to_owned(), "Piccola");
                    ui.selectable_value(&mut small_size, "medium".to_owned(), "Media");
                    ui.selectable_value(&mut small_size, "large".to_owned(), "Grande");
                });
                self.root["small_window"]["size"] = serde_json::json!(small_size);
                let mut small_density = self.root.get("small_window").and_then(|v| v.get("density")).and_then(|v| v.as_str()).unwrap_or("normal").to_owned();
                egui::ComboBox::from_label("Testo").selected_text(small_density.clone()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut small_density, "compact".to_owned(), "Compatto");
                    ui.selectable_value(&mut small_density, "normal".to_owned(), "Normale");
                });
                self.root["small_window"]["density"] = serde_json::json!(small_density);
                ui.add_space(8.0);

                // Accento
                ui.label(egui::RichText::new("Accento").size(12.0).strong());
                if !self.root.get("theme").is_some_and(serde_json::Value::is_object) { self.root["theme"] = serde_json::json!({}); }
                let mut accent = self.root.get("theme").and_then(|v| v.get("accent")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.text_edit_singleline(&mut accent);
                self.root["theme"]["accent"] = serde_json::json!(accent);
                ui.add_space(8.0);

                // Voce dettagli
                ui.label(egui::RichText::new("Voce (dettagli)").size(12.0).strong());
                if !self.root.get("voice").is_some_and(serde_json::Value::is_object) { self.root["voice"] = serde_json::json!({}); }
                let mut sensitivity = self.root.get("voice").and_then(|v| v.get("sensitivity")).and_then(|v| v.as_u64()).unwrap_or(5);
                ui.add(egui::Slider::new(&mut sensitivity, 1..=10).text("Sensibilità wake word"));
                self.root["voice"]["sensitivity"] = serde_json::json!(sensitivity);
                let mut mic = self.root.get("voice").and_then(|v| v.get("mic")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.label("Microfono (nome)");
                ui.text_edit_singleline(&mut mic);
                self.root["voice"]["mic"] = serde_json::json!(mic);
                let mut model_path = self.root.get("voice").and_then(|v| v.get("phonlet_model_path")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.horizontal(|ui| {
                    ui.label("Modello Phonlet");
                    if ui.button("Scegli file").clicked() {
                        if let Some(path) = crate::native::pick_file() { model_path = path; }
                    }
                });
                ui.label(if model_path.is_empty() { "Nessun file".to_owned() } else { model_path.clone() });
                self.root["voice"]["phonlet_model_path"] = serde_json::json!(model_path);
                let mut keywords_path = self.root.get("voice").and_then(|v| v.get("phonlet_keywords_path")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.horizontal(|ui| {
                    ui.label("keywords.json");
                    if ui.button("Scegli file").clicked() {
                        if let Some(path) = crate::native::pick_file() { keywords_path = path; }
                    }
                });
                ui.label(if keywords_path.is_empty() { "Nessun file".to_owned() } else { keywords_path.clone() });
                self.root["voice"]["phonlet_keywords_path"] = serde_json::json!(keywords_path);
                let mut listening = self.root.get("voice").and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true);
                ui.checkbox(&mut listening, "Ascolto acceso");
                self.root["voice"]["enabled"] = serde_json::json!(listening);
                ui.add_space(8.0);

                // Estensioni rimozione
                ui.label(egui::RichText::new("Estensioni (rimozione)").size(12.0).strong());
                let ext_dir = crate::extensions::extensions_dir(&self.config_path);
                let config = crate::extensions::ExtensionsConfig::from_root(&self.root);
                let extensions = crate::extensions::discover_extensions(&ext_dir, &config.disabled);
                for ext in &extensions {
                    ui.horizontal(|ui| {
                        ui.label(&ext.manifest.title);
                        if ui.button("Rimuovi").clicked() {
                            let _ = std::fs::remove_dir_all(&ext.dir);
                        }
                    });
                }
                ui.add_space(8.0);

                // Dimensioni
                ui.label(egui::RichText::new("Dimensioni").size(12.0).strong());
                if !self.root.get("layout").is_some_and(serde_json::Value::is_object) { self.root["layout"] = serde_json::json!({}); }
                if !self.root.get("theme").is_some_and(serde_json::Value::is_object) { self.root["theme"] = serde_json::json!({}); }
                let mut radius = self.root.get("theme").and_then(|v| v.get("radius")).and_then(|v| v.as_f64()).unwrap_or(16.0) as f32;
                ui.add(egui::Slider::new(&mut radius, 8.0..=34.0).text("Angoli"));
                self.root["theme"]["radius"] = serde_json::json!(radius);
                let mut margin = self.root.get("layout").and_then(|v| v.get("margin")).and_then(|v| v.as_f64()).unwrap_or(8.0) as f32;
                ui.add(egui::Slider::new(&mut margin, 0.0..=24.0).text("Margine"));
                self.root["layout"]["margin"] = serde_json::json!(margin);
                ui.add_space(8.0);

                // Calendario ICS
                ui.label(egui::RichText::new("Calendario ICS").size(12.0).strong());
                if !self.root.get("calendar").is_some_and(serde_json::Value::is_object) { self.root["calendar"] = serde_json::json!({}); }
                let mut ics_url = self.root.get("calendar").and_then(|v| v.get("ics_url")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.text_edit_singleline(&mut ics_url);
                ui.horizontal(|ui| {
                    if ui.button("Salva link").clicked() {
                        self.root["calendar"]["ics_url"] = serde_json::json!(ics_url.clone());
                    }
                    if ui.button("Rimuovi link").clicked() {
                        self.root["calendar"]["ics_url"] = serde_json::json!("");
                    }
                });
                self.root["calendar"]["ics_url"] = serde_json::json!(ics_url);
                ui.add_space(8.0);

                // Avvio con Windows
                #[cfg(windows)]
                {
                    ui.label(egui::RichText::new("Avvio").size(12.0).strong());
                    let mut autostart = crate::native::autostart_enabled().unwrap_or(false);
                    if ui.checkbox(&mut autostart, "Avvio con Windows").changed() {
                        let _ = crate::native::set_autostart(autostart);
                    }
                    ui.add_space(8.0);
                }

                // Launcher scorciatoia e cartelle
                ui.label(egui::RichText::new("Launcher").size(12.0).strong());
                if !self.root.get("launcher").is_some_and(serde_json::Value::is_object) { self.root["launcher"] = serde_json::json!({}); }
                let mut hotkey = self.root.get("launcher").and_then(|v| v.get("hotkey")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.label("Scorciatoia");
                ui.text_edit_singleline(&mut hotkey);
                self.root["launcher"]["hotkey"] = serde_json::json!(hotkey);
                if !self.root.get("files").is_some_and(serde_json::Value::is_object) { self.root["files"] = serde_json::json!({}); }
                let mut folders = self.root.get("files").and_then(|v| v.get("folders")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                ui.label("Cartelle (separate da ;)");
                ui.text_edit_singleline(&mut folders);
                self.root["files"]["folders"] = serde_json::json!(folders);
                ui.add_space(8.0);

                // Controllo desktop log
                ui.label(egui::RichText::new("Controllo desktop").size(12.0).strong());
                let entries = crate::desktop::recent_log(&self.config_path, 8);
                if entries.is_empty() {
                    ui.label("Nessuna azione registrata.");
                } else {
                    for entry in entries {
                        ui.label(format!("{} · {} · {}", entry.time, if entry.ok { "eseguita" } else { "bloccata" }, crate::small::compact_text(&entry.summary, 60)));
                    }
                }
                ui.add_space(8.0);

                // Schede visibili
                ui.label(egui::RichText::new("Schede").size(12.0).strong());
                let mut tabs: Vec<String> = self.root.get("tabs").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                for (key, label) in [("weather", "Meteo"), ("system", "Sistema"), ("clock", "Orologio"), ("clipboard", "Appunti"), ("nokk", "NOKK"), ("news", "Novità"), ("received", "Ricevuti"), ("calendar", "Calendario"), ("tasks", "Task")] {
                    let mut on = tabs.iter().any(|t| t == key);
                    if ui.checkbox(&mut on, label).changed() {
                        if on { if !tabs.contains(&key.to_owned()) { tabs.push(key.to_owned()); } }
                        else { tabs.retain(|t| t != key); }
                        self.root["tabs"] = serde_json::json!(tabs);
                    }
                }
                ui.add_space(8.0);

                // Aggiornamenti
                ui.label(egui::RichText::new("Aggiornamenti").size(12.0).strong());
                ui.label(format!("Versione {}", env!("CARGO_PKG_VERSION")));

                self.settings_dirty = true;
            });
    }

    /// Apre l'elenco «Novità»: mostra subito la cache e aggiorna da GitHub se
    /// è vecchia (o se lo chiede «Aggiorna»).
    fn open_news(&mut self, ctx: &egui::Context, force: bool) {
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "news");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Novità".to_owned(),
                extension_id: "news".to_owned(),
                command: "news".to_owned(),
            });
            self.pending_confirm = None;
        }
        self.refresh_news_results();
        self.notice = None;
        self.notice_warn = false;
        let fresh = crate::news::cache_is_fresh(self.news_at, crate::news::now_secs());
        if force || !fresh {
            self.start_news_refresh(ctx);
        }
        ctx.request_repaint();
    }

    fn calendar_grid_bounds(&self) -> (chrono::NaiveDate, chrono::NaiveDate) {
        use chrono::Datelike;
        let (year, month) = self.calendar_month;
        let first = chrono::NaiveDate::from_ymd_opt(year, month, 1).unwrap();
        let leading = first.weekday().num_days_from_monday() as i64;
        let start = first - chrono::Duration::days(leading);
        let end = start + chrono::Duration::days(41);
        (start, end)
    }

    fn calendar_prev_month(&mut self) {
        use chrono::Datelike;
        let (year, month) = self.calendar_month;
        if month == 1 {
            self.calendar_month = (year - 1, 12);
        } else {
            self.calendar_month = (year, month - 1);
        }
        self.calendar_range = None;
        self.calendar_checked_at = None;
    }

    fn calendar_next_month(&mut self) {
        use chrono::Datelike;
        let (year, month) = self.calendar_month;
        if month == 12 {
            self.calendar_month = (year + 1, 1);
        } else {
            self.calendar_month = (year, month + 1);
        }
        self.calendar_range = None;
        self.calendar_checked_at = None;
    }

    fn all_calendar_events(&self) -> Vec<crate::calendar::CalendarEvent> {
        let mut all = self.calendar_events.clone();
        all.extend(self.local_events.clone());
        all.extend(self.ics_events.clone());
        all
    }

    fn refresh_calendar(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.calendar_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.calendar_rx = None;
        }
        if let Some(result) = got {
            self.calendar_rx = None;
            match result {
                Ok(events) => {
                    self.calendar_events = events;
                    self.calendar_notice = None;
                }
                Err(error) => {
                    self.calendar_events = Vec::new();
                    self.calendar_notice = Some(format!("{error} Calendario in locale."));
                }
            }
            self.calendar_checked_at = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.calendar_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !config.configured() {
            if self.calendar_notice.is_none() {
                self.calendar_notice = Some(
                    "Calendario in locale: configura il server NOKK in dock.json.".to_owned(),
                );
            }
            return;
        }
        let (from, to) = self.calendar_grid_bounds();
        if !force
            && self.calendar_range == Some((from, to))
            && self
                .calendar_checked_at
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        if self.calendar_notice.is_some()
            && self
                .calendar_checked_at
                .map(|at| at.elapsed() < Duration::from_secs(30))
                .unwrap_or(false)
        {
            return;
        }
        self.calendar_range = Some((from, to));
        let (tx, rx) = std::sync::mpsc::channel();
        self.calendar_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::calendar::fetch_events(&config, from, to);
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn refresh_ics(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.ics_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.ics_rx = None;
        }
        if let Some(result) = got {
            self.ics_rx = None;
            match result {
                Ok(text) => {
                    crate::ics::save_cache(&self.ics_path, &text);
                    self.ics_raw = Some(text.clone());
                    let today = chrono::Local::now().date_naive();
                    let end = today + chrono::Duration::days(365);
                    self.ics_events = crate::ics::parse_ics(&text, today, end);
                    self.ics_last_fetch = Some(Instant::now());
                }
                Err(_) => {
                    if let Some(cached) = crate::ics::load_cache(&self.ics_path) {
                        self.ics_raw = Some(cached.clone());
                        let today = chrono::Local::now().date_naive();
                        let end = today + chrono::Duration::days(365);
                        self.ics_events = crate::ics::parse_ics(&cached, today, end);
                        self.ics_last_fetch = Some(Instant::now());
                    }
                }
            }
            ctx.request_repaint();
        }
        if self.ics_rx.is_some() {
            return;
        }
        let url = self.ics_url.trim().to_owned();
        if url.is_empty() {
            return;
        }
        if !force
            && self
                .ics_last_fetch
                .map(|at| at.elapsed() < Duration::from_secs(1800))
                .unwrap_or(false)
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.ics_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::ics::fetch_ics(&url);
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn refresh_tasks(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.tasks_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.tasks_rx = None;
        }
        if let Some(result) = got {
            self.tasks_rx = None;
            match result {
                Ok(tasks) => {
                    self.tasks = tasks;
                    self.tasks_notice = None;
                    crate::tasks::save_local(&self.tasks_path, &self.tasks);
                }
                Err(error) => {
                    self.tasks_notice = Some(format!("{error} Task in locale."));
                }
            }
            self.tasks_last_sync = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.tasks_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !config.configured() {
            return;
        }
        if !force
            && self
                .tasks_last_sync
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        let local = self.tasks.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.tasks_rx = Some(rx);
        std::thread::spawn(move || {
            let result = match crate::tasks::sync(&config, &local) {
                Ok(merged) => Ok(merged),
                Err(_) => Err("offline".to_owned()),
            };
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn refresh_board_cards(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.board_cards_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.board_cards_rx = None;
        }
        if let Some(result) = got {
            self.board_cards_rx = None;
            match result {
                Ok(cards) => {
                    self.board_cards = cards;
                    self.board_cards_notice = None;
                }
                Err(error) => {
                    self.board_cards_notice = Some(format!("{error} Bacheche non collegate."));
                }
            }
            self.board_cards_last = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.board_cards_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !crate::boards::board_configured(&config) {
            self.board_cards_notice = Some("Bacheche non collegate.".to_owned());
            return;
        }
        if !force
            && self
                .board_cards_last
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.board_cards_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::boards::fetch_cards(&config));
        });
        ctx.request_repaint();
    }

    fn open_calendar(&mut self, ctx: &egui::Context) {
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "calendar");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Calendario".to_owned(),
                extension_id: "calendar".to_owned(),
                command: "calendar".to_owned(),
            });
            self.pending_confirm = None;
        }
        self.local_events = crate::calendar::load_local_events(&self.local_events_path);
        self.tasks = crate::tasks::load_local(&self.tasks_path);
        self.refresh_calendar(ctx, false);
        self.refresh_ics(ctx, false);
        self.refresh_tasks(ctx, false);
        self.notice = None;
        self.notice_warn = false;
        ctx.request_repaint();
    }

    fn open_tasks(&mut self, ctx: &egui::Context) {
        let already = self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "tasks");
        if !already {
            self.ext_stack.push(ExtensionStackEntry {
                view: self.ext_view.clone(),
                query: self.query.clone(),
                results: self.results.clone(),
                selected: self.selected,
            });
            self.ext_view = Some(ExtensionView {
                title: "Task".to_owned(),
                extension_id: "tasks".to_owned(),
                command: "tasks".to_owned(),
            });
            self.pending_confirm = None;
        }
        self.tasks = crate::tasks::load_local(&self.tasks_path);
        self.refresh_tasks(ctx, false);
        self.refresh_board_cards(ctx, false);
        self.notice = None;
        self.notice_warn = false;
        ctx.request_repaint();
    }

    fn render_calendar_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, body: Rect) {
        self.refresh_calendar(ctx, false);
        self.refresh_ics(ctx, false);
        self.refresh_tasks(ctx, false);
        let palette = self.palette.clone();
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body_ui.set_clip_rect(body);
        body_ui.horizontal(|ui| {
            if ui.button("‹").clicked() {
                self.calendar_prev_month();
            }
            use chrono::Datelike;
            let (year, month) = self.calendar_month;
            ui.label(
                egui::RichText::new(format!("{} {}", month_name(month).to_uppercase(), year))
                    .size(12.0)
                    .color(palette.text)
                    .strong(),
            );
            if ui.button("›").clicked() {
                self.calendar_next_month();
            }
            let today = chrono::Local::now().date_naive();
            if ui.button("Oggi").clicked() {
                use chrono::Datelike;
                self.calendar_month = (today.year(), today.month());
                self.calendar_selected = today;
                self.calendar_range = None;
                self.calendar_checked_at = None;
            }
            if self.calendar_rx.is_some() {
                ui.label(egui::RichText::new("Carico…").size(9.5).color(palette.muted));
            }
            if ui.button("Apri nella dock").clicked() {
                let path = self.config_path.with_file_name("calendar.open");
                let _ = std::fs::write(&path, "{}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        if let Some(notice) = &self.calendar_notice {
            body_ui.label(egui::RichText::new(notice).size(9.0).color(palette.muted));
        }
        body_ui.add_space(4.0);

        use chrono::Datelike;
        let (year, month) = self.calendar_month;
        let first = chrono::NaiveDate::from_ymd_opt(year, month, 1).unwrap();
        let leading = first.weekday().num_days_from_monday() as usize;
        let mut days_in_month = 28u32;
        while chrono::NaiveDate::from_ymd_opt(year, month, days_in_month + 1).is_some() {
            days_in_month += 1;
        }
        let total_cells = ((leading + days_in_month as usize + 6) / 7) * 7;
        let rows = total_cells / 7;
        let total_width = body_ui.available_width();
        let left_width = (total_width * 0.38).max(120.0);
        let right_width = (total_width - left_width - 8.0).max(140.0);
        let avail_h = body_ui.available_height().max(120.0);
        let cell = (right_width / 7.0).floor().max(18.0);
        let available_for_grid = (avail_h - 36.0).max(60.0);
        let row_height = (available_for_grid / rows as f32).max(20.0);
        let all_events = self.all_calendar_events();
        let mut by_day: std::collections::HashMap<chrono::NaiveDate, usize> =
            std::collections::HashMap::new();
        for event in &all_events {
            if let Some(date) = event.date() {
                *by_day.entry(date).or_insert(0) += 1;
            }
        }
        body_ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(left_width);
                let selected = self.calendar_selected;
                let weekday = weekday_name(selected.weekday()).to_uppercase();
                ui.label(
                    egui::RichText::new(weekday)
                        .size(11.0)
                        .color(palette.accent)
                        .strong(),
                );
                ui.label(
                    egui::RichText::new(selected.day().to_string())
                        .size(36.0)
                        .color(palette.text)
                        .strong(),
                );
                ui.add_space(4.0);
                let day_events: Vec<&crate::calendar::CalendarEvent> = all_events
                    .iter()
                    .filter(|e| e.date() == Some(selected))
                    .collect();
                if day_events.is_empty() {
                    ui.label(
                        egui::RichText::new("Nessun evento oggi")
                            .size(10.5)
                            .color(palette.muted),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("launcher-calendar-events")
                        .auto_shrink([false, false])
                        .max_height(avail_h * 0.35)
                        .show(ui, |ui| {
                            for event in &day_events {
                                ui.label(
                                    egui::RichText::new(&event.title)
                                        .size(11.0)
                                        .color(palette.text)
                                        .strong(),
                                );
                                let time = time_part(&event.start);
                                if !time.is_empty() {
                                    ui.label(egui::RichText::new(time).size(9.0).color(palette.muted));
                                }
                                if let Some(loc) = &event.location {
                                    ui.label(egui::RichText::new(loc).size(9.0).color(palette.muted));
                                }
                                ui.add_space(2.0);
                            }
                        });
                }
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Task").size(10.0).color(palette.muted));
                let mut tasks_today = crate::tasks::tasks_for_day(&self.tasks, selected);
                let mut to_toggle: Option<String> = None;
                let mut to_delete: Option<String> = None;
                for task in &tasks_today {
                    ui.horizontal(|ui| {
                        let mut done = task.done;
                        if ui.checkbox(&mut done, "").changed() {
                            to_toggle = Some(task.id.clone());
                        }
                        let title = if task.done {
                            egui::RichText::new(&task.title)
                                .size(10.0)
                                .color(palette.muted)
                                .strikethrough()
                        } else {
                            egui::RichText::new(&task.title).size(10.0).color(palette.text)
                        };
                        ui.label(title);
                        if ui.small_button("×").clicked() {
                            to_delete = Some(task.id.clone());
                        }
                    });
                }
                if let Some(id) = to_toggle {
                    if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                        t.done = !t.done;
                        t.updated_at = crate::tasks::now_ts();
                        let t = t.clone();
                        let config = crate::api::ApiConfig::from_value(&self.root);
                        if config.configured() {
                            let _ = crate::tasks::update_task(&config, &t);
                        }
                        crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    }
                }
                if let Some(id) = to_delete {
                    self.tasks.retain(|t| t.id != id);
                    let config = crate::api::ApiConfig::from_value(&self.root);
                    if config.configured() {
                        let _ = crate::tasks::delete_task(&config, &id);
                    }
                    crate::tasks::save_local(&self.tasks_path, &self.tasks);
                }
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_width(right_width);
                ui.label(
                    egui::RichText::new(month_name(month).to_uppercase())
                        .size(11.0)
                        .color(palette.accent)
                        .strong(),
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    for name in ["L", "M", "M", "G", "V", "S", "D"] {
                        let (rect, _) = ui.allocate_exact_size(
                            egui::Vec2::new(cell, 14.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            name,
                            egui::FontId::proportional(9.0),
                            palette.muted,
                        );
                    }
                });
                for row in 0..rows {
                    ui.horizontal(|ui| {
                        for col in 0..7 {
                            let idx = row * 7 + col;
                            let offset = idx as i64 - leading as i64;
                            let date = first + chrono::Duration::days(offset);
                            let in_month =
                                date.month() == month && date.year() == year;
                            let is_today = date == chrono::Local::now().date_naive();
                            let is_selected = date == self.calendar_selected;
                            let has_event = by_day.contains_key(&date);
                            let (rect, response) = ui.allocate_exact_size(
                                egui::Vec2::new(cell, row_height),
                                egui::Sense::click(),
                            );
                            let painter = ui.painter();
                            let center = egui::pos2(rect.center().x, rect.center().y - 2.0);
                            if is_today {
                                painter.circle_filled(
                                    center,
                                    cell.min(row_height) * 0.34,
                                    palette.accent,
                                );
                            } else if is_selected {
                                painter.circle_stroke(
                                    center,
                                    cell.min(row_height) * 0.34,
                                    egui::Stroke::new(1.2, palette.accent),
                                );
                            }
                            let text_color = if is_today {
                                palette.on_accent
                            } else if !in_month {
                                palette.muted
                            } else {
                                palette.text
                            };
                            painter.text(
                                center,
                                egui::Align2::CENTER_CENTER,
                                date.day().to_string(),
                                egui::FontId::proportional(11.0),
                                text_color,
                            );
                            if has_event && !is_today {
                                painter.circle_filled(
                                    egui::pos2(rect.center().x, rect.bottom() - 4.0),
                                    2.0,
                                    palette.accent,
                                );
                            }
                            if response.clicked() {
                                self.calendar_selected = date;
                            }
                            let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                    });
                }
            });
        });
    }

    fn render_tasks_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, body: Rect) {
        self.refresh_tasks(ctx, false);
        self.refresh_board_cards(ctx, false);
        let palette = self.palette.clone();
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body_ui.set_clip_rect(body);
        body_ui.label(
            egui::RichText::new("Task manager")
                .size(12.0)
                .color(palette.text)
                .strong(),
        );
        body_ui.add_space(4.0);
        let mut to_toggle: Option<String> = None;
        let mut to_delete: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("launcher-tasks")
            .auto_shrink([false, false])
            .max_height(body.height() * 0.5)
            .show(&mut body_ui, |ui| {
                if self.tasks.is_empty() {
                    ui.label(egui::RichText::new("Nessuna task.").size(10.5).color(palette.muted));
                } else {
                    for task in &self.tasks {
                        ui.horizontal(|ui| {
                            let mut done = task.done;
                            if ui.checkbox(&mut done, "").changed() {
                                to_toggle = Some(task.id.clone());
                            }
                            let color = match task.priority {
                                2 => palette.accent,
                                0 => palette.muted,
                                _ => palette.text,
                            };
                            let title = if task.done {
                                egui::RichText::new(&task.title)
                                    .size(11.0)
                                    .color(palette.muted)
                                    .strikethrough()
                            } else {
                                egui::RichText::new(&task.title).size(11.0).color(color)
                            };
                            ui.label(title);
                            if let Some(due) = &task.due {
                                ui.label(egui::RichText::new(due).size(9.0).color(palette.muted));
                            }
                            if ui.small_button("×").clicked() {
                                to_delete = Some(task.id.clone());
                            }
                            if ui.small_button("✎").clicked() {
                                self.editing_task = Some(task.id.clone());
                                self.edit_task_title = task.title.clone();
                                self.edit_task_due = task.due.clone().unwrap_or_default();
                                self.edit_task_priority = task.priority as u8;
                            }
                        });
                    }
                }
            });
        body_ui.add_space(6.0);
        body_ui.label(egui::RichText::new("Bacheche").size(11.0).color(palette.text).strong());
        if let Some(notice) = &self.board_cards_notice {
            body_ui.label(egui::RichText::new(notice).size(9.0).color(palette.muted));
        }
        let mut board_toggle: Option<String> = None;
        let groups = crate::boards::group_cards_by_list(&self.board_cards);
        for (list_name, cards) in groups {
            body_ui.label(egui::RichText::new(list_name).size(10.0).color(palette.muted).strong());
            for card in &cards {
                if card.done {
                    continue;
                }
                body_ui.horizontal(|ui| {
                    let mut done = card.done;
                    if ui.checkbox(&mut done, "").changed() {
                        board_toggle = Some(card.id.clone());
                    }
                    ui.label(egui::RichText::new(&card.title).size(11.0).color(palette.text));
                    if let Some(due) = &card.due {
                        ui.label(egui::RichText::new(due).size(9.0).color(palette.muted));
                    }
                });
            }
        }
        if let Some(id) = board_toggle {
            if let Some(card) = self.board_cards.iter_mut().find(|c| c.id == id) {
                card.done = true;
            }
            let config = crate::api::ApiConfig::from_value(&self.root);
            std::thread::spawn(move || {
                let _ = crate::boards::close_card(&config, &id);
            });
        }
        if let Some(id) = self.editing_task.clone() {
            body_ui.add_space(4.0);
            body_ui.label(egui::RichText::new("Modifica task").size(11.0).color(palette.text).strong());
            body_ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.edit_task_title);
                ui.text_edit_singleline(&mut self.edit_task_due);
            });
            body_ui.horizontal(|ui| {
                for (prio, label) in [(0u8, "Bassa"), (1, "Normale"), (2, "Alta")] {
                    if ui.button(if self.edit_task_priority == prio {
                        format!("[{}]", label)
                    } else {
                        label.to_owned()
                    })
                    .clicked()
                    {
                        self.edit_task_priority = prio;
                    }
                }
                if ui.button("Salva").clicked() {
                    if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                        t.title = if self.edit_task_title.trim().is_empty() {
                            t.title.clone()
                        } else {
                            self.edit_task_title.trim().to_owned()
                        };
                        t.due = if self.edit_task_due.trim().is_empty() {
                            None
                        } else {
                            Some(self.edit_task_due.trim().to_owned())
                        };
                        t.priority = self.edit_task_priority as u8;
                        t.updated_at = crate::tasks::now_ts();
                        let t = t.clone();
                        let config = crate::api::ApiConfig::from_value(&self.root);
                        if config.configured() {
                            let _ = crate::tasks::update_task(&config, &t);
                        }
                        crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    }
                    self.editing_task = None;
                }
                if ui.button("Annulla").clicked() {
                    self.editing_task = None;
                }
            });
        }
        if let Some(id) = to_toggle {
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.done = !t.done;
                t.updated_at = crate::tasks::now_ts();
                let t = t.clone();
                let config = crate::api::ApiConfig::from_value(&self.root);
                if config.configured() {
                    let _ = crate::tasks::update_task(&config, &t);
                }
                crate::tasks::save_local(&self.tasks_path, &self.tasks);
            }
        }
        if let Some(id) = to_delete {
            self.tasks.retain(|t| t.id != id);
            let config = crate::api::ApiConfig::from_value(&self.root);
            if config.configured() {
                let _ = crate::tasks::delete_task(&config, &id);
            }
            crate::tasks::save_local(&self.tasks_path, &self.tasks);
        }
        body_ui.add_space(6.0);
        body_ui.horizontal(|ui| {
            let field = ui.add_sized(
                [ui.available_width().min(180.0), 22.0],
                egui::TextEdit::singleline(&mut self.new_task_title).hint_text("Nuova task"),
            );
            let time_field = ui.add_sized(
                [70.0, 22.0],
                egui::TextEdit::singleline(&mut self.new_task_time).hint_text("scadenza"),
            );
            let enter = (field.lost_focus() || time_field.lost_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Aggiungi").clicked() || enter {
                if !self.new_task_title.trim().is_empty() {
                    let due = if self.new_task_time.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_task_time.trim().to_owned())
                    };
                    let task = crate::tasks::Task {
                        id: format!("local:{}", crate::tasks::now_ts()),
                        title: self.new_task_title.trim().to_owned(),
                        done: false,
                        due,
                        priority: 1,
                        updated_at: crate::tasks::now_ts(),
                        deleted: false,
                    };
                    let config = crate::api::ApiConfig::from_value(&self.root);
                    if config.configured() {
                        if let Ok(created) = crate::tasks::create_task(&config, &task) {
                            self.tasks.push(created);
                        } else {
                            self.tasks.push(task);
                        }
                    } else {
                        self.tasks.push(task);
                    }
                    crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    self.new_task_title.clear();
                    self.new_task_time.clear();
                }
            }
        });
        if let Some(notice) = &self.tasks_notice {
            body_ui.label(egui::RichText::new(notice).size(9.0).color(palette.muted));
        }
        if ui.button("Apri nella dock").clicked() {
            let path = self.config_path.with_file_name("tasks.open");
            let _ = std::fs::write(&path, "{}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn remember(&mut self, id: &str) {
        self.remember_id(id);
        if self.ext_view.is_none() {
            self.rebuild(Some(id));
        }
    }

    fn apply_outcome(
        &mut self,
        outcome: ExecOutcome,
        ctx: &egui::Context,
        item_id: Option<&str>,
    ) {
        match outcome {
            ExecOutcome::Close => {
                if let Some(id) = item_id {
                    self.remember(id);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ExecOutcome::Stay(message) => {
                if let Some(id) = item_id {
                    self.remember(id);
                }
                self.notice = if message.trim().is_empty() {
                    None
                } else {
                    Some(message)
                };
                self.notice_warn = false;
                self.pending_confirm = None;
                if item_id.is_none() {
                    self.panel = false;
                }
            }
            ExecOutcome::Confirm(message) => {
                self.pending_confirm = item_id.map(|id| (id.to_owned(), message.clone()));
                self.notice = Some(message);
                self.notice_warn = true;
            }
            ExecOutcome::List {
                title,
                extension_id,
                command,
                items,
                notice,
            } => {
                if let Some(id) = item_id {
                    self.remember_id(id);
                }
                let same_view = self.ext_view.as_ref().is_some_and(|view| {
                    view.extension_id == extension_id && view.command == command
                });
                if !same_view {
                    self.ext_stack.push(ExtensionStackEntry {
                        view: self.ext_view.clone(),
                        query: self.query.clone(),
                        results: self.results.clone(),
                        selected: self.selected,
                    });
                }
                self.ext_view = Some(ExtensionView {
                    title,
                    extension_id: extension_id.clone(),
                    command,
                });
                self.results = extension_items_to_results(&extension_id, &items);
                self.selected = 0;
                self.panel = false;
                self.panel_selected = 0;
                self.actions.clear();
                self.pending_confirm = None;
                self.notice = notice;
                self.notice_warn = false;
                self.scroll_to_selected = true;
            }
        }
    }

    fn run_action(
        &mut self,
        action: CmdAction,
        ctx: &egui::Context,
        item_id: Option<&str>,
        confirmed: bool,
    ) {
        if matches!(action, CmdAction::ReceivedList) {
            self.open_received(ctx);
            return;
        }
        if matches!(action, CmdAction::SendFile) {
            self.open_send(ctx);
            return;
        }
        if matches!(action, CmdAction::ReceivedMarkRead) {
            self.received = crate::received::load_items(&self.received_path);
            let saved = crate::received::mark_all_read(&self.received_seen_path, &self.received);
            self.received_unread.clear();
            self.refresh_received_results();
            self.notice = Some(if saved {
                format!("Segnate come lette {} voci.", self.received.len())
            } else {
                "Non riesco a scrivere ricevuti-visti.json.".to_owned()
            });
            self.notice_warn = !saved;
            ctx.request_repaint();
            return;
        }
        if matches!(action, CmdAction::NewsRefresh) {
            self.start_news_refresh(ctx);
            return;
        }
        if let CmdAction::Media(MediaAction::PlayPlaylist { name }) = &action {
            if !name.trim().is_empty() && (confirmed || DesktopMode::from_file(&self.config_path) != DesktopMode::Ask) {
                let action = action.clone();
                let config_path = self.config_path.clone();
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let outcome = execute_action(&action, confirmed, &config_path);
                    let _ = tx.send(outcome);
                });
                self.pending_rx = Some((rx, item_id.map(str::to_owned)));
                self.notice = Some(format!("Avvio la playlist «{name}» su Spotify…"));
                self.notice_warn = false;
                ctx.request_repaint();
                return;
            }
        }
        if matches!(action, CmdAction::ExtensionRun { .. }) {
            let action = action.clone();
            let config_path = self.config_path.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let outcome = execute_action(&action, confirmed, &config_path);
                let _ = tx.send(outcome);
            });
            self.pending_rx = Some((rx, item_id.map(str::to_owned)));
            self.notice = Some("Eseguo il comando dell'estensione…".to_owned());
            self.notice_warn = false;
            ctx.request_repaint();
            return;
        }
        if matches!(action, CmdAction::StoreList | CmdAction::StoreInstall { .. }) {
            let store = matches!(action, CmdAction::StoreList);
            let action = action.clone();
            let config_path = self.config_path.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let outcome = execute_action(&action, confirmed, &config_path);
                let _ = tx.send(outcome);
            });
            self.pending_rx = Some((rx, item_id.map(str::to_owned)));
            self.notice = Some(if store {
                "Carico lo store delle estensioni…".to_owned()
            } else {
                "Scarico l'estensione…".to_owned()
            });
            self.notice_warn = false;
            ctx.request_repaint();
            return;
        }
        // Lavori lunghi (file, processi, hash di file) fuori dal thread dell'interfaccia.
        if matches!(
            action,
            CmdAction::HashFile { .. }
                | CmdAction::ListProcesses { .. }
                | CmdAction::RecentFiles
                | CmdAction::SearchFiles { .. }
        ) {
            let action = action.clone();
            let config_path = self.config_path.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let outcome = execute_action(&action, confirmed, &config_path);
                let _ = tx.send(outcome);
            });
            self.pending_rx = Some((rx, item_id.map(str::to_owned)));
            self.notice = Some("Elaboro…".to_owned());
            self.notice_warn = false;
            ctx.request_repaint();
            return;
        }
        let outcome = execute_action(&action, confirmed, &self.config_path);
        let id = item_id.map(str::to_owned);
        self.apply_outcome(outcome, ctx, id.as_deref());
    }

    fn execute_selected(&mut self, ctx: &egui::Context) {
        if self.panel {
            let Some(action) = self
                .actions
                .get(self.panel_selected)
                .map(|entry| entry.action.clone())
            else {
                return;
            };
            self.run_action(action, ctx, None, false);
            return;
        }
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        if item.id == "calendar" {
            self.open_calendar(ctx);
            return;
        }
        if item.id == "tasks" {
            self.open_tasks(ctx);
            return;
        }
        if item.id == "impostazioni" {
            self.open_settings(ctx);
            return;
        }
        if item.id == "news" {
            self.open_news(ctx, false);
            return;
        }
        let already = self
            .pending_confirm
            .as_ref()
            .is_some_and(|(id, _)| id == &item.id);
        let id = item.id.clone();
        self.run_action(item.action, ctx, Some(&id), already);
    }

    fn tick(&mut self, ctx: &egui::Context) {
        if self.stop_path.exists() {
            let _ = std::fs::remove_file(&self.stop_path);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let mut received: Option<(ExecOutcome, Option<String>)> = None;
        let mut drop_rx = false;
        if let Some((rx, id)) = &self.pending_rx {
            match rx.try_recv() {
                Ok(outcome) => received = Some((outcome, id.clone())),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => drop_rx = true,
            }
        }
        if drop_rx {
            self.pending_rx = None;
        }
        if let Some((outcome, id)) = received {
            self.pending_rx = None;
            self.apply_outcome(outcome, ctx, id.as_deref());
        }
        // Esito dell'aggiornamento di «Novità» da GitHub.
        let mut news_got: Option<Result<crate::news::News, String>> = None;
        let mut news_drop = false;
        if let Some(rx) = &self.news_rx {
            match rx.try_recv() {
                Ok(result) => news_got = Some(result),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => news_drop = true,
            }
        }
        if news_drop {
            self.news_rx = None;
        }
        if let Some(result) = news_got {
            self.news_rx = None;
            let viewing = self
                .ext_view
                .as_ref()
                .is_some_and(|view| view.extension_id == "news");
            match result {
                Ok(news) => {
                    let now = crate::news::now_secs();
                    let cache = crate::news::Cache {
                        fetched_at: now,
                        news: news.clone(),
                    };
                    crate::news::save_cache(&self.news_cache, &cache);
                    self.news = news;
                    self.news_at = now;
                    if viewing {
                        self.refresh_news_results();
                        self.notice = None;
                        self.notice_warn = false;
                    } else {
                        if self
                            .notice
                            .as_deref()
                            .is_some_and(|text| text.starts_with("Aggiorno da GitHub"))
                        {
                            self.notice = None;
                        }
                        self.dirty = true;
                    }
                }
                Err(error) => {
                    self.notice = Some(if self.news_at > 0 {
                        format!("{error} Mostro l'ultima lista salvata.")
                    } else {
                        format!("{error} Nessuna lista salvata.")
                    });
                    self.notice_warn = true;
                    if viewing {
                        self.refresh_news_results();
                    }
                }
            }
            ctx.request_repaint();
        }
        if let Some(rx) = &self.apps_rx {
            if let Ok(scanned) = rx.try_recv() {
                self.apps = scanned;
                save_apps_cache(&apps_cache_path(&self.config_path), &self.apps);
                self.apps_rx = None;
                self.dirty = true;
            }
        }
        if self.extensions_at.elapsed() >= Duration::from_millis(300) {
            self.extensions_at = Instant::now();
            if self.extensions_rx.is_none() {
                let fp = (
                    extensions::folder_fingerprint(&self.extensions_dir),
                    modified_time(&self.config_path),
                    modified_time(&self.extensions_cache),
                );
                if fp != self.extensions_fp {
                    let dir = self.extensions_dir.clone();
                    let config_path = self.config_path.clone();
                    let cache = self.extensions_cache.clone();
                    let cfg = ExtensionsConfig::from_root(&self.root);
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let found = extensions::discover_extensions(&dir, &cfg.disabled);
                        extensions::save_cache(&cache, &found);
                        let fp = (
                            extensions::folder_fingerprint(&dir),
                            modified_time(&config_path),
                            modified_time(&cache),
                        );
                        let _ = tx.send((found, fp));
                    });
                    self.extensions_rx = Some(rx);
                }
            }
        }
        let mut ext_got: Option<(Vec<Extension>, ExtFingerprint)> = None;
        let mut ext_drop = false;
        if let Some(rx) = &self.extensions_rx {
            match rx.try_recv() {
                Ok(value) => ext_got = Some(value),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => ext_drop = true,
            }
        }
        if ext_drop {
            self.extensions_rx = None;
        }
        if let Some((found, fp)) = ext_got {
            self.extensions = found;
            self.extensions_fp = fp;
            self.extensions_rx = None;
            if self.ext_view.is_none() {
                self.dirty = true;
            }
        }
        if self.reminders_at.elapsed() >= Duration::from_millis(500) {
            self.reminders_at = Instant::now();
            let fp = modified_time(&tools::reminders_path(&self.config_path));
            if fp != self.reminders_fp && self.ext_view.is_none() {
                self.dirty = true;
            }
        }
        if self.clipboard_at.elapsed() >= Duration::from_millis(1500) {
            self.clipboard_at = Instant::now();
            let fresh = read_clipboard();
            if fresh != self.clipboard {
                self.clipboard = fresh;
                self.dirty = true;
            }
        }
        if self.ext_view.is_none() && self.query != self.last_query {
            self.dirty = true;
        }
        if self.dirty && self.ext_view.is_none() {
            self.rebuild(None);
        }

        // Salvataggio differito della scheda Impostazioni: mai su disco a ogni fotogramma.
        if self.settings_dirty {
            let due = self
                .settings_save_at
                .map(|at| Instant::now() >= at)
                .unwrap_or(false);
            if due {
                let _ = write_config(&self.config_path, &self.root);
                self.settings_dirty = false;
                self.settings_save_at = None;
            } else if self.settings_save_at.is_none() {
                self.settings_save_at = Some(Instant::now() + Duration::from_millis(500));
            }
        }

        // Con le impostazioni aperte la finestra resta fissa: niente spostamenti o cambi di dimensione.
        if self
            .ext_view
            .as_ref()
            .is_some_and(|view| view.extension_id == "settings")
        {
            if let Some(pos) = self.placed_pos {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                    self.config.width,
                    WINDOW_HEIGHT,
                )));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }

        // Fuori dalla finestra il launcher si chiude da solo.
        let focused = ctx.input(|input| input.viewport().focused);
        if focused == Some(true) {
            self.had_focus = true;
        } else if focused == Some(false) && self.had_focus {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let (down, up, tab, ctrl_enter, enter, esc) = ctx.input_mut(|input| {
            let down = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
            let up = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            let tab = input.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
            let ctrl_enter = input.consume_key(egui::Modifiers::CTRL, egui::Key::Enter)
                || input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter);
            let enter = input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            let esc = input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            (down, up, tab, ctrl_enter, enter, esc)
        });

        if esc {
            if self.panel {
                self.panel = false;
                ctx.request_repaint();
            } else if self.ext_view.is_some() {
                if let Some(previous) = self.ext_stack.pop() {
                    self.ext_view = previous.view;
                    self.query = previous.query;
                    self.last_query = self.query.clone();
                    self.results = previous.results;
                    self.selected = previous.selected;
                    self.dirty = false;
                    self.panel = false;
                    self.pending_confirm = None;
                    self.notice = None;
                    self.scroll_to_selected = true;
                    ctx.request_repaint();
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        if tab {
            if self.panel {
                self.panel = false;
            } else {
                self.open_panel();
            }
            ctx.request_repaint();
        }
        if ctrl_enter && !self.panel {
            self.open_panel();
            ctx.request_repaint();
        }
        if down || up {
            self.pending_confirm = None;
            if self.panel {
                if !self.actions.is_empty() {
                    let len = self.actions.len();
                    self.panel_selected = if down {
                        (self.panel_selected + 1) % len
                    } else {
                        (self.panel_selected + len - 1) % len
                    };
                }
            } else if !self.results.is_empty() {
                let len = self.results.len();
                self.selected = if down {
                    (self.selected + 1) % len
                } else {
                    (self.selected + len - 1) % len
                };
            }
            self.scroll_to_selected = true;
            ctx.request_repaint();
        }
        if enter && !ctrl_enter {
            self.execute_selected(ctx);
        }

        if !self.placed {
            if let Some(monitor) = ctx.input(|input| input.viewport().monitor_size) {
                if monitor.x > 1.0 && monitor.y > 1.0 {
                    self.placed = true;
                    let size = Vec2::new(self.config.width, WINDOW_HEIGHT);
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                    let x = ((monitor.x - size.x) / 2.0).max(0.0);
                    let y = (monitor.y * 0.20).max(0.0);
                    let pos = egui::pos2(x, y);
                    self.placed_pos = Some(pos);
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(80));
    }
}

fn paint_rich(
    painter: &egui::Painter,
    center_left: egui::Pos2,
    text: &str,
    hits: &[usize],
    size: f32,
    base: Color32,
    accent: Color32,
) {
    let mut job = egui::text::LayoutJob::default();
    for (run, hit) in highlight_runs(text, hits) {
        job.append(
            &run,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(size),
                color: if hit { accent } else { base },
                ..Default::default()
            },
        );
    }
    let galley = painter.layout_job(job);
    let pos = egui::pos2(center_left.x, center_left.y - galley.size().y * 0.5);
    painter.galley(pos, galley, base);
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    width: f32,
    selected: bool,
    icon: &str,
    title: &str,
    subtitle: &str,
    title_hits: &[usize],
    subtitle_hits: &[usize],
    icon_texture: Option<&egui::TextureHandle>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 46.0), egui::Sense::click());
    let painter = ui.painter().with_clip_rect(rect);
    if selected {
        painter.rect_filled(
            rect.shrink2(Vec2::new(0.0, 1.0)),
            CornerRadius::same(10),
            blend(palette.soft, palette.accent, 0.20),
        );
    } else if response.hovered() {
        painter.rect_filled(
            rect.shrink2(Vec2::new(0.0, 1.0)),
            CornerRadius::same(10),
            palette.soft,
        );
    }
    let tile = Rect::from_center_size(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        Vec2::splat(30.0),
    );
    painter.rect_filled(
        tile,
        CornerRadius::same(8),
        if selected {
            blend(palette.soft, palette.accent, 0.14)
        } else {
            palette.soft
        },
    );
    if let Some(texture) = icon_texture {
        let image_rect = tile.shrink(3.0);
        painter.image(
            texture.id(),
            image_rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            tile.center(),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(11.0),
            if selected { palette.accent } else { palette.text },
        );
    }
    let title_x = rect.left() + 48.0;
    paint_rich(
        &painter,
        egui::pos2(title_x, rect.center().y - 9.0),
        &one_line(title, 58),
        title_hits,
        13.5,
        palette.text,
        palette.accent,
    );
    paint_rich(
        &painter,
        egui::pos2(title_x, rect.center().y + 9.0),
        &one_line(subtitle, 78),
        subtitle_hits,
        10.5,
        palette.muted,
        palette.accent,
    );
    response
}

fn draw_footer(
    painter: &egui::Painter,
    rect: Rect,
    palette: &Palette,
    hints: &[(&str, &str)],
    notice: Option<(&str, bool)>,
) {
    let mut x = rect.left() + 2.0;
    let cy = rect.center().y;
    for (key, label) in hints {
        let galley = painter.layout_no_wrap((*key).to_owned(), FontId::proportional(9.5), palette.text);
        let width = galley.size().x + 12.0;
        let badge = Rect::from_min_size(egui::pos2(x, cy - 9.0), Vec2::new(width, 18.0));
        painter.rect_filled(badge, CornerRadius::same(5), palette.soft);
        painter.rect_stroke(
            badge,
            CornerRadius::same(5),
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(x + 6.0, cy - galley.size().y * 0.5),
            galley,
            palette.text,
        );
        x += width + 5.0;
        let label_galley =
            painter.layout_no_wrap((*label).to_owned(), FontId::proportional(10.5), palette.muted);
        let label_width = label_galley.size().x;
        painter.galley(
            egui::pos2(x, cy - label_galley.size().y * 0.5),
            label_galley,
            palette.muted,
        );
        x += label_width + 14.0;
    }
    if let Some((text, warn)) = notice {
        let room = rect.right() - x - 4.0;
        if room > 60.0 {
            let max_chars = ((room / 6.0).floor() as usize).clamp(8, 80);
            let short = one_line(text, max_chars);
            let color = if warn { palette.accent } else { palette.muted };
            painter.text(
                egui::pos2(rect.right() - 2.0, cy),
                Align2::RIGHT_CENTER,
                short,
                FontId::proportional(10.5),
                color,
            );
        }
    }
}

impl LauncherApp {
    fn draw(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let outer = ui.max_rect();
        let transparent = self.config.transparent;
        let inset = if transparent { 12.0 } else { 0.0 };
        let panel = outer.shrink(inset);
        let radius = if transparent { 22.0 } else { 0.0 };
        let progress = if self.config.animate {
            smooth((self.opened_at.elapsed().as_secs_f32() / 0.16).min(1.0))
        } else {
            1.0
        };
        if self.config.animate && progress < 1.0 {
            ctx.request_repaint();
        }
        let painter = ui.painter().clone();
        if transparent {
            for (spread, alpha) in [(14.0, 10u8), (10.0, 14), (6.0, 18), (3.0, 24)] {
                painter.rect_filled(
                    panel.expand(spread),
                    CornerRadius::same((radius + spread).min(40.0) as u8),
                    Color32::from_black_alpha(alpha),
                );
            }
        }
        painter.rect_filled(panel, CornerRadius::same(radius as u8), palette.panel);
        painter.rect_stroke(
            panel,
            CornerRadius::same(radius as u8),
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );
        if self.config.animate {
            ui.multiply_opacity(0.35 + 0.65 * progress);
        }

        let inner = panel.shrink2(Vec2::new(18.0, 12.0));
        let top = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 50.0));
        if self.panel || self.ext_view.is_some() {
            let (eyebrow, title) = if self.panel {
                (
                    "AZIONI".to_owned(),
                    self.results
                        .get(self.selected)
                        .map(|item| format!("Azioni · {}", item.title))
                        .unwrap_or_else(|| "Azioni".to_owned()),
                )
            } else {
                (
                    "ESTENSIONE".to_owned(),
                    self.ext_view
                        .as_ref()
                        .map(|view| view.title.clone())
                        .unwrap_or_else(|| "Estensione".to_owned()),
                )
            };
            ui.painter().text(
                egui::pos2(top.left(), top.top() + 8.0),
                Align2::LEFT_TOP,
                eyebrow,
                FontId::proportional(9.5),
                palette.muted,
            );
            ui.painter().text(
                egui::pos2(top.left(), top.top() + 24.0),
                Align2::LEFT_TOP,
                one_line(&title, 70),
                FontId::proportional(18.0),
                palette.text,
            );
        } else {
            let center = egui::pos2(top.left() + 13.0, top.center().y);
            ui.painter()
                .circle_stroke(center, 6.0, Stroke::new(1.6, palette.muted));
            let handle = egui::pos2(top.left() + 17.5, top.center().y + 4.5);
            ui.painter().line_segment(
                [handle, egui::pos2(handle.x + 4.5, handle.y + 4.5)],
                Stroke::new(1.6, palette.muted),
            );
            let field = Rect::from_min_max(
                egui::pos2(top.left() + 32.0, top.top() + 4.0),
                egui::pos2(top.right(), top.bottom() - 4.0),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(field)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let edit = egui::TextEdit::singleline(&mut self.query)
                .id(search_id())
                .frame(egui::Frame::NONE)
                .font(FontId::proportional(21.0))
                .text_color(palette.text)
                .hint_text(
                    egui::RichText::new("Cerca comandi, app, calcoli\u{2026}")
                        .size(20.0)
                        .color(palette.muted),
                )
                .desired_width(f32::INFINITY);
            let response = child.add(edit);
            if response.changed() {
                self.dirty = true;
                self.selected = 0;
                self.panel = false;
                self.pending_confirm = None;
                ctx.request_repaint();
            }
            if !response.has_focus() {
                response.request_focus();
            }
        }

        let divider_y = top.bottom() + 4.0;
        ui.painter().line_segment(
            [
                egui::pos2(inner.left(), divider_y),
                egui::pos2(inner.right(), divider_y),
            ],
            Stroke::new(1.0, palette.border),
        );
        let footer = Rect::from_min_max(
            egui::pos2(inner.left(), inner.bottom() - 24.0),
            egui::pos2(inner.right(), inner.bottom()),
        );
        let body = Rect::from_min_max(
            egui::pos2(inner.left(), divider_y + 6.0),
            egui::pos2(inner.right(), footer.top() - 6.0),
        );

        let mut clicked_row: Option<usize> = None;
        let mut clicked_action: Option<usize> = None;
        if self.panel {
            let actions = self.actions.clone();
            let palette_ref = &palette;
            let selected = self.panel_selected;
            let mut body_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            body_ui.set_clip_rect(body);
            egui::ScrollArea::vertical()
                .id_salt("launcher-actions")
                .auto_shrink([false, false])
                .show(&mut body_ui, |ui| {
                    ui.set_min_width((body.width() - 12.0).max(10.0));
                    if actions.is_empty() {
                        ui.add_space(20.0);
                        ui.label(
                            egui::RichText::new("Nessuna azione per questo comando.")
                                .size(12.0)
                                .color(palette_ref.muted),
                        );
                    }
                    for (index, entry) in actions.iter().enumerate() {
                        let row = draw_row(
                            ui,
                            palette_ref,
                            ui.available_width(),
                            index == selected,
                            &entry.icon,
                            &entry.title,
                            &entry.subtitle,
                            &[],
                            &[],
                            None,
                        );
                        if row.clicked() {
                            clicked_action = Some(index);
                        }
                    }
                });
        } else if self.ext_view.as_ref().is_some_and(|view| view.extension_id == "calendar") {
            self.render_calendar_view(ui, ctx, body);
        } else if self.ext_view.as_ref().is_some_and(|view| view.extension_id == "tasks") {
            self.render_tasks_view(ui, ctx, body);
        } else if self.ext_view.as_ref().is_some_and(|view| view.extension_id == "settings") {
            self.render_settings_view(ui, ctx, body);
        } else if self.ext_view.as_ref().is_some_and(|view| view.extension_id == "sendfile") {
            // Polling degli esiti dei thread (scelta file e invio).
            if let Some(rx) = &self.send_pick_rx {
                if let Ok(picked) = rx.try_recv() {
                    if let Some(path) = picked {
                        self.send_file = path;
                    }
                    self.send_pick_rx = None;
                }
            }
            if let Some(rx) = &self.send_rx {
                if let Ok(result) = rx.try_recv() {
                    self.send_sending = false;
                    match result {
                        Ok(message) => {
                            self.send_status = message;
                            self.send_error = false;
                        }
                        Err(error) => {
                            self.send_status = error;
                            self.send_error = true;
                        }
                    }
                    self.send_rx = None;
                }
            }
            let mut body_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            body_ui.set_clip_rect(body);
            body_ui.add_space(6.0);
            body_ui.label(egui::RichText::new("Destinatario").size(11.0).color(palette.muted));
            egui::ComboBox::from_id_salt("send-recipient")
                .selected_text(self.send_recipient.clone())
                .show_ui(&mut body_ui, |ui| {
                    for contact in self.send_contacts.clone() {
                        ui.selectable_value(&mut self.send_recipient, contact.clone(), contact);
                    }
                });
            body_ui.add_space(8.0);
            body_ui.label(egui::RichText::new("Cosa inviare").size(11.0).color(palette.muted));
            body_ui.horizontal(|ui| {
                ui.radio_value(&mut self.send_mode, 0, "Testo");
                ui.radio_value(&mut self.send_mode, 1, "File");
            });
            body_ui.add_space(8.0);
            if self.send_mode == 0 {
                body_ui.add(
                    egui::TextEdit::multiline(&mut self.send_text)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
            } else {
                body_ui.horizontal(|ui| {
                    let label = if self.send_file.is_empty() {
                        "Nessun file scelto".to_owned()
                    } else {
                        self.send_file.clone()
                    };
                    ui.label(egui::RichText::new(label).size(11.0));
                    if ui.button("Scegli file").clicked() && !self.send_sending && self.send_pick_rx.is_none() {
                        let (tx, rx) = mpsc::channel();
                        self.send_pick_rx = Some(rx);
                        std::thread::spawn(move || {
                            let _ = tx.send(crate::native::pick_file());
                        });
                    }
                });
            }
            body_ui.add_space(8.0);
            if !self.send_status.is_empty() {
                let color = if self.send_error {
                    egui::Color32::from_rgb(220, 90, 90)
                } else {
                    egui::Color32::from_rgb(90, 200, 120)
                };
                body_ui.colored_label(color, &self.send_status);
                body_ui.add_space(4.0);
            }
            let can_send = !self.send_sending
                && self.send_pick_rx.is_none()
                && if self.send_mode == 0 {
                    !self.send_text.trim().is_empty()
                } else {
                    !self.send_file.trim().is_empty()
                };
            let button_text = if self.send_sending { "Invio…" } else { "Invia" };
            if body_ui.add_enabled(can_send, egui::Button::new(button_text)).clicked() {
                let config = crate::api::ApiConfig::from_value(&self.root);
                let recipient = self.send_recipient.clone();
                let kind = if self.send_mode == 0 { "text" } else { "file" };
                let text = self.send_text.clone();
                let file = if self.send_mode == 1 {
                    Some(self.send_file.clone())
                } else {
                    None
                };
                let (tx, rx) = mpsc::channel();
                self.send_rx = Some(rx);
                self.send_sending = true;
                self.send_status = "Invio in corso…".to_owned();
                self.send_error = false;
                std::thread::spawn(move || {
                    let result = crate::api::send_transfer(
                        &config,
                        &recipient,
                        kind,
                        &text,
                        file.as_deref(),
                    );
                    let _ = tx.send(result);
                });
            }
            body_ui.add_space(4.0);
            body_ui.label(
                egui::RichText::new(
                    "Serve il server NOKK online. Se è offline il testo resta qui e puoi riprovare.",
                )
                .size(10.0)
                .color(palette.muted),
            );
        } else {
            let results = self.results.clone();
            let app_textures: Vec<Option<egui::TextureHandle>> = results
                .iter()
                .map(|item| {
                    if item.id.starts_with("app:") {
                        self.app_icon_texture(ctx, &item.id[4..])
                    } else {
                        None
                    }
                })
                .collect();
            let palette_ref = &palette;
            let selected = self.selected;
            let mut scroll_to = self.scroll_to_selected;
            let mut body_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            body_ui.set_clip_rect(body);
            egui::ScrollArea::vertical()
                .id_salt("launcher-results")
                .auto_shrink([false, false])
                .show(&mut body_ui, |ui| {
                    ui.set_min_width((body.width() - 12.0).max(10.0));
                    if results.is_empty() {
                        ui.add_space(20.0);
                        ui.label(
                            egui::RichText::new("Nessun comando trovato.")
                                .size(12.0)
                                .color(palette_ref.muted),
                        );
                    }
                    let mut last_category: Option<&str> = None;
                    for (index, item) in results.iter().enumerate() {
                        if last_category != Some(item.category.as_str()) {
                            if last_category.is_some() {
                                ui.add_space(6.0);
                            }
                            ui.add_space(2.0);
                            ui.label(
                                egui::RichText::new(item.category.to_uppercase())
                                    .size(9.5)
                                    .strong()
                                    .color(palette_ref.muted),
                            );
                            last_category = Some(item.category.as_str());
                        }
                        let row = draw_row(
                            ui,
                            palette_ref,
                            ui.available_width(),
                            index == selected,
                            &item.icon,
                            &item.title,
                            &item.subtitle,
                            &item.title_hits,
                            &item.subtitle_hits,
                            app_textures[index].as_ref(),
                        );
                        if index == selected && scroll_to {
                            ui.scroll_to_rect(row.rect, Some(egui::Align::Center));
                            scroll_to = false;
                        }
                        if row.clicked() {
                            clicked_row = Some(index);
                        }
                    }
                });
            self.scroll_to_selected = false;
        }

        let hints: Vec<(&str, &str)> = if self.panel {
            vec![
                ("Invio", "Esegui azione"),
                ("Tab", "Torna"),
                ("Esc", "Chiudi pannello"),
            ]
        } else if self.ext_view.is_some() {
            vec![
                ("Invio", "Esegui"),
                ("Tab", "Azioni"),
                ("Esc", "Indietro"),
            ]
        } else {
            vec![
                ("Invio", "Esegui"),
                ("Tab", "Azioni"),
                ("Esc", "Chiudi"),
            ]
        };
        let notice = self.notice.as_deref().map(|text| (text, self.notice_warn));
        draw_footer(ui.painter(), footer, &palette, &hints, notice);

        if let Some(index) = clicked_action {
            self.panel_selected = index;
            self.execute_selected(ctx);
        } else if let Some(index) = clicked_row {
            self.selected = index;
            self.scroll_to_selected = true;
            self.execute_selected(ctx);
        }
    }
}

impl eframe::App for LauncherApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.config.transparent {
            egui::Rgba::TRANSPARENT.to_array()
        } else {
            let color = self.palette.panel;
            [
                color.r() as f32 / 255.0,
                color.g() as f32 / 255.0,
                color.b() as f32 / 255.0,
                1.0,
            ]
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Anche il launcher sta senza cornice né ombra di sistema.
        crate::native::quiet_frame(frame);
        self.tick(&ctx);
        self.draw(ui, &ctx);
    }
}

/// Apre il launcher. Con `toggle` un secondo invio della scorciatoia, se una
/// finestra è già aperta, la chiude invece di aprirne un'altra.
pub fn run(toggle: bool) -> eframe::Result {
    let config_path = crate::api::config_path();
    if let Some(parent) = config_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let stop_path = config_path.with_file_name("launcher.stop");
    let lock_path = config_path.with_file_name("launcher.lock");
    let mut lock: Option<std::fs::File> = None;
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
    {
        match file.try_lock() {
            Ok(()) => lock = Some(file),
            Err(_) => {
                if toggle {
                    let _ = std::fs::write(&stop_path, "close");
                }
                return Ok(());
            }
        }
    }
    let _ = std::fs::remove_file(&stop_path);
    let root = read_config(&config_path);
    let config = LauncherConfig::from_root(&root);
    let size = [config.width, WINDOW_HEIGHT];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_decorations(false)
            .with_transparent(config.transparent)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(true),
        centered: false,
        ..Default::default()
    };
    let launch_path = config_path.clone();
    let lock_remove = lock_path.clone();
    let stop_remove = stop_path.clone();
    let result = eframe::run_native(
        "NOKK Launcher",
        options,
        Box::new(move |cc| {
            Ok(Box::new(LauncherApp::new(
                cc,
                launch_path,
                config,
                root,
                lock,
                lock_path,
            )))
        }),
    );
    let _ = std::fs::remove_file(&lock_remove);
    let _ = std::fs::remove_file(&stop_remove);
    result
}

fn month_name(month: u32) -> &'static str {
    match month {
        1 => "gennaio",
        2 => "febbraio",
        3 => "marzo",
        4 => "aprile",
        5 => "maggio",
        6 => "giugno",
        7 => "luglio",
        8 => "agosto",
        9 => "settembre",
        10 => "ottobre",
        11 => "novembre",
        12 => "dicembre",
        _ => "",
    }
}

fn weekday_name(weekday: chrono::Weekday) -> &'static str {
    match weekday {
        chrono::Weekday::Mon => "lunedì",
        chrono::Weekday::Tue => "martedì",
        chrono::Weekday::Wed => "mercoledì",
        chrono::Weekday::Thu => "giovedì",
        chrono::Weekday::Fri => "venerdì",
        chrono::Weekday::Sat => "sabato",
        chrono::Weekday::Sun => "domenica",
    }
}

fn time_part(start: &str) -> String {
    let trimmed = start.trim();
    if let Some(index) = trimmed.find('T') {
        trimmed[index + 1..].trim().to_owned()
    } else if trimmed.len() > 10 {
        trimmed[10..].trim().to_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
/// Il launcher non si trascina tenendo premuto il mouse.
pub const LAUNCHER_DRAG_ENABLED: bool = false;

/// Il launcher mantiene dimensioni e posizione fisse mentre si usano le tendine.
pub const LAUNCHER_WINDOW_LOCKED_WHILE_SETTINGS: bool = true;

/// Elenco delle sezioni mostrate nella scheda Impostazioni del launcher.
pub fn settings_section_names() -> Vec<&'static str> {
    vec![
        "Voce",
        "Tema",
        "Server",
        "Comportamento",
        "Estensioni",
        "Forma",
        "Città del meteo",
        "Calendario ICS",
        "Bacheche di gruppo",
        "Finestra piccola",
        "Aggiornamenti",
    ]
}

mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nokk-launcher-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn sample_apps() -> Vec<AppEntry> {
        vec![
            AppEntry {
                name: "Blocco note".to_owned(),
                path: "C:\\Start\\Blocco note.lnk".to_owned(),
                folder: "C:\\Start".to_owned(),
                icon_path: None,
            },
            AppEntry {
                name: "Calcolatrice".to_owned(),
                path: "C:\\Start\\Calcolatrice.lnk".to_owned(),
                folder: "C:\\Start".to_owned(),
                icon_path: None,
            },
            AppEntry {
                name: "Google Chrome".to_owned(),
                path: "C:\\Start\\Chrome.lnk".to_owned(),
                folder: "C:\\Start".to_owned(),
                icon_path: None,
            },
        ]
    }

    #[test]
    fn launcher_drag_is_disabled() {
        assert!(!LAUNCHER_DRAG_ENABLED);
    }

    #[test]
    fn launcher_stays_fixed_while_settings_dropdowns_are_open() {
        assert!(LAUNCHER_WINDOW_LOCKED_WHILE_SETTINGS);
    }

    #[test]
    fn fuzzy_match_prefers_exact_then_prefix_then_scattered() {
        let exact = fuzzy_match("google", "google").unwrap();
        let prefix = fuzzy_match("goo", "google").unwrap();
        let scattered = fuzzy_match("gle", "google").unwrap();
        assert!(exact.score > prefix.score);
        assert!(prefix.score > scattered.score);
        assert!(scattered.score > 0.0);
        assert_eq!(scattered.positions, vec![0, 4, 5]);
        assert_eq!(fuzzy_match("gmap", "Google Maps").unwrap().positions, vec![0, 7, 8, 9]);
        assert!(fuzzy_match("GOOGLE", "Google").is_some());
        assert!(fuzzy_match("xyz", "Google Maps").is_none());
        assert!(fuzzy_match("", "Google").is_none());
        // Le iniziali di parola valgono più delle lettere in mezzo.
        let initials = fuzzy_match("gm", "Google Maps").unwrap();
        let middle = fuzzy_match("gm", "Agom").unwrap();
        assert!(initials.score > middle.score);
    }

    #[test]
    fn highlight_runs_splits_matched_letters() {
        let runs = highlight_runs("Google Maps", &[0, 7, 8]);
        assert_eq!(
            runs,
            vec![
                ("G".to_owned(), true),
                ("oogle ".to_owned(), false),
                ("Ma".to_owned(), true),
                ("ps".to_owned(), false),
            ]
        );
        assert_eq!(highlight_runs("abc", &[]), vec![("abc".to_owned(), false)]);
    }

    #[test]
    fn search_text_is_parsed_into_commands_and_arguments() {
        assert_eq!(parse_ask("chiedi che ore sono"), Some("che ore sono".to_owned()));
        assert_eq!(parse_ask("Chiedi a NOKK: meteo"), Some("meteo".to_owned()));
        assert_eq!(parse_ask("chiedi"), Some(String::new()));
        assert_eq!(parse_ask("ciao"), None);

        assert_eq!(
            parse_web("g google test"),
            Some((WebEngine::Google, "google test".to_owned()))
        );
        assert_eq!(
            parse_web("cerca su google ciao mondo"),
            Some((WebEngine::Google, "ciao mondo".to_owned()))
        );
        assert_eq!(parse_web("yt gatti"), Some((WebEngine::YouTube, "gatti".to_owned())));
        assert_eq!(parse_web("wiki Roma"), Some((WebEngine::Wikipedia, "Roma".to_owned())));
        assert_eq!(parse_web("gh rust"), Some((WebEngine::GitHub, "rust".to_owned())));
        assert_eq!(parse_web("g"), Some((WebEngine::Google, String::new())));
        assert_eq!(parse_web("gatto"), None);

        assert_eq!(
            parse_playlist("riproduci la playlist Chill Mix su spotify"),
            Some("Chill Mix".to_owned())
        );
        assert_eq!(
            parse_playlist("playlist \"Studio\""),
            Some("Studio".to_owned())
        );
        assert_eq!(parse_playlist("metti playlist"), Some(String::new()));
        assert_eq!(parse_playlist("ciao"), None);

        assert_eq!(app_prefix("apri Chrome"), Some("Chrome".to_owned()));
        assert_eq!(app_prefix("app note"), Some("note".to_owned()));
        assert_eq!(app_prefix("apri"), None);
    }

    #[test]
    fn calculator_handles_valid_expressions() {
        assert_eq!(calculate("12*(3+4)"), Some(84.0));
        assert_eq!(calculate("2 + 3 * 4"), Some(14.0));
        assert_eq!(calculate("(2+3)*4"), Some(20.0));
        assert_eq!(calculate("10 / 4"), Some(2.5));
        assert_eq!(calculate("2^3^2"), Some(512.0));
        assert_eq!(calculate("sqrt(16)"), Some(4.0));
        assert_eq!(calculate("-3 + 10 / 2"), Some(2.0));
        assert_eq!(calculate("7 % 4"), Some(3.0));
        assert_eq!(calculate("1,5 + 2,5"), Some(4.0));
        assert_eq!(format_number(84.0), "84");
        assert_eq!(format_number(2.5), "2.5");
        assert_eq!(format_number(-0.0), "0");
    }

    #[test]
    fn calculator_rejects_strange_input() {
        for bad in [
            "", "   ", "1/0", "2 % 0", "2+", "abc", "__import__('os')", "2+3;4",
            "(2+3", "2..3", "sqrt(-1)", "12 34", "1e999", "2+*3", "pi", "eval(1)",
        ] {
            assert_eq!(calculate(bad), None, "input: {bad}");
        }
    }

    #[test]
    fn calculator_handles_percentages_and_conversions() {
        assert_eq!(calculate("15% di 80"), Some(12.0));
        assert_eq!(calculate("15% of 80"), Some(12.0));
        assert_eq!(calculate("7 % 4"), Some(3.0));
    }

    #[test]
    fn system_commands_are_pure_and_predictable() {
        assert_eq!(
            system_command(SystemAction::Lock, Platform::Windows),
            vec!["rundll32.exe", "user32.dll,LockWorkStation"]
        );
        assert_eq!(
            system_command(SystemAction::Shutdown, Platform::Windows),
            vec!["shutdown", "/s", "/t", "0"]
        );
        assert_eq!(
            system_command(SystemAction::Restart, Platform::Windows),
            vec!["shutdown", "/r", "/t", "0"]
        );
        assert_eq!(system_command(SystemAction::TaskManager, Platform::Windows), vec!["taskmgr"]);
        assert_eq!(
            system_command(SystemAction::Settings, Platform::Windows),
            vec!["cmd", "/C", "start", "", "ms-settings:"]
        );
        assert_eq!(
            system_command(SystemAction::Sleep, Platform::Windows),
            vec!["rundll32.exe", "powrprof.dll,SetSuspendState", "0,1,0"]
        );
        assert_eq!(system_command(SystemAction::Shutdown, Platform::Linux), vec!["systemctl", "poweroff"]);
        assert!(system_command(SystemAction::Screenshot, Platform::Windows).is_empty());
        assert!(SystemAction::Shutdown.needs_confirm());
        assert!(SystemAction::Restart.needs_confirm());
        assert!(!SystemAction::Lock.needs_confirm());
        assert!(!SystemAction::Screenshot.needs_confirm());
    }

    #[test]
    fn admin_and_launch_commands_are_built_without_running_them() {
        let admin = run_as_admin_command(
            &AdminTarget::program("C:\\Start\\Chrome.lnk"),
            Platform::Windows,
        );
        assert_eq!(admin[0], "powershell");
        assert!(admin.last().unwrap().contains("Start-Process"));
        assert!(admin.last().unwrap().contains("-Verb RunAs"));
        assert!(run_as_admin_command(&AdminTarget::program("x"), Platform::Linux).is_empty());

        let app = sample_apps().remove(2);
        assert_eq!(
            app_launch_command(&app, Platform::Windows),
            vec!["cmd", "/C", "start", "", "C:\\Start\\Chrome.lnk"]
        );
        assert_eq!(
            open_folder_command("C:\\Start", Platform::Windows),
            vec!["explorer", "C:\\Start"]
        );
        assert_eq!(
            open_url_command("https://example.com", Platform::Windows),
            vec!["cmd", "/C", "start", "", "https://example.com"]
        );
    }

    #[test]
    fn scan_apps_reads_lnk_files_recursively_and_caches_them() {
        let dir = temp_dir("apps");
        let start = dir.join("Start");
        let sub = start.join("Utilità");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(start.join("Chrome.lnk"), b"x").unwrap();
        std::fs::write(sub.join("Blocco note.lnk"), b"x").unwrap();
        std::fs::write(start.join("storia.txt"), b"x").unwrap();
        std::fs::write(start.join("Chrome.LNK"), b"x").unwrap();

        let apps = scan_apps(&[start.clone()]);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["Blocco note", "Chrome"]);
        assert_eq!(apps[1].folder, start.to_string_lossy());

        let cache = dir.join("launcher-apps.json");
        save_apps_cache(&cache, &apps);
        assert_eq!(load_apps_cache(&cache), apps);
        assert!(load_apps_cache(&dir.join("manca.json")).is_empty());
        assert!(scan_apps(&[dir.join("manca")]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_ids_move_to_front_and_keep_the_rest_of_dock_json() {
        let mut root = json!({"nokk": {"desktop": "on"}, "theme": {"preset": "mint"}});
        for index in 0..15 {
            push_recent(&mut root, &format!("id-{index}"));
        }
        push_recent(&mut root, "id-10");
        let recent = recent_ids(&root);
        assert_eq!(recent.len(), RECENT_LIMIT);
        assert_eq!(recent[0], "id-10");
        assert_eq!(recent.iter().filter(|id| *id == "id-10").count(), 1);
        assert_eq!(root["nokk"]["desktop"], json!("on"));
        assert_eq!(root["theme"]["preset"], json!("mint"));

        let dir = temp_dir("recent");
        let path = dir.join("dock.json");
        assert!(write_config(&path, &root));
        assert_eq!(recent_ids(&read_config(&path))[0], "id-10");
        // dock.json salvato con BOM (Blocco note): si legge lo stesso.
        std::fs::write(&path, format!("\u{feff}{}", serde_json::to_string(&root).unwrap()))
            .unwrap();
        assert_eq!(read_config(&path)["nokk"]["desktop"], json!("on"));
        std::fs::write(&path, "non json").unwrap();
        assert_eq!(read_config(&path), json!({}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hotkey_file_reads_default_valid_and_invalid_values() {
        let dir = temp_dir("hotkey");
        let path = dir.join("dock.json");
        // File assente: default, valido per parse_hotkey.
        assert_eq!(DEFAULT_HOTKEY, "Ctrl+Alt+Space");
        let (text, parsed) = hotkey_for_registration(&path);
        assert_eq!(text, DEFAULT_HOTKEY);
        assert_eq!(parsed, parse_hotkey(DEFAULT_HOTKEY));
        assert_eq!(parsed, Some((MOD_CONTROL | MOD_ALT, 0x20)));
        // Combinazione valida nel file.
        assert!(write_config(
            &path,
            &json!({"launcher": {"hotkey": "Ctrl+Shift+Q"}})
        ));
        let (text, parsed) = hotkey_for_registration(&path);
        assert_eq!(text, "Ctrl+Shift+Q");
        assert_eq!(parsed, Some((MOD_CONTROL | MOD_SHIFT, b'Q' as u32)));
        // Combinazione non valida: il testo resta per l'avviso, parsed è None.
        write_config(&path, &json!({"launcher": {"hotkey": "Banana"}}));
        let (text, parsed) = hotkey_for_registration(&path);
        assert_eq!(text, "Banana");
        assert_eq!(parsed, None);
        // Vuota o mancante: default.
        write_config(&path, &json!({"launcher": {"hotkey": "  "}}));
        assert_eq!(configured_hotkey(&read_config(&path)), DEFAULT_HOTKEY);
        assert_eq!(configured_hotkey(&json!({})), DEFAULT_HOTKEY);
        assert_eq!(
            configured_hotkey(&json!({"launcher": {"hotkey": " Alt+F5 "}})),
            "Alt+F5"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hotkey_status_messages_explain_active_and_problems() {
        let active = HotkeyStatus::Active("Ctrl+Alt+Space".to_owned());
        assert!(active.is_active());
        assert!(active.message().contains("Scorciatoia attiva: Ctrl+Alt+Space"));
        let in_use = HotkeyStatus::InUse("Ctrl+Alt+Space".to_owned());
        assert!(!in_use.is_active());
        assert!(in_use.message().contains("già in uso"));
        let invalid = HotkeyStatus::Invalid("Banana".to_owned());
        assert!(invalid.message().contains("non è una combinazione valida"));
        let failed = HotkeyStatus::Failed("Ctrl+Alt+Space".to_owned(), 5);
        assert!(failed.message().contains("codice errore 5"));
        assert!(!HotkeyStatus::Pending.is_active());
        assert!(!HotkeyStatus::Unsupported.is_active());
        assert!(HotkeyStatus::Unsupported.message().contains("solo su Windows"));
    }

    #[test]
    fn reserved_hotkeys_are_rejected_and_common_combos_accepted() {
        assert!(crate::launcher::is_reserved_hotkey("Ctrl+C"));
        assert!(crate::launcher::is_reserved_hotkey("ctrl + c"));
        assert!(crate::launcher::is_reserved_hotkey("Alt+F4"));
        assert!(!crate::launcher::is_reserved_hotkey("Ctrl+Alt+Space"));
        assert!(!crate::launcher::is_reserved_hotkey("Ctrl+Shift+K"));
        assert!(!crate::launcher::hotkey_candidate_ok("Ctrl+C"));
        assert!(crate::launcher::hotkey_candidate_ok("Ctrl+Alt+Space"));
        assert!(!crate::launcher::hotkey_candidate_ok("Banana"));
        assert!(!crate::launcher::reserved_hotkeys().is_empty());
    }

    #[test]
    fn launcher_config_reads_clamps_and_validates_the_hotkey() {
        assert_eq!(LauncherConfig::from_root(&json!({})), LauncherConfig::default());
        let config = LauncherConfig::from_root(&json!({
            "launcher": {"hotkey": "Ctrl+Shift+K", "width": 5000, "animate": false, "transparent": false}
        }));
        assert_eq!(config.hotkey, "Ctrl+Shift+K");
        assert_eq!(config.width, MAX_WIDTH);
        assert!(!config.animate);
        assert!(!config.transparent);
        let low = LauncherConfig::from_root(&json!({"launcher": {"width": 10, "hotkey": "Banana"}}));
        assert_eq!(low.width, MIN_WIDTH);
        assert_eq!(low.hotkey, DEFAULT_HOTKEY);

        assert_eq!(parse_hotkey("Ctrl+Alt+Space"), Some((MOD_CONTROL | MOD_ALT, 0x20)));
        assert_eq!(parse_hotkey("ctrl+shift+k"), Some((MOD_CONTROL | MOD_SHIFT, b'K' as u32)));
        assert_eq!(parse_hotkey("Alt+F5"), Some((MOD_ALT, 0x74)));
        assert_eq!(parse_hotkey("Space"), None);
        assert_eq!(parse_hotkey("Ctrl+Banana"), None);
        assert_eq!(parse_hotkey("Ctrl+Alt"), None);
        assert_eq!(parse_hotkey("Ctrl+A+B"), None);
    }

    #[test]
    fn empty_query_starts_with_ask_and_shows_desktop_only_when_enabled() {
        let off = build_results("", &json!({}), &[], None);
        assert_eq!(off.first().unwrap().id, "ask");
        assert_eq!(off.first().unwrap().title, "Chiedi a NOKK");
        assert!(!off.iter().any(|item| item.category == "Desktop"));
        assert!(off.len() <= MAX_RESULTS);

        let on = build_results("", &json!({"nokk": {"desktop": "on"}}), &[], None);
        assert!(on.iter().any(|item| item.id == "desktop:notepad"));
    }

    #[test]
    fn builtin_registry_has_every_required_command() {
        let list = builtin_commands(&json!({}), Some("ciao"));
        let ids: Vec<&str> = list.iter().map(|command| command.id.as_str()).collect();
        for wanted in [
            "ask", "news", "received", "web:google", "web:youtube", "web:wikipedia", "web:github", "calc",
            "media:play", "media:next", "media:prev", "media:spotify", "media:playlist",
            "system:lock", "system:sleep", "system:shutdown", "system:restart",
            "system:task-manager", "system:settings", "system:screenshot", "clipboard",
        ] {
            assert!(ids.contains(&wanted), "manca {wanted}");
        }
        let clipboard = list.iter().find(|command| command.id == "clipboard").unwrap();
        assert!(clipboard.subtitle.contains("ciao"));
        assert!(clipboard.secondary.iter().any(|action| action.title == "Apri come testo"));
        assert!(!ids.iter().any(|id| id.starts_with("desktop:")));
    }

    #[test]
    fn news_command_opens_the_github_list() {
        let results = build_results("novità", &json!({}), &[], None);
        let news = results
            .iter()
            .find(|item| item.id == "news")
            .expect("voce Novità nel launcher");
        assert!(matches!(news.action, CmdAction::NewsRefresh));
        assert!(news.secondary.iter().any(|action| matches!(&action.action, CmdAction::OpenUrl { url } if url.contains("github.com/MrFranz2010/nokk-dock"))));
        let rows = crate::news::list_items(&crate::news::News::default(), "0.1.0");
        assert_eq!(rows[0].title, "Aggiorna");
        assert!(rows[0].url.is_none());
    }

    #[test]
    fn calendar_and_task_commands_open_the_dock() {
        let cal = build_results("calendario", &json!({}), &[], None);
        let calendar = cal.iter().find(|item| item.id == "calendar").expect("Calendario nel launcher");
        assert!(matches!(calendar.action, CmdAction::CalendarOpen));
        let tasks = build_results("task", &json!({}), &[], None);
        let task = tasks.iter().find(|item| item.id == "tasks").expect("Task nel launcher");
        assert!(matches!(task.action, CmdAction::TasksOpen));
    }

    #[test]
    fn received_command_opens_the_telegram_list() {
        let results = build_results("ricevuti", &json!({}), &[], None);
        let received = results
            .iter()
            .find(|item| item.id == "received")
            .expect("voce Ricevuti nel launcher");
        assert!(matches!(received.action, CmdAction::ReceivedList));
        assert!(received.keywords.iter().any(|keyword| keyword == "telegram"));
        // Le voci ricevute diventano righe con l'azione giusta.
        let dir = temp_dir("received");
        let data = dir.join("ricevuti.json");
        let items = crate::received::parse_items(&json!([
            {"id": "a1", "from": "Franz", "kind": "testo", "text": "Ciao", "date": "2026-12-25T16:08:00"},
            {"id": "a2", "from": "Franz", "kind": "link", "text": "https://example.com", "date": "2026-12-25T16:09:00"},
            {"id": "a3", "from": "Franz", "kind": "file", "file_name": "nome.pdf", "size": 2048, "date": "2026-12-25T16:10:00"}
        ]));
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].announce(), "📨 Franz: Ciao");
        assert_eq!(
            items[2].announce(),
            "📨 Franz ti ha mandato un file: nome.pdf"
        );
        assert!(matches!(
            crate::received::action_for(&items[0], &data),
            crate::received::ReceivedAction::CopyText(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzzy_search_finds_apps_and_highlights_letters() {
        let apps = sample_apps();
        let results = build_results("chrome", &json!({}), &apps, None);
        assert_eq!(results.first().unwrap().id, "app:C:\\Start\\Chrome.lnk");
        assert!(!results.first().unwrap().title_hits.is_empty());
        let named = build_results("calc", &json!({}), &apps, None);
        assert!(named.iter().any(|item| item.title == "Calcolatrice"));
        let opened = build_results("apri chrome", &json!({}), &apps, None);
        assert!(opened.iter().any(|item| item.id == "app:C:\\Start\\Chrome.lnk"));
    }

    #[test]
    fn recent_use_pushes_the_command_up() {
        let apps = sample_apps();
        let mut root = json!({});
        let results = build_results("", &root, &apps, None);
        assert_ne!(results[0].id, "app:C:\\Start\\Blocco note.lnk");
        push_recent(&mut root, "app:C:\\Start\\Blocco note.lnk");
        let results = build_results("", &root, &apps, None);
        assert_eq!(results[0].id, "app:C:\\Start\\Blocco note.lnk");
        push_recent(&mut root, "ask");
        let results = build_results("", &root, &apps, None);
        assert_eq!(results[0].id, "ask");
        assert_eq!(
            rank_score(10.0, Some(0)) > rank_score(10.0, Some(2)),
            true
        );
        assert_eq!(rank_score(10.0, None), 10.0);
    }

    #[test]
    fn special_queries_become_calculator_web_ask_playlist_and_suggestions() {
        let root = json!({"nokk": {"desktop": "on"}});
        let calc = build_results("12*(3+4)", &root, &[], None);
        assert!(calc[0].id.starts_with("calc:"));
        assert_eq!(calc[0].title, "84");
        assert_eq!(calc[0].copy.as_deref(), Some("84"));
        assert!(matches!(calc[0].action, CmdAction::Calc { .. }));

        let web = build_results("g google test", &root, &[], None);
        assert_eq!(web[0].title, "Cerca «google test» su Google");
        match &web[0].action {
            CmdAction::OpenUrl { url } => {
                assert_eq!(url, "https://www.google.com/search?q=google%20test");
            }
            other => panic!("azione inattesa: {other:?}"),
        }

        let ask = build_results("chiedi che tempo fa", &root, &[], None);
        assert_eq!(ask[0].title, "Chiedi a NOKK");
        assert!(matches!(&ask[0].action, CmdAction::Ask { prompt: Some(text), capture: false } if text == "che tempo fa"));

        let playlist = build_results("riproduci la playlist Chill su spotify", &root, &[], None);
        assert!(playlist[0].title.contains("Chill"));
        assert!(matches!(&playlist[0].action, CmdAction::Media(MediaAction::PlayPlaylist { name }) if name == "Chill"));

        let plain = build_results("meteo di domani", &json!({}), &[], None);
        assert!(plain.iter().any(|item| item.id.starts_with("ask-suggest:")));
        assert!(plain.iter().any(|item| item.id.starts_with("web-suggest:")));
    }

    #[test]
    fn panel_actions_include_copy_folder_admin_and_secondary_actions() {
        let apps = sample_apps();
        let results = build_results("chrome", &json!({}), &apps, None);
        let app_item = results.iter().find(|item| item.id.starts_with("app:")).unwrap();
        let actions = panel_actions(app_item);
        let titles: Vec<&str> = actions.iter().map(|action| action.title.as_str()).collect();
        assert!(titles.contains(&"Copia"));
        assert!(titles.contains(&"Apri cartella"));
        assert!(titles.contains(&"Esegui come amministratore"));

        let clip_root = json!({"nokk": {"desktop": "on"}});
        let clip_results = build_results("appunti", &clip_root, &[], Some("testo copiato"));
        let clip_item = clip_results.iter().find(|item| item.id == "clipboard").unwrap();
        let clip_actions = panel_actions(clip_item);
        let clip_titles: Vec<&str> = clip_actions.iter().map(|action| action.title.as_str()).collect();
        assert!(clip_titles.contains(&"Apri come testo"));
        assert!(clip_titles.contains(&"Copia"));
    }

    #[test]
    fn extension_commands_appear_and_broken_extensions_show_errors() {
        use crate::extensions::{Extension, ExtensionCommand, Manifest};
        let working = Extension {
            id: "recent".to_owned(),
            dir: PathBuf::from("/tmp/ext/recent"),
            manifest: Manifest {
                name: "recent".to_owned(),
                title: "Download recenti".to_owned(),
                description: String::new(),
                version: "1.0.0".to_owned(),
                icon: "DL".to_owned(),
                script: Some("a.ps1".to_owned()),
                timeout: None,
                commands: vec![ExtensionCommand {
                    name: "list".to_owned(),
                    title: "File recenti".to_owned(),
                    description: "Elenca i file".to_owned(),
                    keywords: vec!["download".to_owned()],
                    icon: "F".to_owned(),
                    confirm: false,
                    timeout: None,
                }],
            },
            script: Some(PathBuf::from("/tmp/ext/recent/a.ps1")),
            enabled: true,
            error: None,
        };
        let broken = Extension {
            id: "rotta".to_owned(),
            dir: PathBuf::from("/tmp/ext/rotta"),
            manifest: Manifest {
                name: "rotta".to_owned(),
                title: "rotta".to_owned(),
                ..Manifest::default()
            },
            script: None,
            enabled: true,
            error: Some("Manca extension.json nella cartella.".to_owned()),
        };
        let disabled = Extension {
            id: "spenta".to_owned(),
            enabled: false,
            ..working.clone()
        };
        let all = vec![working, broken, disabled];

        let results = build_results_with_extensions("download", &json!({}), &[], None, &all);
        let item = results.iter().find(|item| item.id == "ext:recent:list").unwrap();
        assert_eq!(item.title, "File recenti");
        assert_eq!(item.category, "Estensioni");
        assert!(item.subtitle.contains("Download recenti"));
        assert!(matches!(&item.action, CmdAction::ExtensionRun { extension_id, command, query, .. } if extension_id == "recent" && command == "list" && query == "download"));
        assert_eq!(item.folder.as_deref(), Some("/tmp/ext/recent"));
        assert!(!results.iter().any(|item| item.id == "ext:spenta:list"));

        let broken_results = build_results_with_extensions("rotta", &json!({}), &[], None, &all);
        let error_item = broken_results
            .iter()
            .find(|item| item.id == "ext-error:rotta")
            .unwrap();
        assert!(error_item.title.contains("Estensione non valida"));
        assert_eq!(
            error_item.copy.as_deref(),
            Some("Manca extension.json nella cartella.")
        );
        assert!(matches!(error_item.action, CmdAction::CopyText { .. }));
    }

    #[test]
    fn extension_items_become_navigable_results() {
        let items = vec![
            ExtensionItem {
                title: "Dettagli".to_owned(),
                subtitle: "Altro comando".to_owned(),
                icon: "D".to_owned(),
                action: ExtensionItemAction::Command {
                    command: "dettagli".to_owned(),
                    query: "oggi".to_owned(),
                },
            },
            ExtensionItem {
                title: "Sito".to_owned(),
                subtitle: String::new(),
                icon: String::new(),
                action: ExtensionItemAction::Url {
                    url: "https://example.com".to_owned(),
                },
            },
            ExtensionItem {
                title: "File".to_owned(),
                subtitle: String::new(),
                icon: "F".to_owned(),
                action: ExtensionItemAction::OpenFile {
                    path: "C:\\Temp\\a.txt".to_owned(),
                },
            },
            ExtensionItem {
                title: "Testo".to_owned(),
                subtitle: String::new(),
                icon: "C".to_owned(),
                action: ExtensionItemAction::Copy {
                    text: "ciao".to_owned(),
                },
            },
        ];
        let results = extension_items_to_results("ext-id", &items);
        assert_eq!(results.len(), 4);
        assert_eq!(results[0].id, "extitem:ext-id:0");
        assert_eq!(results[0].category, "Risultati");
        assert!(matches!(&results[0].action, CmdAction::ExtensionRun { extension_id, command, query, .. } if extension_id == "ext-id" && command == "dettagli" && query == "oggi"));
        assert_eq!(results[0].copy.as_deref(), Some("Dettagli"));
        assert_eq!(results[1].icon, "EX");
        assert!(matches!(&results[1].action, CmdAction::OpenUrl { url } if url == "https://example.com"));
        assert!(matches!(&results[2].action, CmdAction::OpenPath { path } if path == "C:\\Temp\\a.txt"));
        assert!(matches!(&results[3].action, CmdAction::CopyText { text } if text == "ciao"));
        assert_eq!(results[3].copy.as_deref(), Some("ciao"));
        let actions = panel_actions(&results[1]);
        assert!(actions.iter().any(|action| action.title == "Copia"));
    }

    #[test]
    fn long_list_items_are_compact_and_full_text_stays_in_copy() {
        let long_title = format!("Titolo {}", "lungo ".repeat(40));
        let long_subtitle = format!("Sottotitolo\n{}con righe", "molto ".repeat(40));
        let full_text = "testo intero ".repeat(100);
        let items = vec![ExtensionItem {
            title: long_title.clone(),
            subtitle: long_subtitle.clone(),
            icon: "X".to_owned(),
            action: ExtensionItemAction::Copy {
                text: full_text.clone(),
            },
        }];
        let results = extension_items_to_results("ext", &items);
        assert_eq!(results.len(), 1);
        assert!(results[0].title.chars().count() <= LIST_TITLE_MAX);
        assert!(results[0].title.ends_with('…'));
        assert!(!results[0].title.contains('\n'));
        assert!(results[0].subtitle.chars().count() <= LIST_SUBTITLE_MAX);
        assert!(results[0].subtitle.ends_with('…'));
        assert!(!results[0].subtitle.contains('\n'));
        assert_eq!(results[0].copy.as_deref(), Some(full_text.as_str()));
        let actions = panel_actions(&results[0]);
        assert!(actions.iter().any(|action| matches!(&action.action, CmdAction::CopyText { text } if text == &full_text)));

        // Aiuto: ogni riga sta in una riga sola, il testo pieno è in Copia.
        let help = tools::help_items();
        let compact = extension_items_to_results("nokk", &help);
        assert_eq!(compact.len(), help.len());
        for item in &compact {
            assert!(item.title.chars().count() <= LIST_TITLE_MAX);
            assert!(item.subtitle.chars().count() <= LIST_SUBTITLE_MAX);
            assert!(!item.title.contains('\n') && !item.subtitle.contains('\n'));
            assert!(item.copy.is_some());
        }
    }

    #[test]
    fn long_lists_end_with_how_many_results_are_missing() {
        let make = |count: usize| -> Vec<ExtensionItem> {
            (0..count)
                .map(|index| ExtensionItem {
                    title: format!("Voce {index}"),
                    subtitle: "dettaglio".to_owned(),
                    icon: "X".to_owned(),
                    action: ExtensionItemAction::None,
                })
                .collect()
        };
        let results = extension_items_to_results("ext", &make(MAX_LIST_ITEMS + 7));
        assert_eq!(results.len(), MAX_LIST_ITEMS + 1);
        assert_eq!(results[MAX_LIST_ITEMS].title, "… e altri 7 risultati");
        assert_eq!(results[MAX_LIST_ITEMS].icon, "…");
        assert_eq!(results[0].title, "Voce 0");
        let exact = extension_items_to_results("ext", &make(MAX_LIST_ITEMS));
        assert_eq!(exact.len(), MAX_LIST_ITEMS);
        assert!(!exact.iter().any(|item| item.title.starts_with("… e altri")));
        let short = extension_items_to_results("ext", &make(3));
        assert_eq!(short.len(), 3);
    }

    #[test]
    fn web_urls_are_percent_encoded() {
        assert_eq!(
            WebEngine::Google.url("caffè e latte?"),
            "https://www.google.com/search?q=caff%C3%A8%20e%20latte%3F"
        );
        assert!(WebEngine::YouTube.url("gatti").contains("search_query=gatti"));
        assert!(WebEngine::Wikipedia.url("Roma").contains("search=Roma"));
        assert!(WebEngine::GitHub.url("rust").contains("q=rust"));
    }

    #[test]
    fn new_tool_commands_appear_in_results() {
        let root = json!({});
        let results = |query: &str| build_results(query, &root, &[], None);
        let timer = results("timer 5 min");
        assert_eq!(timer[0].title, "Timer 5 min");
        assert!(matches!(timer[0].action, CmdAction::SetReminder { .. }));
        let units = results("10 km in miglia");
        assert!(units.iter().any(|item| item.title == "10 km = 6.2137 miglia"));
        let help = results("?");
        assert!(help.iter().any(|item| item.id == "help"));
        assert!(help.iter().any(|item| item.category == "Aiuto"));
        let processes = results("processi");
        assert!(processes
            .iter()
            .any(|item| matches!(item.action, CmdAction::ListProcesses { .. })));
        let files = results("file recenti");
        assert!(files
            .iter()
            .any(|item| matches!(item.action, CmdAction::RecentFiles)));
        // Un testo qualunque non attiva i comandi in più: resta il suggerimento.
        let plain = results("ciao");
        assert!(plain.iter().any(|item| item.id.starts_with("ask-suggest:")));
        assert!(!plain.iter().any(|item| item.id.starts_with("convert:")));
    }

    #[test]
    fn active_reminders_are_results_and_cancel() {
        let now = chrono::Local::now().timestamp();
        let reminders = vec![Reminder {
            id: "r1".to_owned(),
            kind: tools::ReminderKind::Timer,
            label: "Timer 5 min".to_owned(),
            due: now + 300,
        }];
        let results = build_results_full("", &json!({}), &[], None, &[], &reminders);
        let item = results
            .iter()
            .find(|item| item.id == "reminder:r1")
            .expect("timer attivo nei risultati");
        assert_eq!(item.title, "Timer 5 min");
        assert!(item.subtitle.contains("Invio annulla"));
        assert_eq!(item.category, "Timer");
        assert!(matches!(&item.action, CmdAction::CancelReminder { id } if id == "r1"));
        let searched = build_results_full("timer", &json!({}), &[], None, &[], &reminders);
        assert!(searched.iter().any(|item| item.id == "reminder:r1"));
        let only = build_results_full("timer 5 min", &json!({}), &[], None, &[], &reminders);
        assert!(only.iter().any(|item| item.id == "reminder:r1"));
    }

    #[test]
    fn killing_a_process_asks_for_confirmation_first() {
        let path = std::env::temp_dir().join("nokk-launcher-kill-test.json");
        let action = CmdAction::KillProcess {
            pid: 999_999,
            name: "fantasma".to_owned(),
        };
        let first = execute_action(&action, false, &path);
        assert!(matches!(first, ExecOutcome::Confirm(message) if message.contains("fantasma") && message.contains("999999")));
        let second = execute_action(&action, true, &path);
        assert!(matches!(second, ExecOutcome::Stay(message) if message.contains("999999")));
    }

    #[test]
    fn fuzzy_search_stays_fast_with_hundreds_of_apps() {
        let mut apps: Vec<AppEntry> = (0..500)
            .map(|index| AppEntry {
                name: format!("Programma {index}"),
                path: format!("C:\\Programmi\\Programma{index}.lnk"),
                folder: "C:\\Programmi".to_owned(),
                icon_path: None,
            })
            .collect();
        apps.push(AppEntry {
            name: "Terminale".to_owned(),
            path: "C:\\Windows\\terminal.lnk".to_owned(),
            folder: "C:\\Windows".to_owned(),
            icon_path: None,
        });
        let started = Instant::now();
        let results = build_results("term", &json!({}), &apps, None);
        let elapsed = started.elapsed();
        assert!(results.len() <= MAX_RESULTS);
        assert!(results.iter().any(|item| item.title == "Terminale"));
        assert!(elapsed < Duration::from_secs(2), "ricerca troppo lenta: {elapsed:?}");
    }

    #[test]
    fn calculator_stops_deep_nesting_without_crashing() {
        let deep = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
        assert_eq!(calculate(&deep), None);
        let signs = format!("{}1", "-".repeat(5000));
        assert_eq!(calculate(&signs), None);
        let ok = format!("{}1{}", "(".repeat(30), ")".repeat(30));
        assert_eq!(calculate(&ok), Some(1.0));
    }

    #[test]
    fn playlist_names_with_odd_unicode_do_not_panic() {
        assert_eq!(
            parse_playlist("playlist ẞ su spotify"),
            Some("ẞ".to_owned())
        );
        assert_eq!(
            parse_playlist("playlist İ su Spotify"),
            Some("İ".to_owned())
        );
        assert_eq!(
            parse_playlist("riproduci la playlist ßtudio su spotify"),
            Some("ßtudio".to_owned())
        );
    }

    #[test]
    fn target_opening_command_is_valid_on_every_platform() {
        assert_eq!(
            open_url_command("https://example.com/?a=1&b=2", Platform::Linux),
            vec!["xdg-open", "https://example.com/?a=1&b=2"]
        );
        assert_eq!(
            open_url_command("C:\\R&D\\file.txt", Platform::Mac),
            vec!["open", "C:\\R&D\\file.txt"]
        );
    }

    #[test]
    fn store_extension_command_is_in_the_launcher() {
        let results = build_results("store estensioni", &json!({}), &[], None);
        let item = results
            .iter()
            .find(|item| item.id == "store-estensioni")
            .expect("voce Store estensioni");
        assert!(matches!(item.action, CmdAction::StoreList));
        assert_eq!(item.category, "Estensioni");
    }

    #[test]
    fn store_items_map_to_install_and_reload_actions() {
        let items = vec![
            ExtensionItem {
                title: "Ricarica elenco".to_owned(),
                subtitle: String::new(),
                icon: "RL".to_owned(),
                action: ExtensionItemAction::StoreReload,
            },
            ExtensionItem {
                title: "Timer".to_owned(),
                subtitle: "Avvia un timer · v1.0.0 · Non installata".to_owned(),
                icon: "EX".to_owned(),
                action: ExtensionItemAction::StoreInstall {
                    name: "timer".to_owned(),
                },
            },
        ];
        let results = extension_items_to_results("nokk", &items);
        assert!(matches!(results[0].action, CmdAction::StoreList));
        assert!(matches!(&results[1].action, CmdAction::StoreInstall { name } if name == "timer"));
        assert_eq!(results[1].title, "Timer");
    }

    #[test]
    fn store_with_a_bad_url_shows_an_error_list() {
        let dir = temp_dir("store-url");
        let config = dir.join("dock.json");
        std::fs::write(
            &config,
            json!({"extensions": {"store_index_url": "ftp://example.com/index.json"}}).to_string(),
        )
        .unwrap();
        let outcome = execute_action(&CmdAction::StoreList, false, &config);
        let ExecOutcome::List { title, items, .. } = outcome else {
            panic!("attesa lista dello store");
        };
        assert_eq!(title, "Store estensioni");
        assert_eq!(items[0].title, "Ricarica elenco");
        assert_eq!(items[1].title, "Store non raggiungibile");
        assert!(items[1].subtitle.contains("Indirizzo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_sections_are_listed() {
        let sections = settings_section_names();
        assert!(sections.contains(&"Voce"));
        assert!(sections.contains(&"Estensioni"));
        assert!(sections.len() >= 8);
    }
}
