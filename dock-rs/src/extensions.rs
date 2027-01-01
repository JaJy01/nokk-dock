//! Estensioni del launcher: cartelle con `extension.json` e uno script.
//!
//! Ogni estensione vive in `<cartella config>/extensions/<nome>/`: il manifest
//! descrive comandi, icona e parole chiave, lo script (`.ps1`, `.bat`, `.cmd`,
//! `.exe`, `.py`) fa il lavoro e stampa testo o righe JSON su stdout. Il modulo
//! non dipende dall'interfaccia: si prova con `cargo test` anche su Linux.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::launcher::Platform;

pub const SECTION: &str = "extensions";
pub const DEFAULT_TIMEOUT: u64 = 15;
pub const MIN_TIMEOUT: u64 = 1;
pub const MAX_TIMEOUT: u64 = 120;
/// Byte massimi di stdout/stderr che si tengono in memoria per uno script.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// Testo del README copiato nella cartella delle estensioni.
pub const README: &str = include_str!("../extensions/README.md");

// ---------------------------------------------------------------- configurazione

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionsConfig {
    /// Id (nomi delle cartelle) delle estensioni disabilitate.
    pub disabled: Vec<String>,
    /// Id delle estensioni che NOKK non può usare come strumenti.
    pub nokk_disabled: Vec<String>,
    /// Secondi massimi di attesa per uno script (1–120).
    pub timeout: u64,
}

impl Default for ExtensionsConfig {
    fn default() -> Self {
        Self {
            disabled: Vec::new(),
            nokk_disabled: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

impl ExtensionsConfig {
    pub fn from_root(root: &Value) -> Self {
        let section = root.get(SECTION);
        let mut disabled: Vec<String> = section
            .and_then(|value| value.get("disabled"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        disabled.sort();
        disabled.dedup();
        let mut nokk_disabled: Vec<String> = section
            .and_then(|value| value.get("nokk_disabled"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        nokk_disabled.sort();
        nokk_disabled.dedup();
        let timeout = section
            .and_then(|value| value.get("timeout"))
            .and_then(Value::as_u64)
            .map(|value| value.clamp(MIN_TIMEOUT, MAX_TIMEOUT))
            .unwrap_or(DEFAULT_TIMEOUT);
        Self { disabled, nokk_disabled, timeout }
    }

    pub fn from_file(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| {
                serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()
            })
            .map(|root| Self::from_root(&root))
            .unwrap_or_default()
    }

    pub fn enabled(&self, id: &str) -> bool {
        !self.disabled.iter().any(|entry| entry.eq_ignore_ascii_case(id))
    }

    pub fn nokk_enabled(&self, id: &str) -> bool {
        !self.nokk_disabled.iter().any(|entry| entry.eq_ignore_ascii_case(id))
    }
}

/// Cartella delle estensioni accanto a `dock.json`
/// (`%APPDATA%\NOKK\extensions` su Windows).
pub fn extensions_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("extensions")
}

pub fn cache_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("extensions-cache.json")
}

/// Segna un'estensione come abilitata o disabilitata in `dock.json`.
pub fn set_disabled(root: &mut Value, id: &str, enabled: bool) {
    if !root.is_object() {
        *root = json!({});
    }
    if !root.get(SECTION).is_some_and(Value::is_object) {
        root[SECTION] = json!({});
    }
    let mut config = ExtensionsConfig::from_root(root);
    config.disabled.retain(|entry| !entry.eq_ignore_ascii_case(id));
    if !enabled {
        config.disabled.push(id.to_owned());
        config.disabled.sort();
    }
    root[SECTION]["disabled"] = json!(config.disabled);
}

/// Segna un'estensione come usabile o non usabile da NOKK in `dock.json`.
pub fn set_nokk_disabled(root: &mut Value, id: &str, enabled: bool) {
    if !root.is_object() {
        *root = json!({});
    }
    if !root.get(SECTION).is_some_and(Value::is_object) {
        root[SECTION] = json!({});
    }
    let mut config = ExtensionsConfig::from_root(root);
    config.nokk_disabled.retain(|entry| !entry.eq_ignore_ascii_case(id));
    if !enabled {
        config.nokk_disabled.push(id.to_owned());
        config.nokk_disabled.sort();
    }
    root[SECTION]["nokk_disabled"] = json!(config.nokk_disabled);
}

/// Crea la cartella delle estensioni e ci lascia il README con le istruzioni.
pub fn ensure_readme(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let path = dir.join("README.md");
    if !path.exists() {
        return std::fs::write(&path, README).is_ok();
    }
    true
}

/// Apre una cartella o un file con il programma predefinito del sistema.
pub fn open_path(path: &Path) -> Result<(), String> {
    let text = path.to_string_lossy().to_string();
    let argv = crate::launcher::open_folder_command(&text, crate::launcher::current_platform());
    crate::launcher::spawn_detached(&argv)
}

// ---------------------------------------------------------------- manifest

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommand {
    pub name: String,
    pub title: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub icon: String,
    pub confirm: bool,
    pub timeout: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub icon: String,
    pub script: Option<String>,
    pub timeout: Option<u64>,
    pub commands: Vec<ExtensionCommand>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            name: String::new(),
            title: String::new(),
            description: String::new(),
            version: "0.0.0".to_owned(),
            icon: "EX".to_owned(),
            script: None,
            timeout: None,
            commands: Vec::new(),
        }
    }
}

fn clamp_timeout(value: u64) -> u64 {
    value.clamp(MIN_TIMEOUT, MAX_TIMEOUT)
}

/// Legge `extension.json`. `folder` è il nome della cartella: vale come `name`
/// quando il manifest non lo indica.
pub fn parse_manifest(text: &str, folder: &str) -> Result<Manifest, String> {
    // Il Blocco note di Windows può salvare un BOM in testa al file.
    let text = text.trim_start_matches('\u{feff}');
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("extension.json non valido ({error})."))?;
    if !value.is_object() {
        return Err("extension.json deve essere un oggetto JSON.".to_owned());
    }
    let text_field = |key: &str| -> Option<String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
    };
    let title = text_field("title")
        .ok_or_else(|| "Manca «title» in extension.json.".to_owned())?;
    let name = text_field("name").unwrap_or_else(|| folder.to_owned());
    let description = text_field("description").unwrap_or_default();
    let version = text_field("version").unwrap_or_else(|| "1.0.0".to_owned());
    let icon = text_field("icon").unwrap_or_else(|| "EX".to_owned());
    let script = text_field("script");
    let timeout = value
        .get("timeout")
        .and_then(Value::as_u64)
        .map(clamp_timeout);
    let commands_value = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "Manca l'elenco «commands» in extension.json.".to_owned())?;
    if commands_value.is_empty() {
        return Err("extension.json non ha nessun comando in «commands».".to_owned());
    }
    let mut commands: Vec<ExtensionCommand> = Vec::new();
    for (index, item) in commands_value.iter().enumerate() {
        let object = item
            .as_object()
            .ok_or_else(|| format!("Comando {} non valido: deve essere un oggetto.", index + 1))?;
        let field = |key: &str| -> Option<String> {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
        };
        let name = field("name")
            .ok_or_else(|| format!("Comando {}: manca «name».", index + 1))?;
        let title = field("title")
            .ok_or_else(|| format!("Comando «{name}»: manca «title»."))?;
        let description = field("description").unwrap_or_default();
        let keywords: Vec<String> = object
            .get("keywords")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let icon = field("icon").unwrap_or_else(|| icon.clone());
        let confirm = object
            .get("confirm")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let timeout = object
            .get("timeout")
            .and_then(Value::as_u64)
            .map(clamp_timeout);
        if commands.iter().any(|entry| entry.name == name) {
            return Err(format!("Comando ripetuto in extension.json: «{name}»."));
        }
        commands.push(ExtensionCommand {
            name,
            title,
            description,
            keywords,
            icon,
            confirm,
            timeout,
        });
    }
    Ok(Manifest {
        name,
        title,
        description,
        version,
        icon,
        script,
        timeout,
        commands,
    })
}

// ---------------------------------------------------------------- scoperta

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// Nome della cartella, usato come id stabile.
    pub id: String,
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub script: Option<PathBuf>,
    pub enabled: bool,
    /// Perché l'estensione non funziona (manifest o script mancante).
    pub error: Option<String>,
}

const SCRIPT_EXTENSIONS: [&str; 5] = ["ps1", "bat", "cmd", "exe", "py"];

fn is_script(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| SCRIPT_EXTENSIONS.contains(&ext.as_str()))
}

/// Trova lo script dell'estensione: quello indicato nel manifest oppure
/// l'unico script nella cartella.
fn resolve_script(dir: &Path, manifest: &Manifest) -> Result<PathBuf, String> {
    if let Some(name) = &manifest.script {
        let path = dir.join(name);
        if !path.is_file() {
            return Err(format!("Script «{name}» non trovato nella cartella."));
        }
        if !is_script(&path) {
            return Err(format!(
                "Tipo di script non supportato per «{name}» (usa .ps1, .bat, .cmd, .exe o .py)."
            ));
        }
        return Ok(path);
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file() && is_script(path))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    match found.len() {
        0 => Err("Nessuno script trovato (.ps1, .bat, .cmd, .exe o .py).".to_owned()),
        1 => Ok(found.remove(0)),
        _ => {
            let wanted = manifest.name.to_lowercase();
            found
                .iter()
                .find(|path| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|stem| stem.to_lowercase() == wanted)
                })
                .cloned()
                .ok_or_else(|| {
                    "Più script nella cartella: indica «script» in extension.json.".to_owned()
                })
        }
    }
}

/// Carica un'estensione da una cartella. Non fallisce mai: gli errori
/// finiscono in `error`, così il launcher resta in piedi.
pub fn load_extension(folder: &Path, disabled: &[String]) -> Extension {
    let id = folder
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "estensione".to_owned());
    let enabled = !disabled.iter().any(|entry| entry.eq_ignore_ascii_case(&id));
    let manifest_path = folder.join("extension.json");
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(_) => {
            return Extension {
                id: id.clone(),
                dir: folder.to_path_buf(),
                manifest: Manifest {
                    name: id.clone(),
                    title: id,
                    ..Manifest::default()
                },
                script: None,
                enabled,
                error: Some("Manca extension.json nella cartella.".to_owned()),
            };
        }
    };
    match parse_manifest(&text, &id) {
        Ok(manifest) => match resolve_script(folder, &manifest) {
            Ok(script) => Extension {
                id,
                dir: folder.to_path_buf(),
                manifest,
                script: Some(script),
                enabled,
                error: None,
            },
            Err(error) => Extension {
                id,
                dir: folder.to_path_buf(),
                manifest,
                script: None,
                enabled,
                error: Some(error),
            },
        },
        Err(error) => Extension {
            id: id.clone(),
            dir: folder.to_path_buf(),
            manifest: Manifest {
                name: id.clone(),
                title: id,
                ..Manifest::default()
            },
            script: None,
            enabled,
            error: Some(error),
        },
    }
}

/// Legge tutte le cartelle dentro `dir`, in ordine di nome.
pub fn discover_extensions(dir: &Path, disabled: &[String]) -> Vec<Extension> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders
        .into_iter()
        .map(|folder| load_extension(&folder, disabled))
        .collect()
}

/// Impronta della cartella: cambia quando cambiano estensioni o file.
pub fn folder_fingerprint(dir: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    for folder in folders {
        folder.hash(&mut hasher);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map(|items| {
                items
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_file())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for file in files {
            file.hash(&mut hasher);
            if let Ok(meta) = std::fs::metadata(&file) {
                meta.len().hash(&mut hasher);
                if let Ok(modified) = meta.modified() {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|value| value.as_nanos())
                        .unwrap_or_default()
                        .hash(&mut hasher);
                }
            }
        }
    }
    hasher.finish()
}

// ---------------------------------------------------------------- cache

fn extension_to_json(ext: &Extension) -> Value {
    let commands: Vec<Value> = ext
        .manifest
        .commands
        .iter()
        .map(|command| {
            json!({
                "name": command.name,
                "title": command.title,
                "description": command.description,
                "keywords": command.keywords,
                "icon": command.icon,
                "confirm": command.confirm,
                "timeout": command.timeout,
            })
        })
        .collect();
    json!({
        "id": ext.id,
        "dir": ext.dir.to_string_lossy(),
        "manifest": {
            "name": ext.manifest.name,
            "title": ext.manifest.title,
            "description": ext.manifest.description,
            "version": ext.manifest.version,
            "icon": ext.manifest.icon,
            "script": ext.manifest.script,
            "timeout": ext.manifest.timeout,
            "commands": commands,
        },
        "script": ext.script.as_ref().map(|path| path.to_string_lossy().to_string()),
        "enabled": ext.enabled,
        "error": ext.error,
    })
}

fn extension_from_json(value: &Value) -> Option<Extension> {
    let id = value.get("id")?.as_str()?.to_owned();
    let dir = PathBuf::from(value.get("dir")?.as_str()?);
    let manifest_value = value.get("manifest")?;
    let field = |key: &str| -> String {
        manifest_value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let commands: Vec<ExtensionCommand> = manifest_value
        .get("commands")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(ExtensionCommand {
                        name: item.get("name")?.as_str()?.to_owned(),
                        title: item.get("title")?.as_str()?.to_owned(),
                        description: item
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        keywords: item
                            .get("keywords")
                            .and_then(Value::as_array)
                            .map(|words| {
                                words
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        icon: item
                            .get("icon")
                            .and_then(Value::as_str)
                            .unwrap_or("EX")
                            .to_owned(),
                        confirm: item
                            .get("confirm")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        timeout: item.get("timeout").and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let manifest = Manifest {
        name: field("name"),
        title: field("title"),
        description: field("description"),
        version: field("version"),
        icon: field("icon"),
        script: manifest_value
            .get("script")
            .and_then(Value::as_str)
            .map(str::to_owned),
        timeout: manifest_value.get("timeout").and_then(Value::as_u64),
        commands,
    };
    let script = value
        .get("script")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(PathBuf::from);
    Some(Extension {
        id,
        dir,
        manifest,
        script,
        enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        error: value
            .get("error")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
    })
}

pub fn load_cache(path: &Path) -> Vec<Extension> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .map(|items| items.iter().filter_map(extension_from_json).collect())
        .unwrap_or_default()
}

pub fn save_cache(path: &Path, extensions: &[Extension]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let array: Vec<Value> = extensions.iter().map(extension_to_json).collect();
    if let Ok(text) = serde_json::to_string_pretty(&Value::Array(array)) {
        let _ = std::fs::write(path, text);
    }
}

// ---------------------------------------------------------------- esecuzione

/// Comando per lanciare lo script in base all'estensione del file.
pub fn script_command(script: &Path, platform: Platform) -> Result<Vec<String>, String> {
    let extension = script
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let path = script.to_string_lossy().to_string();
    match extension.as_str() {
        "ps1" => {
            if platform == Platform::Windows {
                Ok(vec![
                    "powershell".to_owned(),
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-File".to_owned(),
                    path,
                ])
            } else {
                Ok(vec![
                    "pwsh".to_owned(),
                    "-NoProfile".to_owned(),
                    "-File".to_owned(),
                    path,
                ])
            }
        }
        "bat" | "cmd" => {
            if platform == Platform::Windows {
                Ok(vec!["cmd".to_owned(), "/C".to_owned(), path])
            } else {
                Err("Gli script .bat e .cmd funzionano solo su Windows.".to_owned())
            }
        }
        "exe" => Ok(vec![path]),
        "py" => Ok(vec![
            if platform == Platform::Windows {
                "python".to_owned()
            } else {
                "python3".to_owned()
            },
            path,
        ]),
        other => Err(format!(
            "Tipo di script non supportato: .{other} (usa .ps1, .bat, .cmd, .exe o .py)."
        )),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub spawn_error: Option<String>,
    pub elapsed: Duration,
}

impl RunOutput {
    fn failed(message: String) -> Self {
        Self {
            status: None,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: false,
            spawn_error: Some(message),
            elapsed: Duration::ZERO,
        }
    }
}

/// Lancia un processo con ambiente dedicato, legge stdout e stderr su thread
/// separati e lo termina se supera il tempo massimo.
pub fn run_process(argv: &[String], env: &[(String, String)], timeout: Duration) -> RunOutput {
    let Some((program, args)) = argv.split_first() else {
        return RunOutput::failed("Comando vuoto.".to_owned());
    };
    let mut command = Process::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    // Gruppo di processi tutto suo: al timeout si chiude anche quello dei
    // figli, senza toccare il gruppo di chi ha lanciato il launcher.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let started = Instant::now();
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return RunOutput::failed(format!("Non riesco ad avviare «{program}» ({error})."));
        }
    };
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            text = read_bounded(pipe, MAX_OUTPUT_BYTES);
        }
        text
    });
    let err_thread = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            text = read_bounded(pipe, MAX_OUTPUT_BYTES);
        }
        text
    });
    let mut timed_out = false;
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = done.code();
                break;
            }
            Ok(None) => {}
            Err(_) => {
                kill_tree(&mut child);
                break;
            }
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            kill_tree(&mut child);
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    RunOutput {
        status,
        stdout,
        stderr,
        timed_out,
        spawn_error: None,
        elapsed: started.elapsed(),
    }
}

/// Legge un tubo fino in fondo, ma tiene al massimo `limit` byte: un output
/// enorme non riempie la memoria e non lascia il processo bloccato sul tubo.
/// I byte non UTF-8 diventano il carattere di sostituzione.
fn read_bounded<R: Read>(mut reader: R, limit: usize) -> String {
    let mut kept: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                if kept.len() < limit {
                    let room = limit - kept.len();
                    kept.extend_from_slice(&buffer[..count.min(room)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// Chiude il processo e i suoi figli: così i tubi di stdout/stderr si chiudono
/// subito e il timeout vale davvero.
fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        let _ = Process::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        if pid <= i32::MAX as u32 {
            // -pid = tutto il gruppo creato con `process_group(0)`.
            unsafe {
                kill(-(pid as i32), 9);
            }
        }
    }
    let _ = pid;
    let _ = child.kill();
    let _ = child.wait();
}

/// Esegue lo script di un'estensione con le variabili d'ambiente dedicate:
/// `NOKK_EXTENSION_DIR`, `NOKK_LAUNCHER_QUERY`, `NOKK_EXTENSION_COMMAND`.
pub fn run_extension(
    script: &Path,
    dir: &Path,
    command: &str,
    query: &str,
    timeout: Duration,
    platform: Platform,
) -> RunOutput {
    let argv = match script_command(script, platform) {
        Ok(argv) => argv,
        Err(message) => return RunOutput::failed(message),
    };
    let env = vec![
        (
            "NOKK_EXTENSION_DIR".to_owned(),
            dir.to_string_lossy().to_string(),
        ),
        ("NOKK_LAUNCHER_QUERY".to_owned(), query.to_owned()),
        ("NOKK_EXTENSION_COMMAND".to_owned(), command.to_owned()),
    ];
    run_process(&argv, &env, timeout)
}

// ---------------------------------------------------------------- protocollo di output

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionItemAction {
    /// Esegue un altro comando della stessa estensione.
    Command { command: String, query: String },
    /// Apre un indirizzo nel browser.
    Url { url: String },
    /// Apre un file o una cartella con il programma predefinito.
    OpenFile { path: String },
    /// Copia un testo negli appunti.
    Copy { text: String },
    /// Termina un processo (usato dagli elenchi interni del launcher).
    KillProcess { pid: u32, name: String },
    /// Installa un'estensione dallo store del launcher.
    StoreInstall { name: String },
    /// Ricarica l'elenco dello store.
    StoreReload,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionItem {
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub action: ExtensionItemAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionOutput {
    List(Vec<ExtensionItem>),
    Text(String),
    Error(String),
}

fn action_from_object(value: &Value) -> ExtensionItemAction {
    let text = |key: &str| -> Option<String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
    };
    if let Some(command) = text("command") {
        return ExtensionItemAction::Command {
            command,
            query: text("query").unwrap_or_default(),
        };
    }
    if let Some(url) = text("url") {
        return ExtensionItemAction::Url { url };
    }
    if let Some(path) = text("open").or_else(|| text("path")) {
        return ExtensionItemAction::OpenFile { path };
    }
    if let Some(text) = text("copy").or_else(|| text("text")) {
        return ExtensionItemAction::Copy { text };
    }
    ExtensionItemAction::None
}

/// Legge stdout: una riga JSON per voce (oggetto con `title`, `subtitle`,
/// `icon`, `action`), altrimenti il testo intero diventa un risultato unico.
pub fn parse_stdout(stdout: &str) -> Result<ExtensionOutput, String> {
    // Uno script PowerShell può stampare un BOM davanti alla prima riga.
    let stdout = stdout.strip_prefix('\u{feff}').unwrap_or(stdout);
    let mut items: Vec<ExtensionItem> = Vec::new();
    let mut plain: Vec<&str> = Vec::new();
    let mut saw_json = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with('{') {
            plain.push(trimmed);
            continue;
        }
        saw_json = true;
        let value: Value = serde_json::from_str(trimmed)
            .map_err(|error| format!("Riga JSON non valida: {error}."))?;
        if let Some(error) = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
        {
            return Err(error.to_owned());
        }
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .ok_or_else(|| "Riga JSON senza «title».".to_owned())?;
        let subtitle = value
            .get("subtitle")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let icon = value
            .get("icon")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let action = match value.get("action") {
            Some(Value::Object(_)) => action_from_object(value.get("action").unwrap()),
            Some(Value::String(text)) if text.starts_with("http://") || text.starts_with("https://") => {
                ExtensionItemAction::Url {
                    url: text.trim().to_owned(),
                }
            }
            _ => action_from_object(&value),
        };
        items.push(ExtensionItem {
            title: title.to_owned(),
            subtitle,
            icon,
            action,
        });
    }
    if saw_json {
        return Ok(ExtensionOutput::List(items));
    }
    let text = plain.join("\n");
    Ok(ExtensionOutput::Text(text.trim().to_owned()))
}

fn short_error(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect();
    let joined = lines.join(" ");
    if joined.chars().count() > 240 {
        let kept: String = joined.chars().take(239).collect();
        format!("{}…", kept.trim_end())
    } else {
        joined
    }
}

/// Trasforma l'esito del processo in lista, testo o errore leggibile.
pub fn interpret_output(output: &RunOutput, timeout_secs: u64) -> ExtensionOutput {
    if let Some(error) = &output.spawn_error {
        return ExtensionOutput::Error(error.clone());
    }
    if output.timed_out {
        return ExtensionOutput::Error(format!(
            "L'estensione non ha risposto entro {timeout_secs} secondi ed è stata chiusa."
        ));
    }
    if output.stdout.trim().is_empty() {
        let stderr = short_error(&output.stderr);
        if !stderr.is_empty() {
            return ExtensionOutput::Error(format!("Errore dell'estensione: {stderr}"));
        }
        if let Some(code) = output.status {
            if code != 0 {
                return ExtensionOutput::Error(format!(
                    "L'estensione è uscita con codice {code}."
                ));
            }
        }
        return ExtensionOutput::Text(String::new());
    }
    match parse_stdout(&output.stdout) {
        Ok(ExtensionOutput::Text(text)) => {
            if output.status.is_some_and(|code| code != 0) && !output.stderr.trim().is_empty() {
                return ExtensionOutput::Error(format!(
                    "Errore dell'estensione: {}",
                    short_error(&output.stderr)
                ));
            }
            ExtensionOutput::Text(text)
        }
        Ok(other) => other,
        Err(error) => ExtensionOutput::Error(error),
    }
}

// ---------------------------------------------------------------- strumenti per NOKK

/// Riassunto di un'estensione (o di un suo comando) che NOKK può richiamare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NokkTool {
    pub extension_id: String,
    pub extension_title: String,
    pub command: String,
    pub command_title: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub enabled: bool,
    pub callable: bool,
}

/// Elenca i comandi delle estensioni come strumenti per NOKK.
pub fn nokk_tools(extensions: &[Extension]) -> Vec<NokkTool> {
    nokk_tools_with_config(extensions, &ExtensionsConfig::default())
}

/// Come `nokk_tools`, ma rispetta gli interruttori «NOKK può usarla».
pub fn nokk_tools_with_config(
    extensions: &[Extension],
    config: &ExtensionsConfig,
) -> Vec<NokkTool> {
    let mut tools = Vec::new();
    for extension in extensions {
        let callable = extension.error.is_none()
            && extension.script.is_some()
            && !extension.manifest.commands.is_empty();
        let nokk_enabled = extension.enabled && config.nokk_enabled(&extension.id);
        for command in &extension.manifest.commands {
            tools.push(NokkTool {
                extension_id: extension.id.clone(),
                extension_title: if extension.manifest.title.is_empty() {
                    extension.id.clone()
                } else {
                    extension.manifest.title.clone()
                },
                command: command.name.clone(),
                command_title: command.title.clone(),
                description: command.description.clone(),
                keywords: command.keywords.clone(),
                enabled: nokk_enabled,
                callable,
            });
        }
    }
    tools
}

/// Punteggio di adattamento di una richiesta in linguaggio naturale a uno strumento.
pub fn nokk_tool_score(query: &str, tool: &NokkTool) -> f64 {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return 0.0;
    }
    let haystack = format!(
        "{} {} {} {}",
        tool.extension_title, tool.command_title, tool.description, tool.keywords.join(" ")
    )
    .to_lowercase();
    let mut score = 0.0;
    for word in &words {
        if haystack.contains(word) {
            score += 1.0;
        }
    }
    // Premio se la frase contiene una parola chiave esatta.
    for keyword in &tool.keywords {
        if query.contains(&keyword.to_lowercase()) {
            score += 1.5;
        }
    }
    // Premio per parole tipiche di azione.
    for action in ["tira", "lancia", "avvia", "apri", "calcola"] {
        if query.contains(action) && haystack.contains(action) {
            score += 0.5;
        }
    }
    score
}

/// Esegue davvero lo strumento NOKK scelto e restituisce il testo da mostrare.
pub fn run_nokk_tool(
    tool: &NokkTool,
    extension: &Extension,
    query: &str,
    timeout: u64,
    platform: Platform,
) -> Result<String, String> {
    let script = extension
        .script
        .as_ref()
        .ok_or_else(|| "L'estensione non ha uno script eseguibile.".to_owned())?;
    let output = run_extension(
        script,
        &extension.dir,
        &tool.command,
        query,
        Duration::from_secs(timeout.clamp(MIN_TIMEOUT, MAX_TIMEOUT)),
        platform,
    );
    match interpret_output(&output, timeout) {
        ExtensionOutput::Text(text) => Ok(if text.is_empty() {
            "Completato.".to_owned()
        } else {
            text
        }),
        ExtensionOutput::List(items) => {
            let lines: Vec<String> = items
                .iter()
                .map(|item| {
                    if item.subtitle.is_empty() {
                        item.title.clone()
                    } else {
                        format!("{} — {}", item.title, item.subtitle)
                    }
                })
                .collect();
            Ok(lines.join("\n"))
        }
        ExtensionOutput::Error(error) => Err(error),
    }
}

/// Sceglie lo strumento NOKK più adatto alla richiesta. Restituisce `None`
/// se nessuno supera la soglia minima.
pub fn select_nokk_tool(query: &str, tools: &[NokkTool]) -> Option<NokkTool> {
    let mut best: Option<(f64, NokkTool)> = None;
    for tool in tools {
        if !tool.enabled || !tool.callable {
            continue;
        }
        let score = nokk_tool_score(query, tool);
        if score >= 1.5 {
            match &best {
                Some((best_score, _)) if score <= *best_score => {}
                _ => best = Some((score, tool.clone())),
            }
        }
    }
    best.map(|(_, tool)| tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nokk-ext-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn write_extension(root: &Path, id: &str, manifest: &str, script: Option<(&str, &str)>) -> PathBuf {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("extension.json"), manifest).unwrap();
        if let Some((name, body)) = script {
            std::fs::write(dir.join(name), body).unwrap();
        }
        dir
    }

    fn sample_manifest() -> &'static str {
        r#"{
            "name": "recenti",
            "title": "Download recenti",
            "description": "Elenca i file scaricati",
            "version": "1.2.0",
            "icon": "DL",
            "commands": [
                {"name": "list", "title": "File recenti", "description": "Apre l'elenco", "keywords": ["download", "file"], "icon": "F", "confirm": false}
            ]
        }"#
    }

    #[test]
    fn manifest_reads_fields_and_defaults() {
        let manifest = parse_manifest(sample_manifest(), "cartella").unwrap();
        assert_eq!(manifest.name, "recenti");
        assert_eq!(manifest.title, "Download recenti");
        assert_eq!(manifest.version, "1.2.0");
        assert_eq!(manifest.icon, "DL");
        assert_eq!(manifest.commands.len(), 1);
        let command = &manifest.commands[0];
        assert_eq!(command.name, "list");
        assert_eq!(command.title, "File recenti");
        assert_eq!(command.keywords, vec!["download", "file"]);
        assert_eq!(command.icon, "F");
        assert!(!command.confirm);

        let minimal = parse_manifest(
            r#"{"title": "Minimo", "commands": [{"name": "uno", "title": "Uno"}]}"#,
            "piega",
        )
        .unwrap();
        assert_eq!(minimal.name, "piega");
        assert_eq!(minimal.icon, "EX");
        assert_eq!(minimal.commands[0].icon, "EX");
        assert_eq!(minimal.commands[0].description, "");
        assert!(minimal.commands[0].keywords.is_empty());
    }

    #[test]
    fn manifest_rejects_broken_input() {
        assert!(parse_manifest("non json", "x").is_err());
        assert!(parse_manifest(r#"{"commands": [{"name": "a", "title": "A"}]}"#, "x").is_err());
        assert!(parse_manifest(r#"{"title": "T"}"#, "x").is_err());
        assert!(parse_manifest(r#"{"title": "T", "commands": []}"#, "x").is_err());
        assert!(parse_manifest(r#"{"title": "T", "commands": [{"title": "A"}]}"#, "x").is_err());
        assert!(parse_manifest(r#"{"title": "T", "commands": [{"name": "a"}]}"#, "x").is_err());
        assert!(parse_manifest(
            r#"{"title": "T", "commands": [{"name": "a", "title": "A"}, {"name": "a", "title": "B"}]}"#,
            "x"
        )
        .is_err());
        let clamped = parse_manifest(
            r#"{"title": "T", "timeout": 999, "commands": [{"name": "a", "title": "A", "confirm": true, "timeout": 0}]}"#,
            "x",
        )
        .unwrap();
        assert_eq!(clamped.timeout, Some(MAX_TIMEOUT));
        assert!(clamped.commands[0].confirm);
        assert_eq!(clamped.commands[0].timeout, Some(MIN_TIMEOUT));
    }

    #[test]
    fn discovery_finds_extensions_and_keeps_broken_ones_as_errors() {
        let dir = temp_dir("discover");
        write_extension(&dir, "zeta", sample_manifest(), Some(("recenti.ps1", "echo ciao")));
        write_extension(
            &dir,
            "alfa",
            r#"{"title": "Alfa", "script": "alfa.bat", "commands": [{"name": "go", "title": "Vai"}]}"#,
            Some(("alfa.bat", "@echo off")),
        );
        write_extension(&dir, "senza-manifest", "", Some(("x.ps1", "")));
        std::fs::remove_file(dir.join("senza-manifest").join("extension.json")).unwrap();
        write_extension(&dir, "rotto", "{ questo non è json", Some(("r.ps1", "")));
        write_extension(
            &dir,
            "senza-script",
            r#"{"title": "Vuoto", "commands": [{"name": "a", "title": "A"}]}"#,
            None,
        );
        write_extension(
            &dir,
            "script-sbagliato",
            r#"{"title": "Sbagliato", "script": "manca.ps1", "commands": [{"name": "a", "title": "A"}]}"#,
            Some(("altro.ps1", "")),
        );

        let extensions = discover_extensions(&dir, &["ALFA".to_owned()]);
        let ids: Vec<&str> = extensions.iter().map(|ext| ext.id.as_str()).collect();
        assert_eq!(ids, vec!["alfa", "rotto", "script-sbagliato", "senza-manifest", "senza-script", "zeta"]);
        let alfa = &extensions[0];
        assert!(alfa.enabled == false);
        assert!(alfa.error.is_none());
        assert_eq!(alfa.script.as_deref(), Some(dir.join("alfa").join("alfa.bat").as_path()));
        let zeta = extensions.last().unwrap();
        assert!(zeta.enabled);
        assert!(zeta.error.is_none());
        assert_eq!(zeta.script.as_deref(), Some(dir.join("zeta").join("recenti.ps1").as_path()));
        for broken in &extensions[1..5] {
            assert!(broken.error.is_some(), "{}", broken.id);
        }
        assert!(extensions[3].error.as_deref().unwrap().contains("Manca extension.json"));
        assert!(extensions[4].error.as_deref().unwrap().contains("Nessuno script"));
        assert!(extensions[2].error.as_deref().unwrap().contains("non trovato"));
        assert!(discover_extensions(&dir.join("manca"), &[]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_round_trip_and_fingerprint_follow_changes() {
        let dir = temp_dir("cache");
        let ext_dir = dir.join("ext");
        let folder = write_extension(&ext_dir, "zeta", sample_manifest(), Some(("recenti.ps1", "echo ciao")));
        let extensions = discover_extensions(&ext_dir, &[]);
        let cache = dir.join("extensions-cache.json");
        save_cache(&cache, &extensions);
        assert_eq!(load_cache(&cache), extensions);
        assert!(load_cache(&dir.join("manca.json")).is_empty());

        let before = folder_fingerprint(&ext_dir);
        std::fs::write(folder.join("recenti.ps1"), "echo ciao di nuovo").unwrap();
        let after = folder_fingerprint(&ext_dir);
        assert_ne!(before, after);
        assert_eq!(folder_fingerprint(&dir.join("manca")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_reads_disabled_and_timeout_and_keeps_other_keys() {
        let mut root = serde_json::json!({"nokk": {"desktop": "on"}});
        let default = ExtensionsConfig::from_root(&root);
        assert_eq!(default.timeout, DEFAULT_TIMEOUT);
        assert!(default.disabled.is_empty());
        assert!(default.enabled("qualsiasi"));

        set_disabled(&mut root, "recenti", false);
        set_disabled(&mut root, "recenti", false);
        root["extensions"]["timeout"] = serde_json::json!(999);
        let config = ExtensionsConfig::from_root(&root);
        assert_eq!(config.disabled, vec!["recenti"]);
        assert_eq!(config.timeout, MAX_TIMEOUT);
        assert!(!config.enabled("RECENTI"));
        assert_eq!(root["nokk"]["desktop"], serde_json::json!("on"));

        set_disabled(&mut root, "recenti", true);
        assert!(ExtensionsConfig::from_root(&root).enabled("recenti"));
        root["extensions"]["timeout"] = serde_json::json!(0);
        assert_eq!(ExtensionsConfig::from_root(&root).timeout, MIN_TIMEOUT);
    }

    #[test]
    fn script_commands_depend_on_the_type_and_platform() {
        let ps1 = Path::new("C:\\ext\\a.ps1");
        let windows = script_command(ps1, Platform::Windows).unwrap();
        assert_eq!(windows[0], "powershell");
        assert!(windows.contains(&"-File".to_owned()));
        assert_eq!(script_command(ps1, Platform::Linux).unwrap()[0], "pwsh");
        assert_eq!(
            script_command(Path::new("C:\\ext\\a.bat"), Platform::Windows).unwrap(),
            vec!["cmd", "/C", "C:\\ext\\a.bat"]
        );
        assert!(script_command(Path::new("a.cmd"), Platform::Linux).is_err());
        assert_eq!(
            script_command(Path::new("C:\\ext\\a.exe"), Platform::Windows).unwrap(),
            vec!["C:\\ext\\a.exe"]
        );
        assert_eq!(
            script_command(Path::new("C:\\ext\\a.py"), Platform::Windows).unwrap(),
            vec!["python", "C:\\ext\\a.py"]
        );
        assert!(script_command(Path::new("a.txt"), Platform::Windows).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn process_gets_environment_stdout_and_stderr() {
        let argv: Vec<String> = ["sh", "-c", "printf '%s|%s|%s' \"$NOKK_EXTENSION_DIR\" \"$NOKK_LAUNCHER_QUERY\" \"$NOKK_EXTENSION_COMMAND\"; echo err >&2"]
            .iter()
            .map(|part| (*part).to_owned())
            .collect();
        let env = vec![
            ("NOKK_EXTENSION_DIR".to_owned(), "/tmp/ext".to_owned()),
            ("NOKK_LAUNCHER_QUERY".to_owned(), "ciao mondo".to_owned()),
            ("NOKK_EXTENSION_COMMAND".to_owned(), "list".to_owned()),
        ];
        let output = run_process(&argv, &env, Duration::from_secs(5));
        assert!(!output.timed_out);
        assert!(output.spawn_error.is_none());
        assert_eq!(output.stdout, "/tmp/ext|ciao mondo|list");
        assert_eq!(output.stderr.trim(), "err");
        assert_eq!(output.status, Some(0));
    }

    #[cfg(not(windows))]
    #[test]
    fn process_is_killed_after_the_timeout() {
        let argv: Vec<String> = ["sh", "-c", "exec sleep 5"]
            .iter()
            .map(|part| (*part).to_owned())
            .collect();
        let output = run_process(&argv, &[], Duration::from_millis(200));
        assert!(output.timed_out);
        assert!(output.elapsed < Duration::from_secs(3));
    }

    #[test]
    fn stdout_protocol_reads_json_lines_and_plain_text() {
        let json_lines = concat!(
            "{\"title\":\"File uno\",\"subtitle\":\"C:\\\\Download\",\"icon\":\"F\",\"action\":{\"command\":\"open\",\"query\":\"uno\"}}\n",
            "{\"title\":\"Sito\",\"action\":{\"url\":\"https://example.com\"}}\n",
            "{\"title\":\"Cartella\",\"action\":{\"open\":\"C:\\\\Download\"}}\n",
            "{\"title\":\"Testo\",\"action\":{\"copy\":\"ciao\"}}\n",
            "{\"title\":\"Niente azione\"}\n"
        );
        let ExtensionOutput::List(items) = parse_stdout(json_lines).unwrap() else {
            panic!("attesa lista");
        };
        assert_eq!(items.len(), 5);
        assert_eq!(items[0].title, "File uno");
        assert_eq!(items[0].subtitle, "C:\\Download");
        assert_eq!(items[0].icon, "F");
        assert_eq!(
            items[0].action,
            ExtensionItemAction::Command {
                command: "open".to_owned(),
                query: "uno".to_owned(),
            }
        );
        assert_eq!(
            items[1].action,
            ExtensionItemAction::Url {
                url: "https://example.com".to_owned(),
            }
        );
        assert_eq!(
            items[2].action,
            ExtensionItemAction::OpenFile {
                path: "C:\\Download".to_owned(),
            }
        );
        assert_eq!(
            items[3].action,
            ExtensionItemAction::Copy {
                text: "ciao".to_owned(),
            }
        );
        assert_eq!(items[4].action, ExtensionItemAction::None);

        assert_eq!(
            parse_stdout("  Ciao mondo  \nseconda riga\n").unwrap(),
            ExtensionOutput::Text("Ciao mondo\nseconda riga".to_owned())
        );
        assert_eq!(parse_stdout("").unwrap(), ExtensionOutput::Text(String::new()));
        assert!(parse_stdout("{\"title\":\"Senza chiusura\"").is_err());
        assert!(parse_stdout("{\"subtitle\":\"senza titolo\"}").is_err());
        assert_eq!(
            parse_stdout("{\"error\":\"Qualcosa è andato storto\"}").unwrap_err(),
            "Qualcosa è andato storto"
        );
        // BOM in testa (PowerShell/Blocco note): non rovina JSON né manifest.
        let ExtensionOutput::List(with_bom) =
            parse_stdout("\u{feff}{\"title\":\"Ciao\"}\n").unwrap()
        else {
            panic!("attesa lista con BOM");
        };
        assert_eq!(with_bom.len(), 1);
        assert_eq!(with_bom[0].title, "Ciao");
        let manifest = parse_manifest(
            "\u{feff}{\"title\": \"Con BOM\", \"commands\": [{\"name\": \"a\", \"title\": \"A\"}]}",
            "bom",
        )
        .unwrap();
        assert_eq!(manifest.title, "Con BOM");
    }

    #[test]
    fn output_errors_are_readable() {
        let base = RunOutput {
            status: Some(0),
            stdout: "ok".to_owned(),
            stderr: String::new(),
            timed_out: false,
            spawn_error: None,
            elapsed: Duration::ZERO,
        };
        assert_eq!(interpret_output(&base, 15), ExtensionOutput::Text("ok".to_owned()));

        let timeout = RunOutput {
            timed_out: true,
            status: None,
            stdout: String::new(),
            ..base.clone()
        };
        let ExtensionOutput::Error(message) = interpret_output(&timeout, 7) else {
            panic!("atteso errore");
        };
        assert!(message.contains("7 secondi"));

        let stderr = RunOutput {
            status: Some(1),
            stdout: String::new(),
            stderr: "comando non trovato".to_owned(),
            ..base.clone()
        };
        let ExtensionOutput::Error(message) = interpret_output(&stderr, 15) else {
            panic!("atteso errore");
        };
        assert!(message.contains("comando non trovato"));

        let exit = RunOutput {
            status: Some(3),
            stdout: String::new(),
            stderr: String::new(),
            ..base.clone()
        };
        assert!(matches!(interpret_output(&exit, 15), ExtensionOutput::Error(_)));

        let spawn = RunOutput::failed("Non riesco ad avviare".to_owned());
        assert_eq!(
            interpret_output(&spawn, 15),
            ExtensionOutput::Error("Non riesco ad avviare".to_owned())
        );
    }

    #[test]
    fn example_extensions_in_the_repo_have_valid_manifests() {
        for (folder, text) in [
            (
                "recent-downloads",
                include_str!("../extensions/recent-downloads/extension.json"),
            ),
            ("web-info", include_str!("../extensions/web-info/extension.json")),
            ("quick-links", include_str!("../extensions/quick-links/extension.json")),
        ] {
            let manifest = parse_manifest(text, folder).unwrap();
            assert_eq!(manifest.name, folder);
            assert!(!manifest.commands.is_empty());
            assert!(manifest.commands.iter().any(|command| !command.title.is_empty()));
            let script = manifest.script.as_deref().expect("script indicato");
            assert!(script.ends_with(".ps1"));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn process_timeout_also_stops_children_that_keep_the_pipe_open() {
        let argv: Vec<String> = ["sh", "-c", "sleep 5 & wait"]
            .iter()
            .map(|part| (*part).to_owned())
            .collect();
        let output = run_process(&argv, &[], Duration::from_millis(200));
        assert!(output.timed_out);
        assert!(
            output.elapsed < Duration::from_secs(3),
            "il timeout non ha chiuso i figli: {:?}",
            output.elapsed
        );
    }

    #[test]
    fn nokk_selects_dice_coin_timer_and_none() {
        let tools = vec![
            NokkTool {
                extension_id: "dado".to_owned(),
                extension_title: "Dado".to_owned(),
                command: "roll".to_owned(),
                command_title: "Tira un dado".to_owned(),
                description: "Tira un dado a sei facce".to_owned(),
                keywords: vec!["dado".to_owned(), "random".to_owned()],
                enabled: true,
                callable: true,
            },
            NokkTool {
                extension_id: "moneta".to_owned(),
                extension_title: "Moneta".to_owned(),
                command: "flip".to_owned(),
                command_title: "Lancia una moneta".to_owned(),
                description: "Testa o croce".to_owned(),
                keywords: vec!["moneta".to_owned(), "testa".to_owned(), "croce".to_owned()],
                enabled: true,
                callable: true,
            },
            NokkTool {
                extension_id: "cronometro".to_owned(),
                extension_title: "Cronometro".to_owned(),
                command: "start".to_owned(),
                command_title: "Avvia cronometro".to_owned(),
                description: "Conta il tempo".to_owned(),
                keywords: vec!["cronometro".to_owned(), "timer".to_owned()],
                enabled: true,
                callable: true,
            },
        ];
        assert_eq!(
            select_nokk_tool("tira un dado", &tools).map(|tool| tool.extension_id),
            Some("dado".to_owned())
        );
        assert_eq!(
            select_nokk_tool("lancia una moneta", &tools).map(|tool| tool.extension_id),
            Some("moneta".to_owned())
        );
        assert_eq!(
            select_nokk_tool("avvia il cronometro", &tools).map(|tool| tool.extension_id),
            Some("cronometro".to_owned())
        );
        assert!(select_nokk_tool("che tempo fa oggi", &tools).is_none());
        // Strumento disabilitato o non richiamabile non viene scelto.
        let mut disabled = tools.clone();
        disabled[0].enabled = false;
        assert!(select_nokk_tool("tira un dado", &disabled).is_none() ||
            select_nokk_tool("tira un dado", &disabled).map(|t| t.extension_id) != Some("dado".to_owned()));
    }

    #[test]
    fn nokk_disabled_toggle_excludes_extension() {
        let dir = temp_dir("nokk-toggle");
        let ext_dir = dir.join("ext");
        write_extension(
            &ext_dir,
            "dado",
            r#"{"title": "Dado", "commands": [{"name": "roll", "title": "Tira un dado", "keywords": ["dado"]}]}"#,
            Some(("dado.ps1", "echo 4")),
        );
        let extensions = discover_extensions(&ext_dir, &[]);
        let mut root = serde_json::json!({});
        set_nokk_disabled(&mut root, "dado", false);
        let config = ExtensionsConfig::from_root(&root);
        let tools = nokk_tools_with_config(&extensions, &config);
        assert!(tools.iter().all(|tool| !tool.enabled));
        set_nokk_disabled(&mut root, "dado", true);
        let config = ExtensionsConfig::from_root(&root);
        let tools = nokk_tools_with_config(&extensions, &config);
        assert!(tools.iter().all(|tool| tool.enabled));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn nokk_tool_runs_and_returns_result() {
        let dir = temp_dir("nokk-run");
        let ext_dir = dir.join("ext");
        let folder = write_extension(
            &ext_dir,
            "dado",
            r#"{"title": "Dado", "commands": [{"name": "roll", "title": "Tira un dado", "keywords": ["dado"]}]}"#,
            Some(("dado.py", "print(6)")),
        );
        let extensions = discover_extensions(&ext_dir, &[]);
        let extension = &extensions[0];
        let tool = NokkTool {
            extension_id: extension.id.clone(),
            extension_title: extension.manifest.title.clone(),
            command: "roll".to_owned(),
            command_title: "Tira un dado".to_owned(),
            description: String::new(),
            keywords: vec!["dado".to_owned()],
            enabled: true,
            callable: true,
        };
        let result = run_nokk_tool(&tool, extension, "tira un dado", 15, Platform::Linux).unwrap();
        assert_eq!(result.trim(), "6");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = folder;
    }

    #[test]
    fn bounded_output_caps_size_and_survives_non_utf8() {
        use std::io::Cursor;
        assert_eq!(
            read_bounded(Cursor::new(b"abc\xff".to_vec()), 10),
            "abc\u{fffd}"
        );
        let long = vec![b'a'; 100];
        assert_eq!(read_bounded(Cursor::new(long), 10).len(), 10);
        assert_eq!(read_bounded(Cursor::new(Vec::new()), 10), "");
        assert_eq!(
            read_bounded(Cursor::new(b"ciao".to_vec()), MAX_OUTPUT_BYTES),
            "ciao"
        );
    }

    #[test]
    fn readme_is_created_in_the_extensions_folder() {
        let dir = temp_dir("readme").join("extensions");
        assert!(ensure_readme(&dir));
        let text = std::fs::read_to_string(dir.join("README.md")).unwrap();
        assert!(text.contains("extension.json"));
        assert!(text.contains("NOKK_LAUNCHER_QUERY"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
