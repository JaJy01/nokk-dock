//! Store delle estensioni del launcher: legge `index.json` da GitHub e
//! scarica le cartelle in `<cartelle estensioni>/<nome>/`.
//!
//! Le funzioni di download accettano un fetcher iniettabile, così i test
//! funzionano senza rete. Tutto quello che arriva dallo store viene validato
//! prima di scrivere nella cartella delle estensioni.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::extensions::{self, ExtensionItem, ExtensionItemAction};

pub const DEFAULT_STORE_URL: &str =
    "https://raw.githubusercontent.com/JaJy01/nokk-extensions/main/index.json";
pub const STORE_SECTION: &str = "extensions";
const INDEX_TIMEOUT_SECONDS: u64 = 15;
const FILE_TIMEOUT_SECONDS: u64 = 20;
const MAX_INDEX_BYTES: usize = 512 * 1024;
const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 200;
const MAX_NAME_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreEntry {
    pub name: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub path: String,
    pub files: Vec<String>,
}

/// Indirizzo di `index.json`, da `extensions.store_index_url` in `dock.json`.
pub fn store_index_url(root: &Value) -> String {
    root.get(STORE_SECTION)
        .and_then(|section| section.get("store_index_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_STORE_URL)
        .to_owned()
}

pub fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name == "." || name == ".." {
        return false;
    }
    let mut chars = name.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_alphanumeric())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn clean_text(value: &Value, field: &str, index: usize) -> Result<String, String> {
    let text = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("Voce {} dello store: manca «{field}».", index + 1))?;
    if text.chars().count() > 300 {
        return Err(format!("Voce {} dello store: «{field}» troppo lungo.", index + 1));
    }
    Ok(text.to_owned())
}

fn validate_files(value: &Value, name: &str) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("Estensione «{name}»: «files» deve essere una lista."))?;
    if items.is_empty() {
        return Err(format!("Estensione «{name}»: «files» è vuota."));
    }
    let mut files: Vec<String> = Vec::new();
    for item in items {
        let file = item
            .as_str()
            .map(str::trim)
            .filter(|file| !file.is_empty())
            .ok_or_else(|| format!("Estensione «{name}»: nome di file non valido."))?;
        if !is_valid_name(file) || file.chars().count() > 120 {
            return Err(format!(
                "Estensione «{name}»: il file «{file}» non è un nome semplice valido."
            ));
        }
        if files.iter().any(|existing| existing == file) {
            return Err(format!("Estensione «{name}»: file ripetuto «{file}»."));
        }
        files.push(file.to_owned());
    }
    if !files.iter().any(|file| file == "extension.json") {
        return Err(format!("Estensione «{name}»: manca extension.json in «files»."));
    }
    Ok(files)
}

/// Legge l'elenco dello store. Accetta una lista JSON oppure `{"extensions": [...]}`.
pub fn parse_index(text: &str) -> Result<Vec<StoreEntry>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value =
        serde_json::from_str(text).map_err(|_| "index.json non è JSON valido.".to_owned())?;
    let list = match &value {
        Value::Array(items) => items,
        Value::Object(object) => object
            .get("extensions")
            .and_then(Value::as_array)
            .ok_or_else(|| "index.json non contiene l'elenco «extensions».".to_owned())?,
        _ => return Err("index.json non è valido.".to_owned()),
    };
    if list.len() > MAX_ENTRIES {
        return Err(format!("index.json ha troppe voci (massimo {MAX_ENTRIES})."));
    }
    let mut entries: Vec<StoreEntry> = Vec::new();
    for (index, item) in list.iter().enumerate() {
        if !item.is_object() {
            return Err(format!("Voce {} dello store non valida.", index + 1));
        }
        let name = clean_text(&item["name"], "name", index)?;
        if !is_valid_name(&name) {
            return Err(format!("Voce {} dello store: nome «{name}» non valido.", index + 1));
        }
        if entries.iter().any(|entry| entry.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("Voce {} dello store: nome ripetuto «{name}».", index + 1));
        }
        let title = clean_text(&item["title"], "title", index)?;
        let description = clean_text(&item["description"], "description", index)?;
        let version = clean_text(&item["version"], "version", index)?;
        let author = clean_text(&item["author"], "author", index)?;
        let path = clean_text(&item["path"], "path", index)?;
        let expected_path = format!("extensions/{name}");
        if path != expected_path {
            return Err(format!(
                "Estensione «{name}»: «path» deve essere «{expected_path}»."
            ));
        }
        let files = validate_files(&item["files"], &name)?;
        entries.push(StoreEntry {
            name,
            title,
            description,
            version,
            author,
            path,
            files,
        });
    }
    Ok(entries)
}

fn check_http_url(url: &str) -> Result<(), String> {
    let text = url.trim();
    if !(text.starts_with("http://") || text.starts_with("https://"))
        || text.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        || text.len() > 2000
    {
        return Err("Indirizzo dello store non valido: serve un URL http:// o https://.".to_owned());
    }
    Ok(())
}

/// Cartella base per i file crudi, ricavata dall'indirizzo di `index.json`.
pub fn raw_base_url(index_url: &str) -> Result<String, String> {
    let text = index_url.trim();
    check_http_url(text)?;
    let text = text.split(['?', '#']).next().unwrap_or(text).trim_end_matches('/');
    let base = if let Some(prefix) = text.strip_suffix("/index.json") {
        prefix.to_owned()
    } else if let Some((prefix, _)) = text.rsplit_once('/') {
        prefix.to_owned()
    } else {
        return Err("Indirizzo dello store non valido.".to_owned());
    };
    let after_scheme = base
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    if after_scheme.is_empty() || after_scheme.starts_with('/') {
        return Err("Indirizzo dello store non valido.".to_owned());
    }
    Ok(base)
}

pub fn file_raw_url(index_url: &str, entry: &StoreEntry, file: &str) -> Result<String, String> {
    if !is_valid_name(file) {
        return Err(format!("Nome di file non valido: «{file}»."));
    }
    if entry.path != format!("extensions/{}", entry.name) || !is_valid_name(&entry.name) {
        return Err("Percorso dell'estensione non valido.".to_owned());
    }
    let base = raw_base_url(index_url)?;
    Ok(format!("{base}/{}/{file}", entry.path))
}

fn http_get(url: &str, timeout: Duration, limit: usize) -> Result<Vec<u8>, String> {
    check_http_url(url)?;
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .header("User-Agent", "nokk-dock-rs/0.1")
        .call()
        .map_err(|error| format!("Store non raggiungibile ({error})."))?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(format!("Store non raggiungibile (il server ha risposto {status})."));
    }
    response
        .body_mut()
        .with_config()
        .limit(limit as u64)
        .read_to_vec()
        .map_err(|error| format!("Download non riuscito ({error})."))
}

type Fetcher<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<u8>, String>;

fn fetch_index_with(index_url: &str, fetch: Fetcher<'_>) -> Result<Vec<StoreEntry>, String> {
    check_http_url(index_url)?;
    let bytes = fetch(index_url, MAX_INDEX_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| "index.json non è testo UTF-8.".to_owned())?;
    parse_index(&text)
}

pub fn fetch_index(index_url: &str) -> Result<Vec<StoreEntry>, String> {
    fetch_index_with(index_url, &|url, limit| {
        http_get(url, Duration::from_secs(INDEX_TIMEOUT_SECONDS), limit)
    })
}

fn temp_sibling(parent: &Path, prefix: &str, name: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    parent.join(format!(
        ".{prefix}-{name}-{}-{stamp}",
        std::process::id()
    ))
}

fn install_entry_with(
    index_url: &str,
    entry: &StoreEntry,
    extensions_dir: &Path,
    overwrite: bool,
    fetch: Fetcher<'_>,
) -> Result<PathBuf, String> {
    if !is_valid_name(&entry.name) {
        return Err("Nome dell'estensione non valido.".to_owned());
    }
    if entry.path != format!("extensions/{}", entry.name) {
        return Err("Percorso dell'estensione non valido.".to_owned());
    }
    let files = validate_files(&Value::Array(entry.files.iter().cloned().map(Value::String).collect()), &entry.name)?;
    let destination = extensions_dir.join(&entry.name);
    if destination.exists() && !overwrite {
        return Err(format!(
            "L'estensione «{}» è già installata. Conferma per sostituirla.",
            entry.title
        ));
    }
    let base = raw_base_url(index_url)?;
    std::fs::create_dir_all(extensions_dir)
        .map_err(|error| format!("Impossibile creare la cartella delle estensioni ({error})."))?;
    let parent = extensions_dir
        .parent()
        .ok_or_else(|| "Cartella delle estensioni non valida.".to_owned())?;
    let temporary = temp_sibling(parent, "nokk-store", &entry.name);
    std::fs::create_dir_all(&temporary)
        .map_err(|error| format!("Impossibile preparare il download ({error})."))?;
    let cleanup = |path: &Path| {
        let _ = std::fs::remove_dir_all(path);
    };
    for file in &files {
        let url = format!("{base}/{}/{}", entry.path, file);
        let bytes = match fetch(&url, MAX_FILE_BYTES) {
            Ok(bytes) => bytes,
            Err(error) => {
                cleanup(&temporary);
                return Err(format!("Download di «{file}» non riuscito: {error}"));
            }
        };
        if let Err(error) = std::fs::write(temporary.join(file), bytes) {
            cleanup(&temporary);
            return Err(format!("Impossibile salvare «{file}» ({error})."));
        }
    }
    let loaded = extensions::load_extension(&temporary, &[]);
    if let Some(error) = loaded.error {
        cleanup(&temporary);
        return Err(format!("Estensione non valida: {error}"));
    }
    if loaded.manifest.name != entry.name {
        cleanup(&temporary);
        return Err(format!(
            "Il nome in extension.json «{}» non corrisponde a «{}».",
            loaded.manifest.name, entry.name
        ));
    }
    let backup = if destination.exists() {
        let backup = temp_sibling(parent, "nokk-store-old", &entry.name);
        if let Err(error) = std::fs::rename(&destination, &backup) {
            cleanup(&temporary);
            return Err(format!("Impossibile sostituire l'estensione ({error})."));
        }
        Some(backup)
    } else {
        None
    };
    if let Err(error) = std::fs::rename(&temporary, &destination) {
        cleanup(&temporary);
        if let Some(backup) = &backup {
            let _ = std::fs::rename(backup, &destination);
        }
        return Err(format!("Impossibile installare l'estensione ({error})."));
    }
    if let Some(backup) = backup {
        cleanup(&backup);
    }
    Ok(destination)
}

pub fn install_entry(
    index_url: &str,
    entry: &StoreEntry,
    extensions_dir: &Path,
    overwrite: bool,
) -> Result<PathBuf, String> {
    install_entry_with(index_url, entry, extensions_dir, overwrite, &|url, limit| {
        http_get(url, Duration::from_secs(FILE_TIMEOUT_SECONDS), limit)
    })
}

pub fn installed_names(extensions_dir: &Path) -> HashSet<String> {
    std::fs::read_dir(extensions_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub fn reload_item() -> ExtensionItem {
    ExtensionItem {
        title: "Ricarica elenco".to_owned(),
        subtitle: "Rilegge lo store e aggiorna lo stato delle estensioni".to_owned(),
        icon: "RL".to_owned(),
        action: ExtensionItemAction::StoreReload,
    }
}

pub fn store_items(entries: &[StoreEntry], installed: &HashSet<String>) -> Vec<ExtensionItem> {
    let mut items = vec![reload_item()];
    for entry in entries {
        let mark = if installed.contains(&entry.name) {
            "Installata"
        } else {
            "Non installata"
        };
        items.push(ExtensionItem {
            title: entry.title.clone(),
            subtitle: format!(
                "v{} · {} · {}",
                entry.version, mark, entry.description
            ),
            icon: "EX".to_owned(),
            action: ExtensionItemAction::StoreInstall {
                name: entry.name.clone(),
            },
        });
    }
    if entries.is_empty() {
        items.push(ExtensionItem {
            title: "Nessuna estensione nello store".to_owned(),
            subtitle: "Il file index.json non elenca estensioni.".to_owned(),
            icon: "ST".to_owned(),
            action: ExtensionItemAction::None,
        });
    }
    items
}

pub fn error_items(message: &str) -> Vec<ExtensionItem> {
    vec![
        reload_item(),
        ExtensionItem {
            title: "Store non raggiungibile".to_owned(),
            subtitle: message.to_owned(),
            icon: "!".to_owned(),
            action: ExtensionItemAction::Copy {
                text: message.to_owned(),
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> String {
        serde_json::json!([
            {
                "name": "timer",
                "title": "Timer",
                "description": "Avvia un timer",
                "version": "1.0.0",
                "author": "Jenny",
                "path": "extensions/timer",
                "files": ["extension.json", "timer.ps1"]
            }
        ])
        .to_string()
    }

    fn sample_entry() -> StoreEntry {
        parse_index(&sample_index()).unwrap().remove(0)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nokk-store-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn parsing_reads_the_store_list_and_accepts_the_wrapped_form() {
        let entries = parse_index(&sample_index()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "timer");
        assert_eq!(entries[0].title, "Timer");
        assert_eq!(entries[0].version, "1.0.0");
        assert_eq!(entries[0].author, "Jenny");
        assert_eq!(entries[0].path, "extensions/timer");
        assert_eq!(entries[0].files, vec!["extension.json", "timer.ps1"]);
        let wrapped = format!("{{\"extensions\": {}}}", sample_index());
        assert_eq!(parse_index(&wrapped).unwrap(), entries);
        assert!(parse_index("").is_err());
        assert!(parse_index("{}").is_err());
    }

    #[test]
    fn bad_and_duplicate_names_are_rejected() {
        assert!(is_valid_name("timer"));
        assert!(is_valid_name("quick-note_2"));
        for bad in ["", ".", "..", "../x", "con spazio", "-timer", "a/b", "a\\b"] {
            assert!(!is_valid_name(bad), "{bad}");
        }
        let duplicate = serde_json::json!([
            {"name": "timer", "title": "A", "description": "A", "version": "1", "author": "J", "path": "extensions/timer", "files": ["extension.json"]},
            {"name": "timer", "title": "B", "description": "B", "version": "1", "author": "J", "path": "extensions/timer", "files": ["extension.json"]}
        ])
        .to_string();
        assert!(parse_index(&duplicate).unwrap_err().contains("ripetuto"));
    }

    #[test]
    fn path_escapes_and_bad_files_are_rejected() {
        let escape = serde_json::json!([
            {"name": "timer", "title": "A", "description": "A", "version": "1", "author": "J", "path": "extensions/../timer", "files": ["extension.json"]}
        ])
        .to_string();
        assert!(parse_index(&escape).is_err());
        let outside = serde_json::json!([
            {"name": "timer", "title": "A", "description": "A", "version": "1", "author": "J", "path": "altro/timer", "files": ["extension.json"]}
        ])
        .to_string();
        assert!(parse_index(&outside).is_err());
        let bad_file = serde_json::json!([
            {"name": "timer", "title": "A", "description": "A", "version": "1", "author": "J", "path": "extensions/timer", "files": ["extension.json", "../segreto.txt"]}
        ])
        .to_string();
        assert!(parse_index(&bad_file).is_err());
        let missing_manifest = serde_json::json!([
            {"name": "timer", "title": "A", "description": "A", "version": "1", "author": "J", "path": "extensions/timer", "files": ["timer.ps1"]}
        ])
        .to_string();
        assert!(parse_index(&missing_manifest).is_err());
        let entry = sample_entry();
        assert!(file_raw_url("https://example.com/index.json", &entry, "../x").is_err());
        assert!(file_raw_url("not-a-url", &entry, "extension.json").is_err());
    }

    #[test]
    fn raw_urls_are_built_from_the_index_url() {
        let entry = sample_entry();
        assert_eq!(
            raw_base_url(DEFAULT_STORE_URL).unwrap(),
            "https://raw.githubusercontent.com/JaJy01/nokk-extensions/main"
        );
        assert_eq!(
            file_raw_url(DEFAULT_STORE_URL, &entry, "extension.json").unwrap(),
            "https://raw.githubusercontent.com/JaJy01/nokk-extensions/main/extensions/timer/extension.json"
        );
        assert_eq!(
            file_raw_url("https://example.com/store/index.json?x=1", &entry, "timer.ps1").unwrap(),
            "https://example.com/store/extensions/timer/timer.ps1"
        );
        assert!(raw_base_url("ftp://example.com/index.json").is_err());
        assert!(raw_base_url("https:///index.json").is_err());
    }

    #[test]
    fn store_setting_reads_dock_json_and_falls_back_to_default() {
        assert_eq!(store_index_url(&serde_json::json!({})), DEFAULT_STORE_URL);
        assert_eq!(
            store_index_url(&serde_json::json!({"extensions": {"store_index_url": "  https://example.com/index.json "}})),
            "https://example.com/index.json"
        );
        assert_eq!(
            store_index_url(&serde_json::json!({"extensions": {"store_index_url": "   "}})),
            DEFAULT_STORE_URL
        );
    }

    #[test]
    fn offline_and_bad_index_show_a_clear_error() {
        let offline = fetch_index_with(DEFAULT_STORE_URL, &|_, _| Err("rete assente".to_owned()));
        assert!(offline.unwrap_err().contains("rete assente"));
        let bad_url = fetch_index_with("not-a-url", &|_, _| Ok(b"[]".to_vec()));
        assert!(bad_url.unwrap_err().contains("Indirizzo"));
        let bad_json = fetch_index_with(DEFAULT_STORE_URL, &|_, _| Ok(b"{".to_vec()));
        assert!(bad_json.unwrap_err().contains("JSON"));
        let items = error_items("Store non raggiungibile (rete assente)");
        assert_eq!(items[0].title, "Ricarica elenco");
        assert!(matches!(items[1].action, ExtensionItemAction::Copy { .. }));
        assert_eq!(items[1].title, "Store non raggiungibile");
    }

    #[test]
    fn store_rows_show_title_description_version_and_installed_mark() {
        let entries = parse_index(&sample_index()).unwrap();
        let installed: HashSet<String> = ["timer".to_owned()].into_iter().collect();
        let items = store_items(&entries, &installed);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Ricarica elenco");
        assert_eq!(items[1].title, "Timer");
        assert!(items[1].subtitle.contains("Avvia un timer"));
        assert!(items[1].subtitle.starts_with("v1.0.0 · Installata"));
        assert!(matches!(&items[1].action, ExtensionItemAction::StoreInstall { name } if name == "timer"));
        let not_installed = store_items(&entries, &HashSet::new());
        assert!(not_installed[1].subtitle.contains("Non installata"));
    }

    #[test]
    fn install_downloads_files_validates_and_cleans_up_on_error() {
        let root = temp_dir("install");
        let extensions_dir = root.join("extensions");
        let entry = sample_entry();
        let manifest = r#"{"name":"timer","title":"Timer","version":"1.0.0","description":"Avvia","script":"timer.ps1","commands":[{"name":"start","title":"Avvia"}]}"#;
        let files = |url: &str, _: usize| -> Result<Vec<u8>, String> {
            if url.ends_with("/extension.json") {
                Ok(manifest.as_bytes().to_vec())
            } else if url.ends_with("/timer.ps1") {
                Ok(b"Write-Output 'ok'".to_vec())
            } else {
                Err("404".to_owned())
            }
        };
        let path = install_entry_with(DEFAULT_STORE_URL, &entry, &extensions_dir, false, &files).unwrap();
        assert_eq!(path, extensions_dir.join("timer"));
        assert!(path.join("extension.json").is_file());
        assert!(path.join("timer.ps1").is_file());
        assert!(install_entry_with(DEFAULT_STORE_URL, &entry, &extensions_dir, false, &files).is_err());
        assert!(install_entry_with(DEFAULT_STORE_URL, &entry, &extensions_dir, true, &files).is_ok());

        let broken = |url: &str, _: usize| -> Result<Vec<u8>, String> {
            if url.ends_with("/extension.json") {
                Ok(manifest.as_bytes().to_vec())
            } else {
                Err("rete caduta".to_owned())
            }
        };
        let mut second = entry.clone();
        second.name = "seconda".to_owned();
        second.path = "extensions/seconda".to_owned();
        let err = install_entry_with(DEFAULT_STORE_URL, &second, &extensions_dir, false, &broken).unwrap_err();
        assert!(err.contains("Download di «timer.ps1»"));
        assert!(!extensions_dir.join("seconda").exists());
        let leftovers: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|item| item.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with(".nokk-store"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_rejects_bad_script_and_wrong_manifest_name() {
        let root = temp_dir("bad");
        let extensions_dir = root.join("extensions");
        let entry = sample_entry();
        let bad_script = r#"{"name":"timer","title":"Timer","version":"1.0.0","description":"Avvia","script":"timer.txt","commands":[{"name":"start","title":"Avvia"}]}"#;
        let files = |url: &str, _: usize| -> Result<Vec<u8>, String> {
            if url.ends_with("/extension.json") {
                Ok(bad_script.as_bytes().to_vec())
            } else {
                Ok(b"x".to_vec())
            }
        };
        let err = install_entry_with(DEFAULT_STORE_URL, &entry, &extensions_dir, false, &files).unwrap_err();
        assert!(err.contains("non valida"));
        assert!(!extensions_dir.join("timer").exists());

        let wrong_name = r#"{"name":"altro","title":"Timer","version":"1.0.0","description":"Avvia","script":"timer.ps1","commands":[{"name":"start","title":"Avvia"}]}"#;
        let files = |url: &str, _: usize| -> Result<Vec<u8>, String> {
            if url.ends_with("/extension.json") {
                Ok(wrong_name.as_bytes().to_vec())
            } else {
                Ok(b"x".to_vec())
            }
        };
        let err = install_entry_with(DEFAULT_STORE_URL, &entry, &extensions_dir, false, &files).unwrap_err();
        assert!(err.contains("non corrisponde"));
        assert!(!extensions_dir.join("timer").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
