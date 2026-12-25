//! «Ricevuti»: note, link e file mandati da altri utenti NOKK con il bot
//! Telegram (modulo `telegram_transfer.py` del server NOKK).
//!
//! Il server salva le cose ricevute in `ricevuti.json` accanto alla propria
//! configurazione (o in `users/<nome>/ricevuti.json` per gli altri profili):
//! ogni voce ha `id`, `from`, `kind`, `text`, `file_name`, `size` e `date`.
//! La dock guarda la data di modifica di quel file ogni 5 secondi, legge solo
//! quando cambia e confronta le voci con `ricevuti-visti.json` accanto a
//! `dock.json`: così una voce avvisa una volta sola, anche dopo un riavvio.
//!
//! Qui c'è solo la logica, senza interfaccia: si prova con `cargo test`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

/// File letto di norma accanto a `dock.json` (o alla configurazione di NOKK).
pub const RECEIVED_FILE: &str = "ricevuti.json";
/// File dei visti, sempre accanto a `dock.json`.
pub const SEEN_FILE: &str = "ricevuti-visti.json";
/// Chiave in `dock.json` per indicare dove sta `ricevuti.json`.
pub const CONFIG_KEY: &str = "ricevuti_path";
/// Ogni quanto guardare la data di modifica del file (non più spesso di così).
pub const WATCH_INTERVAL: Duration = Duration::from_secs(5);
/// Quante voci viste si ricordano nel file dei visti.
pub const SEEN_LIMIT: usize = 500;
/// Quante notifiche di sistema al massimo per un solo giro.
const NOTIFY_LIMIT: usize = 5;

// ---------------------------------------------------------------- dati

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ReceivedItem {
    pub id: String,
    /// Chi ha mandato la cosa (nome dell'utente NOKK).
    pub from: String,
    /// `file`, `foto`, `link` o `testo`.
    pub kind: String,
    pub text: String,
    pub file_name: String,
    pub size: u64,
    /// Data ISO del server, per esempio `2026-12-25T16:08:00`.
    pub date: String,
    /// Percorso locale del file, se la voce lo indica (`path`/`file_path`).
    pub path: String,
}

impl ReceivedItem {
    /// Identità stabile della voce: l'`id` del server, oppure un'impronta dei
    /// campi se manca (per esempio in una voce creata a mano).
    pub fn key(&self) -> String {
        if !self.id.trim().is_empty() {
            return self.id.trim().to_owned();
        }
        let joined = format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.from, self.kind, self.text, self.file_name, self.size, self.date, self.path
        );
        format!("h:{:016x}", fnv1a(joined.as_bytes()))
    }

    pub fn sender(&self) -> String {
        let name = self.from.trim();
        if name.is_empty() {
            "Sconosciuto".to_owned()
        } else {
            name.to_owned()
        }
    }

    /// Tipo leggibile: «File», «Foto», «Link», «Nota».
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "file" => "File",
            "foto" => "Foto",
            "link" => "Link",
            _ => "Nota",
        }
    }

    /// Due lettere per la piastrella del launcher.
    pub fn kind_icon(&self) -> &'static str {
        match self.kind.as_str() {
            "file" => "FL",
            "foto" => "FO",
            "link" => "LK",
            _ => "NT",
        }
    }

    pub fn is_file(&self) -> bool {
        self.kind == "file" || self.kind == "foto"
    }

    /// Titolo breve: nome del file, link o prima riga del testo.
    pub fn headline(&self) -> String {
        if self.is_file() {
            let name = self.file_name.trim();
            return if name.is_empty() {
                if self.kind == "foto" {
                    "Foto".to_owned()
                } else {
                    "File".to_owned()
                }
            } else {
                name.to_owned()
            };
        }
        short_text(&self.text, 80)
    }

    /// Testo su una riga senza spazi doppi, al massimo `max` caratteri.
    pub fn summary(&self, max: usize) -> String {
        if self.is_file() {
            let mut parts: Vec<String> = Vec::new();
            if self.size > 0 {
                parts.push(crate::data::bytes_text(self.size));
            }
            let caption = one_line(&self.text);
            if !caption.is_empty() {
                parts.push(caption);
            }
            return short_text(&parts.join(" · "), max);
        }
        short_text(&self.text, max)
    }

    /// Riga per la scheda e il launcher: tipo, mittente e data.
    pub fn meta_line(&self) -> String {
        let mut parts = vec![
            self.kind_label().to_owned(),
            format!("da {}", self.sender()),
        ];
        let date = date_text(&self.date);
        if !date.is_empty() {
            parts.push(date);
        }
        parts.join(" · ")
    }

    /// Testo della notifica: «📨 Franz ti ha mandato un file: nome.pdf»
    /// oppure «📨 Franz: testo breve».
    pub fn announce(&self) -> String {
        let sender = self.sender();
        if self.is_file() {
            let what = if self.kind == "foto" { "una foto" } else { "un file" };
            let name = {
                let name = self.file_name.trim();
                if name.is_empty() {
                    "senza nome"
                } else {
                    name
                }
            };
            return format!("📨 {sender} ti ha mandato {what}: {name}");
        }
        let text = short_text(&self.text, 80);
        if text.is_empty() {
            format!("📨 {sender}: {}", self.kind_label().to_lowercase())
        } else {
            format!("📨 {sender}: {text}")
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short_text(text: &str, max: usize) -> String {
    let flat = one_line(text);
    if flat.chars().count() <= max {
        return flat;
    }
    let kept: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// «2026-12-25T16:08:00» → «2026-12-25 16:08».
pub fn date_text(date: &str) -> String {
    let clean = date.trim().trim_end_matches('Z');
    let clean = clean.split(['+', '.']).next().unwrap_or(clean);
    let clean = clean.replace('T', " ");
    let kept: String = clean.chars().take(16).collect();
    kept.trim().to_owned()
}

fn text_field(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(Value::as_str) {
            return text.trim().to_owned();
        }
    }
    String::new()
}

fn normalize_kind(text: &str, has_file: bool) -> String {
    match text.trim().to_ascii_lowercase().as_str() {
        "file" | "documento" | "document" | "allegato" => "file".to_owned(),
        "foto" | "photo" | "immagine" | "image" => "foto".to_owned(),
        "link" | "url" | "collegamento" => "link".to_owned(),
        "testo" | "text" | "nota" | "note" => {
            if has_file {
                "file".to_owned()
            } else {
                "testo".to_owned()
            }
        }
        "" => {
            if has_file {
                "file".to_owned()
            } else {
                "testo".to_owned()
            }
        }
        _ => "testo".to_owned(),
    }
}

/// Legge l'elenco delle voci da un JSON già letto: accetta sia `{"items":[…]}`.
/// sia un semplice elenco `[…]` (come `load_received` del server). Le voci che
/// non sono oggetti si saltano.
pub fn parse_items(payload: &Value) -> Vec<ReceivedItem> {
    let items = match payload {
        Value::Array(items) => items,
        _ => match payload.get("items") {
            Some(Value::Array(items)) => items,
            _ => return Vec::new(),
        },
    };
    items
        .iter()
        .filter(|item| item.is_object())
        .map(|item| {
            let file_name = text_field(item, &["file_name", "filename", "file"]);
            let kind = normalize_kind(
                &text_field(item, &["kind", "type", "tipo"]),
                !file_name.is_empty(),
            );
            let size = item
                .get("size")
                .and_then(|value| {
                    value
                        .as_u64()
                        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                })
                .unwrap_or(0);
            ReceivedItem {
                id: text_field(item, &["id"]),
                from: text_field(item, &["from", "sender", "mittente"]),
                kind,
                text: text_field(item, &["text", "message", "testo"]),
                file_name,
                size,
                date: text_field(item, &["date", "time", "timestamp", "data"]),
                path: text_field(item, &["path", "file_path", "local_path"]),
            }
        })
        .collect()
}

/// Legge `ricevuti.json`. File assente, illeggibile o corrotto: nessuna voce,
/// nessun errore.
pub fn load_items(path: &Path) -> Vec<ReceivedItem> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Value>(text) {
        Ok(payload) => parse_items(&payload),
        Err(_) => Vec::new(),
    }
}

// ---------------------------------------------------------------- configurazione

/// Percorso di `ricevuti.json`: `nokk.ricevuti_path` in `dock.json`, oppure
/// `ricevuti.json` accanto a `dock.json`. Se il valore è una cartella (o
/// finisce con una barra) si usa `<cartella>/ricevuti.json`; un percorso
/// relativo parte dalla cartella di `dock.json`. `~` vale la cartella utente.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceivedConfig {
    pub path: PathBuf,
}

impl ReceivedConfig {
    pub fn from_root(root: &Value, config_path: &Path) -> Self {
        let base = config_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let raw = root
            .get("nokk")
            .and_then(|nokk| nokk.get(CONFIG_KEY))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let path = if raw.is_empty() {
            base.join(RECEIVED_FILE)
        } else {
            let looks_like_dir = raw.ends_with('/') || raw.ends_with('\\');
            let expanded = expand_tilde(raw);
            let candidate = PathBuf::from(&expanded);
            let candidate = if candidate.is_absolute() {
                candidate
            } else {
                base.join(candidate)
            };
            if looks_like_dir || candidate.is_dir() {
                candidate.join(RECEIVED_FILE)
            } else {
                candidate
            }
        };
        Self { path }
    }
}

fn expand_tilde(text: &str) -> String {
    if text == "~" {
        return home_dir().unwrap_or_else(|| text.to_owned());
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        if let Some(home) = home_dir() {
            return format!("{}/{}", home.trim_end_matches(['/', '\\']), rest);
        }
    }
    text.to_owned()
}

fn home_dir() -> Option<String> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// File dei visti: sempre accanto a `dock.json`.
pub fn seen_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name(SEEN_FILE)
}

// ---------------------------------------------------------------- visti

/// Legge `ricevuti-visti.json`: chiavi delle voci già avvisate. File assente
/// o rotto: elenco vuoto (le voci presenti avvisano una volta).
pub fn load_seen(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(payload) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let list = match &payload {
        Value::Array(list) => list,
        _ => match payload.get("seen") {
            Some(Value::Array(list)) => list,
            _ => return Vec::new(),
        },
    };
    let mut seen: Vec<String> = Vec::new();
    for value in list {
        if let Some(text) = value.as_str() {
            let text = text.trim();
            if !text.is_empty() && !seen.iter().any(|entry| entry == text) {
                seen.push(text.to_owned());
            }
        }
    }
    seen
}

/// Scrive le chiavi viste, tenendo le ultime `SEEN_LIMIT`.
pub fn save_seen(path: &Path, seen: &[String]) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut unique: Vec<String> = Vec::new();
    for key in seen {
        let key = key.trim();
        if !key.is_empty() && !unique.iter().any(|entry| entry == key) {
            unique.push(key.to_owned());
        }
    }
    let start = unique.len().saturating_sub(SEEN_LIMIT);
    let payload = json!({
        "version": 1,
        "seen": unique[start..].to_vec(),
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(mut text) => {
            text.push('\n');
            std::fs::write(path, text).is_ok()
        }
        Err(_) => false,
    }
}

/// Voci il cui `key()` non è ancora nei visti.
pub fn new_items(items: &[ReceivedItem], seen: &[String]) -> Vec<ReceivedItem> {
    let known: HashSet<&str> = seen.iter().map(String::as_str).collect();
    items
        .iter()
        .filter(|item| !known.contains(item.key().as_str()))
        .cloned()
        .collect()
}

fn add_keys(seen: &mut Vec<String>, items: &[ReceivedItem]) {
    for item in items {
        let key = item.key();
        if !seen.iter().any(|entry| entry == &key) {
            seen.push(key);
        }
    }
    if seen.len() > SEEN_LIMIT {
        let drop = seen.len() - SEEN_LIMIT;
        seen.drain(..drop);
    }
}

/// Restituisce le voci nuove e segna tutte quelle presenti come viste, così
/// un riavvio non ripete le notifiche.
pub fn take_new(seen_path: &Path, items: &[ReceivedItem]) -> Vec<ReceivedItem> {
    let mut seen = load_seen(seen_path);
    let fresh = new_items(items, &seen);
    if fresh.is_empty() && items.iter().all(|item| seen.contains(&item.key())) {
        return fresh;
    }
    add_keys(&mut seen, items);
    save_seen(seen_path, &seen);
    fresh
}

/// «Segna come letti»: segna tutte le voci presenti come viste.
pub fn mark_all_read(seen_path: &Path, items: &[ReceivedItem]) -> bool {
    let mut seen = load_seen(seen_path);
    add_keys(&mut seen, items);
    save_seen(seen_path, &seen)
}

// ---------------------------------------------------------------- azione

#[derive(Clone, Debug, PartialEq)]
pub enum ReceivedAction {
    /// Apre un file locale con il programma predefinito.
    OpenPath(String),
    /// Apre un link nel browser.
    OpenUrl(String),
    /// Copia un testo negli appunti.
    CopyText(String),
}

/// Cosa succede premendo una voce. I file si aprono se sono salvati su questo
/// PC (`path` nella voce, oppure accanto a `ricevuti.json`, in `ricevuti/` o
/// `files/`); se no si copia il nome del file. I link si aprono nel browser.
/// Le note si copiano.
pub fn action_for(item: &ReceivedItem, data_path: &Path) -> ReceivedAction {
    let base = data_path.parent().unwrap_or_else(|| Path::new("."));
    if item.is_file() {
        if let Some(path) = local_file(item, base) {
            return ReceivedAction::OpenPath(path.to_string_lossy().to_string());
        }
        let name = item.file_name.trim();
        return ReceivedAction::CopyText(if name.is_empty() {
            item.text.clone()
        } else {
            name.to_owned()
        });
    }
    if item.kind == "link" {
        let url = item.text.trim();
        if !url.is_empty() {
            return ReceivedAction::OpenUrl(url.to_owned());
        }
        return ReceivedAction::CopyText(item.file_name.clone());
    }
    ReceivedAction::CopyText(item.text.clone())
}

fn local_file(item: &ReceivedItem, base: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let own = item.path.trim();
    if !own.is_empty() {
        let path = PathBuf::from(own);
        candidates.push(if path.is_absolute() {
            path
        } else {
            // Unisce i pezzi uno alla volta: anche se `path` usa «/», il
            // risultato usa il separatore di questo sistema.
            path.components()
                .fold(base.to_path_buf(), |joined, part| joined.join(part))
        });
    }
    let name = item.file_name.trim();
    if !name.is_empty() {
        candidates.push(base.join(name));
        candidates.push(base.join("ricevuti").join(name));
        candidates.push(base.join("files").join(name));
    }
    candidates.into_iter().find(|path| path.is_file())
}

// ---------------------------------------------------------------- controllo

/// Esito di un giro del controllo: l'elenco completo e le voci nuove.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReceivedEvent {
    pub items: Vec<ReceivedItem>,
    pub new: Vec<ReceivedItem>,
}

/// Un giro di controllo senza thread: legge il file, calcola le voci nuove,
/// aggiorna i visti. Lo usano il thread e i test.
pub fn check_once(data_path: &Path, seen_path: &Path) -> ReceivedEvent {
    let items = load_items(data_path);
    if items.is_empty() {
        return ReceivedEvent {
            items,
            new: Vec::new(),
        };
    }
    let new = take_new(seen_path, &items);
    ReceivedEvent { items, new }
}

/// Thread leggero: guarda la data di modifica di `ricevuti.json` ogni 5
/// secondi e legge il file solo quando cambia (o la prima volta). Le voci
/// nuove mandano la notifica di sistema e un evento all'interfaccia.
pub fn spawn_watch(data_path: PathBuf, seen_path: PathBuf, tx: Sender<ReceivedEvent>) {
    let _ = std::thread::Builder::new()
        .name("nokk-ricevuti".to_owned())
        .spawn(move || {
            let mut last_mtime: Option<Option<SystemTime>> = None;
            loop {
                let mtime = std::fs::metadata(&data_path)
                    .and_then(|meta| meta.modified())
                    .ok();
                if last_mtime != Some(mtime) {
                    last_mtime = Some(mtime);
                    let event = if mtime.is_some() {
                        let event = check_once(&data_path, &seen_path);
                        let skip = event.new.len().saturating_sub(NOTIFY_LIMIT);
                        for item in event.new.iter().skip(skip) {
                            crate::tools::notify("NOKK · Ricevuti", &item.announce());
                        }
                        event
                    } else {
                        ReceivedEvent::default()
                    };
                    let _ = tx.send(event);
                }
                std::thread::sleep(WATCH_INTERVAL);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nokk-ricevuti-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn sample_item(id: &str, kind: &str) -> ReceivedItem {
        ReceivedItem {
            id: id.to_owned(),
            from: "Franz".to_owned(),
            kind: kind.to_owned(),
            text: match kind {
                "link" => "https://example.com/nota".to_owned(),
                "file" | "foto" => "Guarda questo".to_owned(),
                _ => "Ciao, questa è una nota".to_owned(),
            },
            file_name: if kind == "file" {
                "nome.pdf".to_owned()
            } else if kind == "foto" {
                "foto-123456.jpg".to_owned()
            } else {
                String::new()
            },
            size: if kind == "file" { 2048 } else { 0 },
            date: "2026-12-25T16:08:00".to_owned(),
            path: String::new(),
        }
    }

    #[test]
    fn server_payload_is_parsed_with_every_kind() {
        let payload = json!({
            "version": 1,
            "items": [
                {
                    "id": "a1",
                    "from": "Franz",
                    "kind": "file",
                    "text": "Ecco il documento",
                    "file_name": "nome.pdf",
                    "size": 4096,
                    "date": "2026-12-25T16:08:00"
                },
                {
                    "id": "a2",
                    "from": "Anna",
                    "kind": "link",
                    "text": "https://example.com",
                    "file_name": "",
                    "size": 0,
                    "date": "2026-12-25T16:09:00"
                },
                {
                    "id": "a3",
                    "from": "Luca",
                    "kind": "testo",
                    "text": "Solo una nota",
                    "file_name": "",
                    "size": 0,
                    "date": "2026-12-25T16:10:00"
                },
                {
                    "id": "a4",
                    "from": "Sara",
                    "kind": "foto",
                    "text": "Una foto",
                    "file_name": "foto-abcdef.jpg",
                    "size": 1234,
                    "date": "2026-12-25T16:11:00"
                },
                "rotta",
                42
            ]
        });
        let items = parse_items(&payload);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].kind, "file");
        assert_eq!(items[0].file_name, "nome.pdf");
        assert_eq!(items[0].size, 4096);
        assert_eq!(items[0].date, "2026-12-25T16:08:00");
        assert_eq!(items[0].kind_label(), "File");
        assert_eq!(items[1].kind, "link");
        assert_eq!(items[2].kind, "testo");
        assert_eq!(items[3].kind, "foto");
        // Anche un semplice elenco e i nomi alternativi dei campi.
        let list = parse_items(&json!([
            {"sender": "Franz", "type": "url", "message": "https://example.com", "data": "2026-12-25"}
        ]));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].from, "Franz");
        assert_eq!(list[0].kind, "link");
        assert_eq!(list[0].text, "https://example.com");
        // Se manca il tipo ma c'è il nome file, è un file.
        let guessed = parse_items(&json!([{"from": "Franz", "file_name": "x.txt"}]));
        assert_eq!(guessed[0].kind, "file");
    }

    #[test]
    fn missing_or_broken_file_gives_no_items_and_no_error() {
        let dir = temp_dir("broken");
        let missing = dir.join("manca.json");
        assert!(load_items(&missing).is_empty());
        assert!(load_seen(&missing).is_empty());
        let broken = dir.join("rotto.json");
        std::fs::write(&broken, "{ questo non è json").unwrap();
        assert!(load_items(&broken).is_empty());
        assert!(load_seen(&broken).is_empty());
        let wrong = dir.join("sbagliato.json");
        std::fs::write(&wrong, r#"{"items": "non è un elenco"}"#).unwrap();
        assert!(load_items(&wrong).is_empty());
        // File vuoto: nessuna voce.
        std::fs::write(&broken, "").unwrap();
        assert!(load_items(&broken).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_file_or_directory_path_is_configurable() {
        let dir = temp_dir("config");
        let config_path = dir.join("dock.json");
        // Senza chiave: ricevuti.json accanto a dock.json.
        let default = ReceivedConfig::from_root(&json!({}), &config_path);
        assert_eq!(default.path, dir.join("ricevuti.json"));
        // Percorso esplicito a un file.
        let explicit = dir.join("altro").join("miei.json");
        let config = ReceivedConfig::from_root(
            &json!({"nokk": {"ricevuti_path": explicit.to_string_lossy()}}),
            &config_path,
        );
        assert_eq!(config.path, explicit);
        // Cartella di NOKK: si aggiunge ricevuti.json.
        let nokk_dir = dir.join("nokk");
        std::fs::create_dir_all(&nokk_dir).unwrap();
        let config = ReceivedConfig::from_root(
            &json!({"nokk": {"ricevuti_path": nokk_dir.to_string_lossy()}}),
            &config_path,
        );
        assert_eq!(config.path, nokk_dir.join("ricevuti.json"));
        // Cartella che non esiste ancora ma finisce con la barra.
        let config = ReceivedConfig::from_root(
            &json!({"nokk": {"ricevuti_path": "altra/"}}),
            &config_path,
        );
        assert_eq!(config.path, dir.join("altra").join("ricevuti.json"));
        // Percorso relativo: parte dalla cartella di dock.json.
        let config = ReceivedConfig::from_root(
            &json!({"nokk": {"ricevuti_path": "condivisi/ricevuti.json"}}),
            &config_path,
        );
        assert_eq!(config.path, dir.join("condivisi").join("ricevuti.json"));
        // Valore vuoto o non testo: default.
        assert_eq!(
            ReceivedConfig::from_root(&json!({"nokk": {"ricevuti_path": "  "}}), &config_path).path,
            dir.join("ricevuti.json")
        );
        assert_eq!(
            ReceivedConfig::from_root(&json!({"nokk": {"ricevuti_path": 7}}), &config_path).path,
            dir.join("ricevuti.json")
        );
        // Visti: sempre accanto a dock.json.
        assert_eq!(seen_path(&config_path), dir.join("ricevuti-visti.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_new_items_are_reported_even_after_a_restart() {
        let dir = temp_dir("new");
        let data = dir.join("ricevuti.json");
        let seen = dir.join("ricevuti-visti.json");
        let write = |items: Vec<ReceivedItem>| {
            let payload: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "id": item.id,
                        "from": item.from,
                        "kind": item.kind,
                        "text": item.text,
                        "file_name": item.file_name,
                        "size": item.size,
                        "date": item.date,
                    })
                })
                .collect();
            std::fs::write(&data, serde_json::to_string(&payload).unwrap()).unwrap();
        };
        // Il file non c'è ancora: nessun evento.
        assert_eq!(check_once(&data, &seen), ReceivedEvent::default());
        assert!(!seen.exists());
        // Due voci: entrambe nuove.
        write(vec![sample_item("a1", "testo"), sample_item("a2", "file")]);
        let first = check_once(&data, &seen);
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.new.len(), 2);
        assert_eq!(first.new[0].id, "a1");
        // Subito dopo: nessuna nuova.
        let again = check_once(&data, &seen);
        assert_eq!(again.items.len(), 2);
        assert!(again.new.is_empty());
        // Arriva una terza voce: solo lei è nuova.
        write(vec![
            sample_item("a1", "testo"),
            sample_item("a2", "file"),
            sample_item("a3", "link"),
        ]);
        let third = check_once(&data, &seen);
        assert_eq!(third.items.len(), 3);
        assert_eq!(third.new.len(), 1);
        assert_eq!(third.new[0].id, "a3");
        // Dopo un riavvio (nessuno stato in memoria): resta nuova solo lei se
        // non è stata segnata, ma il controllo l'ha già segnata.
        let saved = load_seen(&seen);
        assert!(saved.contains(&"a1".to_owned()));
        assert!(saved.contains(&"a3".to_owned()));
        // Una voce senza id si riconosce dai campi.
        let manual_path = dir.join("a-mano.json");
        std::fs::write(
            &manual_path,
            r#"{"version":1,"items":[{"from":"Franz","kind":"testo","text":"fatta a mano","date":"2026-12-25T17:00:00"}]}"#,
        )
        .unwrap();
        let manual_event = check_once(&manual_path, &seen);
        assert_eq!(manual_event.new.len(), 1);
        assert!(check_once(&manual_path, &seen).new.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mark_all_read_writes_the_seen_file() {
        let dir = temp_dir("read");
        let seen = dir.join("ricevuti-visti.json");
        let items = vec![sample_item("a1", "testo"), sample_item("a2", "link")];
        assert!(new_items(&items, &load_seen(&seen)).len() == 2);
        assert!(mark_all_read(&seen, &items));
        let saved = load_seen(&seen);
        assert_eq!(saved, vec!["a1".to_owned(), "a2".to_owned()]);
        assert!(new_items(&items, &saved).is_empty());
        // Save con duplicati: restano una volta sola.
        assert!(save_seen(&seen, &["x".to_owned(), "x".to_owned(), " y ".to_owned()]));
        assert_eq!(load_seen(&seen), vec!["x".to_owned(), "y".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notifications_say_sender_and_content() {
        let file = sample_item("a1", "file");
        assert_eq!(file.announce(), "📨 Franz ti ha mandato un file: nome.pdf");
        let photo = sample_item("a2", "foto");
        assert_eq!(
            photo.announce(),
            "📨 Franz ti ha mandato una foto: foto-123456.jpg"
        );
        let link = sample_item("a3", "link");
        assert_eq!(link.announce(), "📨 Franz: https://example.com/nota");
        let note = sample_item("a4", "testo");
        assert_eq!(note.announce(), "📨 Franz: Ciao, questa è una nota");
        let mut long = note.clone();
        long.text = "parola ".repeat(40);
        let text = long.announce();
        assert!(text.ends_with('…'), "{text}");
        assert!(text.chars().count() < 110, "{text}");
        let mut anonymous = note.clone();
        anonymous.from.clear();
        assert_eq!(anonymous.announce(), "📨 Sconosciuto: Ciao, questa è una nota");
        // Riga di elenco: tipo, mittente, data.
        assert_eq!(file.meta_line(), "File · da Franz · 2026-12-25 16:08");
        assert_eq!(file.headline(), "nome.pdf");
        assert_eq!(file.summary(80), "2,0 KB · Guarda questo");
        assert_eq!(link.headline(), "https://example.com/nota");
        assert_eq!(date_text("2026-12-25T16:08:00.123+02:00"), "2026-12-25 16:08");
    }

    #[test]
    fn actions_open_files_links_or_copy_text() {
        let dir = temp_dir("actions");
        let data = dir.join("ricevuti.json");
        let mut file = sample_item("a1", "file");
        // Senza file locale: si copia il nome.
        assert_eq!(
            action_for(&file, &data),
            ReceivedAction::CopyText("nome.pdf".to_owned())
        );
        // Accanto a ricevuti.json: si apre con il programma predefinito.
        let local = dir.join("nome.pdf");
        std::fs::write(&local, b"%PDF-1.4").unwrap();
        assert_eq!(
            action_for(&file, &data),
            ReceivedAction::OpenPath(local.to_string_lossy().to_string())
        );
        // Anche in una sottocartella ricevuti/ o con un percorso esplicito.
        let _ = std::fs::remove_file(&local);
        std::fs::create_dir_all(dir.join("ricevuti")).unwrap();
        let sub = dir.join("ricevuti").join("nome.pdf");
        std::fs::write(&sub, b"%PDF-1.4").unwrap();
        assert_eq!(
            action_for(&file, &data),
            ReceivedAction::OpenPath(sub.to_string_lossy().to_string())
        );
        file.path = "altrove/doc.pdf".to_owned();
        std::fs::create_dir_all(dir.join("altrove")).unwrap();
        let own = dir.join("altrove").join("doc.pdf");
        std::fs::write(&own, b"%PDF-1.4").unwrap();
        assert_eq!(
            action_for(&file, &data),
            ReceivedAction::OpenPath(own.to_string_lossy().to_string())
        );
        // Link nel browser, nota negli appunti.
        let link = sample_item("a2", "link");
        assert_eq!(
            action_for(&link, &data),
            ReceivedAction::OpenUrl("https://example.com/nota".to_owned())
        );
        let note = sample_item("a3", "testo");
        assert_eq!(
            action_for(&note, &data),
            ReceivedAction::CopyText("Ciao, questa è una nota".to_owned())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seen_list_stays_bounded_and_deduplicated() {
        let dir = temp_dir("limit");
        let seen = dir.join("ricevuti-visti.json");
        let keys: Vec<String> = (0..SEEN_LIMIT + 20).map(|index| format!("k{index}")).collect();
        assert!(save_seen(&seen, &keys));
        let loaded = load_seen(&seen);
        assert_eq!(loaded.len(), SEEN_LIMIT);
        assert_eq!(loaded[0], "k20");
        assert_eq!(loaded[SEEN_LIMIT - 1], format!("k{}", SEEN_LIMIT + 19));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_interval_is_five_seconds() {
        assert_eq!(WATCH_INTERVAL, Duration::from_secs(5));
    }
}
