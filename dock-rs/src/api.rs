//! Client per l'API pubblica di NOKK, in Rust.
//!
//! Riprende il contratto del vecchio `nokk_dock/client.py`: `POST /api/v1/chat`
//! avvia un job, `GET /api/v1/jobs/{id}` lo segue fino a `complete`; alcune
//! risposte tornano già con `reply`. La chiave viaggia nell'header `X-API-Key`.
//!
//! Tutto gira su un thread: l'interfaccia riceve gli aggiornamenti come eventi.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Map, Value};

pub const API_PREFIX: &str = "/api/v1";
/// Ogni quanto interrogare un job in corso.
pub const POLL_INTERVAL: Duration = Duration::from_millis(700);
/// Attesa iniziale del server prima di passare a NOKK di riserva.
pub const FIRST_WAIT: Duration = Duration::from_secs(8);
/// Indirizzo del server principale di NOKK (quello di Franz).
pub const MAIN_SERVER: &str = "https://nokk.dpdns.org";
/// Attesa massima del controllo di salute di un server.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

/// Esito della richiesta: `Unreachable` se il server non si raggiunge o non
/// risponde entro l'attesa iniziale; `Auth` se la chiave non è accettata;
/// `Other` se ha risposto con un altro errore.
#[derive(Clone, Debug, PartialEq)]
pub enum AskError {
    Unreachable(String),
    Auth(String),
    Other(String),
}

impl AskError {
    pub fn message(&self) -> String {
        match self {
            Self::Unreachable(message) | Self::Auth(message) | Self::Other(message) => {
                message.clone()
            }
        }
    }

    /// Vero se la riserva può prendere il posto del server.
    pub fn is_unreachable(&self) -> bool {
        matches!(self, Self::Unreachable(_))
    }
}

/// Voce di `nokk.servers`: un indirizzo e, se indicata, la sua chiave.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerEntry {
    pub url: String,
    /// `Some` se la voce è un oggetto con il campo `api_key`.
    pub api_key: Option<String>,
}

/// Server pronto all'uso, con la chiave che gli appartiene.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerTarget {
    pub url: String,
    pub api_key: String,
}

/// Impostazioni lette da `dock.json` (sezione `nokk`).
#[derive(Clone, Debug)]
pub struct ApiConfig {
    pub base_url: String,
    /// Chiave del server locale in `base_url` (solo per quel server).
    pub api_key: String,
    /// Chiave separata per il server principale `MAIN_SERVER`.
    pub main_api_key: String,
    pub mode: String,
    pub timeout: Duration,
    /// Identificativo della bacheca di gruppo scelta (nokk.board_id).
    pub board_id: String,
    /// Gettone di accesso alla bacheca di gruppo (nokk.board_token).
    pub board_token: String,
    /// Server NOKK in ordine di priorità (`nokk.servers`). Vuoto: si usa
    /// solo `base_url`.
    pub servers: Vec<ServerEntry>,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8000".to_owned(),
            api_key: String::new(),
            main_api_key: String::new(),
            mode: String::new(),
            timeout: Duration::from_secs(240),
            board_id: String::new(),
            board_token: String::new(),
            servers: Vec::new(),
        }
    }
}

fn trim_url(value: &str) -> String {
    value.trim().trim_end_matches('/').to_owned()
}

fn parse_server_entries(list: &[Value]) -> Vec<ServerEntry> {
    let mut result: Vec<ServerEntry> = Vec::new();
    for item in list {
        let entry = match item {
            Value::String(value) => {
                let url = trim_url(value);
                (!url.is_empty()).then_some(ServerEntry {
                    url,
                    api_key: None,
                })
            }
            Value::Object(map) => {
                let url = map
                    .get("url")
                    .and_then(Value::as_str)
                    .map(trim_url)
                    .unwrap_or_default();
                if url.is_empty() {
                    None
                } else {
                    let api_key = map
                        .get("api_key")
                        .and_then(Value::as_str)
                        .map(|key| key.trim().to_owned());
                    Some(ServerEntry { url, api_key })
                }
            }
            _ => None,
        };
        if let Some(entry) = entry {
            if !result.iter().any(|existing| existing.url == entry.url) {
                result.push(entry);
            }
        }
    }
    result
}

/// Senza `nokk.servers`: prima il server principale, poi il server in `base_url`
/// (di solito quello locale).
fn default_servers(base_url: &str) -> Vec<ServerEntry> {
    [MAIN_SERVER, base_url]
        .into_iter()
        .map(trim_url)
        .filter(|url| !url.is_empty())
        .fold(Vec::new(), |mut result, url| {
            if !result.iter().any(|entry: &ServerEntry| entry.url == url) {
                result.push(ServerEntry { url, api_key: None });
            }
            result
        })
}

impl ApiConfig {
    /// Legge `nokk.base_url`, `nokk.servers`, `nokk.api_key`, `nokk.main_api_key`,
    /// `nokk.mode` e `nokk.timeout`.
    pub fn from_value(root: &Value) -> Self {
        let mut config = Self::default();
        let Some(nokk) = root.get("nokk").and_then(Value::as_object) else {
            return config;
        };
        if let Some(value) = nokk.get("base_url").and_then(Value::as_str) {
            let trimmed = trim_url(value);
            if !trimmed.is_empty() {
                config.base_url = trimmed;
            }
        }
        if let Some(value) = nokk.get("api_key").and_then(Value::as_str) {
            config.api_key = value.trim().to_owned();
        }
        if let Some(value) = nokk.get("main_api_key").and_then(Value::as_str) {
            config.main_api_key = value.trim().to_owned();
        }
        if let Some(list) = nokk.get("servers").and_then(Value::as_array) {
            config.servers = parse_server_entries(list);
        }
        if config.servers.is_empty() {
            config.servers = default_servers(&config.base_url);
        }
        if let Some(value) = nokk.get("mode").and_then(Value::as_str) {
            config.mode = value.trim().to_owned();
        }
        if let Some(value) = nokk.get("timeout").and_then(Value::as_u64) {
            config.timeout = Duration::from_secs(value.clamp(30, 900));
        }
        if let Some(value) = nokk.get("board_id").and_then(Value::as_str) {
            config.board_id = value.trim().to_owned();
        }
        if let Some(value) = nokk.get("board_token").and_then(Value::as_str) {
            config.board_token = value.trim().to_owned();
        }
        config
    }

    /// Legge il file di configurazione del dock; i default se non esiste.
    #[cfg(test)]
    pub fn from_file(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(value) => Self::from_value(&value),
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    /// Server in ordine di priorità con la rispettiva chiave:
    /// - una voce oggetto usa la propria `api_key`;
    /// - una voce stringa del server principale usa `nokk.main_api_key`;
    /// - una voce stringa di `nokk.base_url` usa `nokk.api_key`;
    /// - ogni altro server senza chiave propria non è utilizzabile.
    pub fn servers_in_order(&self) -> Vec<ServerTarget> {
        let base_url = trim_url(&self.base_url);
        let entries: Vec<ServerEntry> = if !self.servers.is_empty() {
            self.servers.clone()
        } else if !base_url.is_empty() {
            vec![ServerEntry {
                url: base_url.clone(),
                api_key: None,
            }]
        } else {
            Vec::new()
        };
        let mut result: Vec<ServerTarget> = Vec::new();
        for entry in entries {
            let url = trim_url(&entry.url);
            if url.is_empty() || result.iter().any(|existing| existing.url == url) {
                continue;
            }
            let api_key = match &entry.api_key {
                Some(key) => key.trim().to_owned(),
                None if url == MAIN_SERVER => self.main_api_key.trim().to_owned(),
                None if url == base_url => self.api_key.trim().to_owned(),
                None => String::new(),
            };
            result.push(ServerTarget { url, api_key });
        }
        result
    }

    pub fn has_any_key(&self) -> bool {
        !self.api_key.trim().is_empty()
            || !self.main_api_key.trim().is_empty()
            || self.servers.iter().any(|entry| {
                entry
                    .api_key
                    .as_deref()
                    .map(|key| !key.trim().is_empty())
                    .unwrap_or(false)
            })
    }

    pub fn configured(&self) -> bool {
        self.servers_in_order()
            .iter()
            .any(|server| !server.api_key.is_empty())
    }
}

/// Percorso di `dock.json`: XDG su Linux, APPDATA su Windows, come il dock.
pub fn config_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("NOKK_DOCK_CONFIG") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if cfg!(windows) {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| {
            format!(
                "{}\\AppData\\Roaming",
                std::env::var("USERPROFILE").unwrap_or_default()
            )
        });
        return Path::new(&base).join("nokk").join("dock.json");
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            format!("{}/.config", std::env::var("HOME").unwrap_or_default())
        });
    Path::new(&base).join("nokk").join("dock.json")
}

/// Immagine pronta per l'API: base64 + mime, come si aspetta `attachments`.
#[derive(Clone)]
pub struct ImageData {
    pub name: String,
    pub mime_type: String,
    pub data: String,
}

pub fn mime_for(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "image/png"
    }
}

/// Legge un'immagine da disco e la prepara per l'API.
pub fn image_from_file(path: &str) -> Result<ImageData, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("Immagine non leggibile ({error})."))?;
    if bytes.is_empty() {
        return Err("L'immagine è vuota.".to_owned());
    }
    let name = Path::new(path)
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "screenshot.png".to_owned());
    Ok(ImageData {
        mime_type: mime_for(&name).to_owned(),
        name,
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

/// Aggiornamenti mandati all'interfaccia mentre la richiesta procede.
#[derive(Debug)]
pub enum AskEvent {
    Status(String),
    Partial(String),
    /// La risposta in arrivo viene da NOKK di riserva.
    Fallback,
    Reply(String),
    Error(String),
}

fn message_for(body: &Value) -> String {
    ["error", "detail"]
        .iter()
        .find_map(|key| body.get(*key).and_then(Value::as_str))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
}

/// Traduce lo stato HTTP in una frase utile, come faceva il dock Python.
pub fn error_message(status: u16, body: &Value) -> String {
    let detail = message_for(body);
    match status {
        401 => "Chiave API non valida. Creala in NOKK → Impostazioni → API.".to_owned(),
        403 => "L'API di NOKK è disattivata. Attivala in NOKK → Impostazioni → API.".to_owned(),
        404 => {
            if detail.is_empty() {
                "Richiesta non trovata su NOKK.".to_owned()
            } else {
                detail
            }
        }
        409 => {
            if detail.is_empty() {
                "Configura provider e chiave AI in NOKK prima di chiedere.".to_owned()
            } else {
                detail
            }
        }
        429 => "Troppe richieste: NOKK accetta 60 chiamate al minuto. Riprova tra poco.".to_owned(),
        502 | 503 => {
            if detail.is_empty() {
                "Il provider AI di NOKK non è disponibile in questo momento.".to_owned()
            } else {
                detail
            }
        }
        400 => {
            if detail.is_empty() {
                "La richiesta non è valida.".to_owned()
            } else {
                detail
            }
        }
        status if status >= 500 => {
            if detail.is_empty() {
                format!("NOKK ha risposto con un errore interno ({status}).")
            } else {
                detail
            }
        }
        status => {
            if detail.is_empty() {
                format!("NOKK ha risposto {status}.")
            } else {
                detail
            }
        }
    }
}

fn parse(body: &str) -> Value {
    serde_json::from_str::<Value>(body)
        .ok()
        .filter(Value::is_object)
        .unwrap_or(Value::Object(Map::new()))
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        // Gli errori HTTP non sono eccezioni: il corpo spiega cosa è successo.
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

/// Esegue la richiesta e restituisce stato + JSON, senza giudicare lo stato.
fn call(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    api_key: &str,
    payload: Option<&Value>,
) -> Result<(u16, Value), String> {
    let response = match (method, payload) {
        ("POST", Some(value)) => {
            let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
            let mut request = agent.post(url);
            if !api_key.is_empty() {
                request = request.header("X-API-Key", api_key);
            }
            request
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .header("User-Agent", "nokk-dock-rs/0.1")
                .send(body)
        }
        _ => {
            let mut request = agent.get(url);
            if !api_key.is_empty() {
                request = request.header("X-API-Key", api_key);
            }
            request.header("Accept", "application/json").call()
        }
    };
    match response {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let text = response.body_mut().read_to_string().unwrap_or_default();
            Ok((status, parse(&text)))
        }
        Err(error) => Err(connection_message(&error)),
    }
}

/// GET JSON non autenticato: lo usano meteo e geocodifica di Open-Meteo.
/// Scarica un file binario (la copertina dell'album) senza passare dal JSON.
pub fn http_bytes(url: &str, timeout: Duration) -> Result<Vec<u8>, String> {
    let agent = agent(timeout);
    let mut response = agent
        .get(url)
        .header("User-Agent", "nokk-dock-rs/0.1")
        .call()
        .map_err(|error| connection_message(&error))?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(format!("copertina: risposta {status}"));
    }
    response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|error| format!("copertina non scaricata ({error})"))
}

pub fn http_json(url: &str, timeout: Duration) -> Result<Value, String> {
    let agent = agent(timeout);
    let mut response = agent
        .get(url)
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .call()
        .map_err(|error| connection_message(&error))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("Open-Meteo ha risposto {status}."));
    }
    Ok(parse(&text))
}

fn connection_message(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "NOKK non ha risposto in tempo.".to_owned(),
        ureq::Error::Io(io_error) => format!("Connessione a NOKK non riuscita ({io_error})."),
        other => format!("NOKK non è raggiungibile ({other})."),
    }
}

fn messages(text: &str, image: Option<&ImageData>, history: &[(String, String)]) -> Vec<Value> {
    let mut messages: Vec<Value> = history
        .iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect();
    let question = if text.trim().is_empty() {
        "Descrivi questa immagine."
    } else {
        text.trim()
    };
    let mut user = Map::new();
    user.insert("role".to_owned(), json!("user"));
    user.insert("content".to_owned(), json!(question));
    if let Some(image) = image {
        user.insert(
            "attachments".to_owned(),
            json!([{
                "kind": "image",
                "name": image.name,
                "mime_type": image.mime_type,
                "data": image.data,
            }]),
        );
    }
    messages.push(Value::Object(user));
    messages
}

/// Invia la domanda e aspetta la risposta completa, segnalando lo stato.
///
/// `on_event` viene chiamato dal thread della richiesta: niente UI dentro.
pub fn ask(
    config: &ApiConfig,
    text: &str,
    image: Option<&ImageData>,
    history: &[(String, String)],
    on_event: &dyn Fn(AskEvent),
) -> Result<String, String> {
    ask_ex(config, text, image, history, on_event).map_err(|error| error.message())
}

/// Come `ask`, ma distingue il server irraggiungibile (o muto per 8 secondi)
/// dagli errori HTTP: solo il primo caso può passare a NOKK di riserva.
pub fn ask_ex(
    config: &ApiConfig,
    text: &str,
    image: Option<&ImageData>,
    history: &[(String, String)],
    on_event: &dyn Fn(AskEvent),
) -> Result<String, AskError> {
    ask_ex_with_first_wait(config, FIRST_WAIT, text, image, history, on_event)
}

/// Vero se il server risponde a `/api/health` (un 2xx/3xx/4xx vuol dire che
/// il server c'è; 5xx o nessuna risposta vuol dire che non è disponibile).
fn server_healthy(server: &str, timeout: Duration) -> bool {
    if timeout.is_zero() {
        return false;
    }
    let agent = agent(timeout);
    let url = format!("{}/api/health", server.trim_end_matches('/'));
    matches!(
        agent
            .get(&url)
            .header("Accept", "application/json")
            .header("User-Agent", "nokk-dock-rs/0.1")
            .call(),
        Ok(response) if response.status().as_u16() < 500
    )
}

pub(crate) fn ask_ex_with_first_wait(
    config: &ApiConfig,
    first_wait: Duration,
    text: &str,
    image: Option<&ImageData>,
    history: &[(String, String)],
    on_event: &dyn Fn(AskEvent),
) -> Result<String, AskError> {
    let servers = config.servers_in_order();
    if servers.is_empty() {
        return Err(AskError::Other(
            "Indica l'indirizzo di NOKK in dock.json.".to_owned(),
        ));
    }
    if !config.configured() {
        return Err(AskError::Other(
            "Chiave API mancante: creala in NOKK -> Impostazioni -> API.".to_owned(),
        ));
    }
    let timeout = config.timeout;
    // La prima risposta (o l'avvio del job) deve arrivare entro l'attesa
    // iniziale; dopo, il polling usa il timeout normale.
    let first_agent = agent(timeout.min(first_wait));
    let agent = agent(timeout);
    let mut payload = Map::new();
    payload.insert("messages".to_owned(), json!(messages(text, image, history)));
    if !config.mode.trim().is_empty() {
        payload.insert("mode".to_owned(), json!(config.mode.trim()));
    }
    let payload = Value::Object(payload);
    on_event(AskEvent::Status("NOKK sta pensando…".to_owned()));
    let health_timeout = first_wait.min(HEALTH_TIMEOUT);
    let mut unreachable_error = "NOKK non è raggiungibile: nessun server risponde.".to_owned();
    let mut auth_error: Option<String> = None;
    for server in servers {
        // Ogni server usa solo la propria chiave: senza chiave si salta.
        if server.api_key.is_empty() {
            continue;
        }
        if !server_healthy(&server.url, health_timeout) {
            continue;
        }
        match ask_on_server(
            &first_agent,
            &agent,
            &server.url,
            &server.api_key,
            &payload,
            timeout,
            on_event,
        ) {
            Ok(reply) => return Ok(reply),
            Err(AskError::Unreachable(message)) => {
                // Il server era sano al controllo ma è caduto durante la
                // richiesta: si prova il successivo in ordine di priorità.
                unreachable_error = message;
            }
            Err(AskError::Auth(message)) => {
                // La chiave di questo server non è accettata: si prova il
                // successivo con la sua chiave, senza fermare la richiesta.
                auth_error = Some(message);
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(message) = auth_error {
        return Err(AskError::Auth(message));
    }
    Err(AskError::Unreachable(unreachable_error))
}

/// Manda la richiesta di chat al server scelto e segue il job fino alla fine.
fn ask_on_server(
    first_agent: &ureq::Agent,
    agent: &ureq::Agent,
    server: &str,
    api_key: &str,
    payload: &Value,
    timeout: Duration,
    on_event: &dyn Fn(AskEvent),
) -> Result<String, AskError> {
    let url = format!("{server}{API_PREFIX}/chat");
    let (status, body) = call(first_agent, "POST", &url, api_key, Some(payload))
        .map_err(AskError::Unreachable)?;
    if status == 401 || status == 403 {
        return Err(AskError::Auth(error_message(status, &body)));
    }
    if status >= 400 {
        return Err(AskError::Other(error_message(status, &body)));
    }
    let Some(job_id) = body.get("job_id").map(|value| value.to_string()) else {
        return match body.get("reply").and_then(Value::as_str) {
            Some(reply) if !reply.is_empty() => Ok(reply.to_owned()),
            _ => Err(AskError::Other(
                "NOKK non ha avviato la richiesta.".to_owned(),
            )),
        };
    };
    let job_id = job_id.trim_matches('"').to_owned();
    wait_job(agent, server, api_key, &job_id, timeout, on_event)
}

fn wait_job(
    agent: &ureq::Agent,
    server: &str,
    api_key: &str,
    job_id: &str,
    timeout: Duration,
    on_event: &dyn Fn(AskEvent),
) -> Result<String, AskError> {
    let deadline = Instant::now() + timeout;
    let mut last_partial = String::new();
    let url = format!("{server}{API_PREFIX}/jobs/{job_id}");
    while Instant::now() < deadline {
        let (status, body) = call(agent, "GET", &url, api_key, None)
            .map_err(AskError::Unreachable)?;
        if status == 401 || status == 403 {
            return Err(AskError::Auth(error_message(status, &body)));
        }
        if status >= 400 {
            return Err(AskError::Other(error_message(status, &body)));
        }
        match body.get("status").and_then(Value::as_str) {
            Some("complete") => {
                return Ok(body
                    .get("reply")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned());
            }
            Some("failed") => {
                let message = body
                    .get("error")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("NOKK non è riuscito a rispondere.");
                return Err(AskError::Other(message.to_owned()));
            }
            Some("cancelled") => {
                return Err(AskError::Other("Richiesta annullata.".to_owned()));
            }
            Some("awaiting_approval") => {
                return Err(AskError::Other(
                    "NOKK attende l'approvazione di un comando: aprilo nel \
                            browser per confermare, poi riprova."
                        .to_owned(),
                ));
            }
            _ => {
                let partial = body
                    .get("partial_reply")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !partial.is_empty() && partial != last_partial {
                    last_partial = partial.to_owned();
                    on_event(AskEvent::Partial(partial.to_owned()));
                }
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    Err(AskError::Other(
        "NOKK non ha risposto entro il tempo massimo. Controlla la pagina di NOKK.".to_owned(),
    ))
}

/// Manda un file o del testo a un contatto NOKK tramite il server.
///
/// `kind` è "text" o "file". Con `kind = "file"` legge il file indicato da
/// `file_path`, lo codifica in base64 e lo manda come allegato. Restituisce
/// il messaggio di esito del server, oppure un errore leggibile.
pub fn send_transfer(
    config: &ApiConfig,
    recipient: &str,
    kind: &str,
    text: &str,
    file_path: Option<&str>,
) -> Result<String, String> {
    if !config.configured() {
        return Err("Server NOKK non configurato: imposta base_url e api_key in dock.json.".to_owned());
    }
    let recipient = recipient.trim();
    if recipient.is_empty() {
        return Err("Scegli un destinatario.".to_owned());
    }
    let mut payload = serde_json::json!({
        "to": recipient,
        "kind": kind,
        "text": text.trim(),
    });
    if kind == "file" {
        let path = file_path
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Scegli un file da inviare.".to_owned())?;
        let bytes = std::fs::read(path).map_err(|error| format!("File non leggibile ({error})."))?;
        if bytes.is_empty() {
            return Err("Il file è vuoto.".to_owned());
        }
        let name = std::path::Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_owned());
        payload["file_name"] = serde_json::Value::String(name.clone());
        payload["mime_type"] = serde_json::Value::String(mime_for(&name).to_owned());
        payload["file_data"] = serde_json::Value::String(
            base64::engine::general_purpose::STANDARD.encode(bytes),
        );
    }
    let url = format!("{}/api/v1/transfer", config.base_url);
    let (status, body) = call(&agent(config.timeout), "POST", &url, &config.api_key, Some(&payload))?;
    if status >= 400 {
        return Err(error_message(status, &body));
    }
    let message = body
        .get("message")
        .or_else(|| body.get("status"))
        .or_else(|| body.get("reply"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Inviato.");
    Ok(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::sync::Arc;

    /// Legge una richiesta HTTP dal flusso (intestazioni e corpo).
    fn read_request(stream: &std::net::TcpStream) -> String {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            request.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut length = 0usize;
        for header in request.lines() {
            if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        let mut payload = vec![0u8; length];
        if length > 0 {
            use std::io::Read;
            let _ = reader.read_exact(&mut payload);
        }
        request.push_str(&String::from_utf8_lossy(&payload));
        request
    }

    fn write_response(mut stream: std::net::TcpStream, status: u16, body: &str) {
        let response = format!(
            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }

    /// Server usa-e-getta: `GET /api/health` risponde sempre 200; le altre
    /// richieste consumano le risposte in coda.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let responses = Arc::new(responses);
        std::thread::spawn(move || {
            let mut next = 0usize;
            while next < responses.len() {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request(&stream);
                let first_line = request.lines().next().unwrap_or_default().to_owned();
                if first_line.starts_with("GET /api/health ") {
                    write_response(stream, 200, r#"{"ok":true}"#);
                    continue;
                }
                let (status, body) = responses[next];
                next += 1;
                let _ = tx.send(request);
                write_response(stream, status, body);
            }
        });
        (format!("http://127.0.0.1:{port}"), rx)
    }

    /// Server con salute comandabile: `/api/health` dà 200 se `healthy` è
    /// vero, altrimenti 503; alla chat risponde con `reply`.
    fn serve_switchable(
        healthy: Arc<std::sync::atomic::AtomicBool>,
        reply: &'static str,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || loop {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let request = read_request(&stream);
            let first_line = request.lines().next().unwrap_or_default().to_owned();
            if first_line.starts_with("GET /api/health ") {
                if healthy.load(std::sync::atomic::Ordering::Relaxed) {
                    write_response(stream, 200, r#"{"ok":true}"#);
                } else {
                    write_response(stream, 503, r#"{"error":"giu"}"#);
                }
            } else if first_line.starts_with("POST /api/v1/chat ") {
                let _ = tx.send(request);
                write_response(stream, 200, &format!(r#"{{"reply":"{reply}"}}"#));
            } else {
                write_response(stream, 404, r#"{"error":"non trovato"}"#);
            }
        });
        (format!("http://127.0.0.1:{port}"), rx)
    }

    /// Indirizzo di una porta locale chiusa: si rifiuta la connessione.
    fn closed_base() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}")
    }

    fn config(base: String) -> ApiConfig {
        ApiConfig {
            base_url: base,
            api_key: "nokk_test".to_owned(),
            ..ApiConfig::default()
        }
    }

    #[test]
    fn reads_the_dock_config_file() {
        let temp = std::env::temp_dir().join(format!("nokk-api-{}.json", std::process::id()));
        std::fs::write(
            &temp,
            r#"{"nokk":{"base_url":"http://10.0.0.5:9000/","api_key":" nokk_abc ","mode":"codice","timeout":60}}"#,
        )
        .unwrap();
        let config = ApiConfig::from_file(&temp);
        assert_eq!(config.base_url, "http://10.0.0.5:9000");
        assert_eq!(config.api_key, "nokk_abc");
        assert_eq!(config.mode, "codice");
        assert_eq!(config.timeout, Duration::from_secs(60));
        assert!(config.configured());
        let _ = std::fs::remove_file(&temp);
    }

    #[test]
    fn missing_config_file_keeps_defaults() {
        let config = ApiConfig::from_file(Path::new("/nonexistent/dock.json"));
        assert_eq!(config.base_url, "http://127.0.0.1:8000");
        assert!(!config.configured());
    }

    #[test]
    fn desktop_mode_is_not_sent_to_the_server() {
        let (base, requests) = serve(vec![(200, r#"{"reply":"Ciao."}"#)]);
        ask(&config(base), "Apri Blocco note", None, &[], &|_event| {}).unwrap();
        let request = requests.recv().unwrap();
        assert!(!request.contains("desktop_mode"), "{request}");
    }

    #[test]
    fn server_approval_still_points_to_the_browser() {
        let (base, _requests) = serve(vec![
            (200, r#"{"job_id":"job-1"}"#),
            (200, r#"{"status":"awaiting_approval"}"#),
        ]);
        let error = ask(&config(base), "Comando", None, &[], &|_event| {}).unwrap_err();
        assert!(error.contains("browser"), "{error}");
    }

    #[test]
    fn direct_reply_needs_no_polling() {
        let (base, _requests) = serve(vec![(200, r#"{"reply":"Ciao dal server."}"#)]);
        let reply = ask(&config(base), "Ciao", None, &[], &|_event| {}).unwrap();
        self::tests::assert_eq_str(&reply, "Ciao dal server.");
    }

    #[test]
    fn job_is_polled_until_complete() {
        let (base, requests) = serve(vec![
            (200, r#"{"job_id":"job-1"}"#),
            (200, r#"{"status":"running","partial_reply":"Scrivo"}"#),
            (200, r#"{"status":"complete","reply":"Fatto."}"#),
        ]);
        let events = std::sync::Mutex::new(Vec::new());
        let reply = ask(&config(base), "Ciao", None, &[], &|event| {
            events.lock().unwrap().push(format!("{event:?}"));
        })
        .unwrap();
        self::tests::assert_eq_str(&reply, "Fatto.");
        let first = requests.recv().unwrap();
        assert!(first.contains("X-API-Key: nokk_test") || first.to_ascii_lowercase().contains("x-api-key: nokk_test"));
        assert!(first.contains("\"messages\""));
        let third = requests.recv().unwrap();
        assert!(third.contains("/api/v1/chat") || third.contains("/api/v1/jobs"));
        let events = events.lock().unwrap();
        assert!(events.iter().any(|event| event.contains("Scrivo")));
    }

    #[test]
    fn unauthorized_turn_into_a_readable_message() {
        let (base, _requests) = serve(vec![(401, r#"{"error":"no"}"#)]);
        let error = ask(&config(base), "Ciao", None, &[], &|_event| {}).unwrap_err();
        self::tests::assert_eq_str(&error, "Chiave API non valida. Creala in NOKK → Impostazioni → API.");
    }

    #[test]
    fn missing_api_key_is_reported_before_any_request() {
        let config = ApiConfig {
            base_url: "http://127.0.0.1:1".to_owned(),
            ..ApiConfig::default()
        };
        let error = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(error.contains("Chiave API mancante"));
    }

    #[test]
    fn image_becomes_a_base64_attachment() {
        let temp = std::env::temp_dir().join(format!("nokk-shot-test-{}.png", std::process::id()));
        std::fs::write(&temp, b"\x89PNG\r\n\x1a\n").unwrap();
        let image = image_from_file(temp.to_str().unwrap()).unwrap();
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.data, "iVBORw0KGgo=");
        let messages = messages("Guarda", Some(&image), &[]);
        assert!(messages[0]["attachments"][0]["data"].is_string());
        let _ = std::fs::remove_file(&temp);
    }

    #[test]
    fn the_first_wait_is_eight_seconds() {
        assert_eq!(FIRST_WAIT, Duration::from_secs(8));
    }

    #[test]
    fn connection_error_is_unreachable_for_the_fallback() {
        let config = ApiConfig {
            base_url: "http://127.0.0.1:1".to_owned(),
            api_key: "nokk_test".to_owned(),
            ..ApiConfig::default()
        };
        let error = ask_ex(&config, "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(error.is_unreachable(), "{error:?}");
    }

    fn endpoint(url: &str, key: &str) -> ServerEntry {
        ServerEntry {
            url: url.to_owned(),
            api_key: Some(key.to_owned()),
        }
    }

    #[test]
    fn servers_use_main_then_configured_base_url() {
        let root: Value = serde_json::from_str(
            r#"{"nokk":{"base_url":"http://127.0.0.1:8000/","api_key":"k"}}"#,
        )
        .unwrap();
        let config = ApiConfig::from_value(&root);
        assert_eq!(
            config.servers,
            vec![
                ServerEntry {
                    url: MAIN_SERVER.to_owned(),
                    api_key: None
                },
                ServerEntry {
                    url: "http://127.0.0.1:8000".to_owned(),
                    api_key: None
                }
            ]
        );
        assert_eq!(
            config.servers_in_order(),
            vec![
                ServerTarget {
                    url: MAIN_SERVER.to_owned(),
                    api_key: String::new()
                },
                ServerTarget {
                    url: "http://127.0.0.1:8000".to_owned(),
                    api_key: "k".to_owned()
                }
            ]
        );
    }

    #[test]
    fn explicit_servers_keep_priority_without_duplicates() {
        let root: Value = serde_json::from_str(
            r#"{"nokk":{"base_url":"http://127.0.0.1:8000","api_key":"k","servers":[" https://nokk.dpdns.org/ ","http://127.0.0.1:8000/","https://nokk.dpdns.org"]}}"#,
        )
        .unwrap();
        let config = ApiConfig::from_value(&root);
        assert_eq!(
            config.servers,
            vec![
                ServerEntry {
                    url: "https://nokk.dpdns.org".to_owned(),
                    api_key: None
                },
                ServerEntry {
                    url: "http://127.0.0.1:8000".to_owned(),
                    api_key: None
                }
            ]
        );
    }

    #[test]
    fn main_server_is_preferred_when_it_is_healthy() {
        let (main, _main_requests) = serve(vec![(200, r#"{"reply":"Dal principale."}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Dal locale."}"#)]);
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        let reply = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(reply, "Dal principale.");
        assert!(local_requests.try_recv().is_err());
    }

    #[test]
    fn unreachable_main_uses_the_local_server() {
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Dal locale."}"#)]);
        let main = closed_base();
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        let reply = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(reply, "Dal locale.");
        let request = local_requests.recv().unwrap();
        assert!(request.starts_with("POST /api/v1/chat "));
        assert!(request.to_ascii_lowercase().contains("x-api-key: nokk_local"));
    }

    #[test]
    fn dock_returns_to_main_when_it_is_back() {
        let healthy = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (main, main_requests) = serve_switchable(healthy.clone(), "Principale di nuovo.");
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Locale."}"#)]);
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        let first = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(first, "Locale.");
        assert!(local_requests.try_recv().is_ok());
        healthy.store(true, std::sync::atomic::Ordering::Relaxed);
        let second = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(second, "Principale di nuovo.");
        let request = main_requests.recv().unwrap();
        assert!(request.starts_with("POST /api/v1/chat "));
        assert!(request.to_ascii_lowercase().contains("x-api-key: nokk_main"));
    }

    #[test]
    fn http_error_does_not_switch_to_the_next_server() {
        let (main, _main_requests) = serve(vec![(503, r#"{"error":"provider giu"}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Locale."}"#)]);
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        let error = ask_ex(&config, "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(!error.is_unreachable(), "{error:?}");
        assert!(error.message().contains("provider giu"), "{error:?}");
        assert!(local_requests.try_recv().is_err());
    }

    #[test]
    fn all_servers_down_is_unreachable_for_the_fallback() {
        let first = closed_base();
        let second = closed_base();
        let config = ApiConfig {
            servers: vec![endpoint(&first, "nokk_a"), endpoint(&second, "nokk_b")],
            api_key: "nokk_test".to_owned(),
            ..ApiConfig::default()
        };
        let error = ask_ex(&config, "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(error.is_unreachable(), "{error:?}");
    }

    #[test]
    fn main_key_and_local_key_are_resolved_separately() {
        let root: Value = serde_json::from_str(
            r#"{"nokk":{"base_url":"http://127.0.0.1:8000","api_key":"nokk_local","main_api_key":"nokk_main"}}"#,
        )
        .unwrap();
        let config = ApiConfig::from_value(&root);
        assert_eq!(
            config.servers_in_order(),
            vec![
                ServerTarget {
                    url: MAIN_SERVER.to_owned(),
                    api_key: "nokk_main".to_owned()
                },
                ServerTarget {
                    url: "http://127.0.0.1:8000".to_owned(),
                    api_key: "nokk_local".to_owned()
                }
            ]
        );
        assert!(config.configured());
    }

    #[test]
    fn each_server_receives_its_own_key() {
        let (main, main_requests) = serve(vec![(200, r#"{"reply":"Principale."}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Locale."}"#)]);
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        let request = main_requests.try_recv().unwrap();
        assert!(
            request.to_ascii_lowercase().contains("x-api-key: nokk_main"),
            "{request}"
        );
        assert!(!request.contains("nokk_local"), "{request}");
        assert!(local_requests.try_recv().is_err());
    }

    #[test]
    fn object_server_uses_its_own_key_not_the_local_one() {
        let (other, other_requests) = serve(vec![(200, r#"{"reply":"Altro server."}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Locale."}"#)]);
        let root: Value = serde_json::from_str(&format!(
            r#"{{"nokk":{{"base_url":"{}","api_key":"nokk_local","servers":[{{"url":"{}","api_key":"nokk_other"}}]}}}}"#,
            local, other
        ))
        .unwrap();
        let config = ApiConfig::from_value(&root);
        let reply = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(reply, "Altro server.");
        let request = other_requests.try_recv().unwrap();
        assert!(
            request.to_ascii_lowercase().contains("x-api-key: nokk_other"),
            "{request}"
        );
        assert!(!request.contains("nokk_local"), "{request}");
        assert!(local_requests.try_recv().is_err());
    }

    #[test]
    fn missing_main_key_skips_the_main_server() {
        let (main, main_requests) = serve(vec![(200, r#"{"reply":"Non deve rispondere."}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Dal locale."}"#)]);
        let config = ApiConfig {
            servers: vec![
                ServerEntry {
                    url: main.clone(),
                    api_key: None,
                },
                ServerEntry {
                    url: local.clone(),
                    api_key: None,
                },
            ],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: String::new(),
            ..ApiConfig::default()
        };
        let reply = ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(reply, "Dal locale.");
        let request = local_requests.try_recv().unwrap();
        assert!(
            request.to_ascii_lowercase().contains("x-api-key: nokk_local"),
            "{request}"
        );
        assert!(main_requests.try_recv().is_err());
    }

    #[test]
    fn unauthorized_main_falls_back_to_the_local_server() {
        let (main, main_requests) = serve(vec![(401, r#"{"error":"Chiave API mancante o non valida."}"#)]);
        let (local, local_requests) = serve(vec![(200, r#"{"reply":"Dal locale."}"#)]);
        let config = ApiConfig {
            servers: vec![endpoint(&main, "nokk_main"), endpoint(&local, "nokk_local")],
            base_url: local.clone(),
            api_key: "nokk_local".to_owned(),
            main_api_key: "nokk_main".to_owned(),
            ..ApiConfig::default()
        };
        let reply = ask_ex(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        assert_eq!(reply, "Dal locale.");
        let main_request = main_requests.try_recv().unwrap();
        assert!(
            main_request.to_ascii_lowercase().contains("x-api-key: nokk_main"),
            "{main_request}"
        );
        assert!(!main_request.contains("nokk_local"), "{main_request}");
        let local_request = local_requests.try_recv().unwrap();
        assert!(
            local_request.to_ascii_lowercase().contains("x-api-key: nokk_local"),
            "{local_request}"
        );
        assert!(!local_request.contains("nokk_main"), "{local_request}");
    }

    #[test]
    fn no_key_for_any_server_is_reported() {
        let (main, _main_requests) = serve(vec![(200, r#"{"reply":"no"}"#)]);
        let config = ApiConfig {
            servers: vec![ServerEntry {
                url: main,
                api_key: None,
            }],
            base_url: String::new(),
            api_key: "nokk_local".to_owned(),
            ..ApiConfig::default()
        };
        assert!(!config.configured());
        let error = ask_ex(&config, "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(error.message().contains("Chiave API mancante"), "{error:?}");
    }

    #[test]
    fn http_error_does_not_trigger_the_fallback() {
        let (base, _requests) = serve(vec![(503, r#"{"error":"provider giu"}"#)]);
        let error = ask_ex(&config(base), "Ciao", None, &[], &|_event| {}).unwrap_err();
        assert!(!error.is_unreachable(), "{error:?}");
        assert!(error.message().contains("provider giu"), "{error:?}");
    }

    #[test]
    fn silent_server_is_unreachable_after_the_first_wait() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                std::thread::sleep(Duration::from_millis(600));
                let mut stream = stream;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            }
        });
        let config = ApiConfig {
            base_url: format!("http://127.0.0.1:{port}"),
            api_key: "nokk_test".to_owned(),
            ..ApiConfig::default()
        };
        let started = Instant::now();
        let error = ask_ex_with_first_wait(
            &config,
            Duration::from_millis(120),
            "Ciao",
            None,
            &[],
            &|_event| {},
        )
        .unwrap_err();
        assert!(error.is_unreachable(), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn history_is_sent_before_the_question() {
        let history = vec![
            ("user".to_owned(), "prima".to_owned()),
            ("assistant".to_owned(), "risposta".to_owned()),
        ];
        let messages = messages("adesso", None, &history);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["content"], "prima");
        assert_eq!(messages[2]["content"], "adesso");
    }

    #[test]
    fn send_transfer_requires_configuration() {
        let config = ApiConfig::default();
        let error = send_transfer(&config, "Jennifer", "text", "ciao", None).unwrap_err();
        assert!(error.contains("non configurato"), "{error}");
    }

    #[test]
    fn send_transfer_requires_recipient() {
        let config = ApiConfig {
            base_url: "http://127.0.0.1:8000".to_owned(),
            api_key: "k".to_owned(),
            ..ApiConfig::default()
        };
        let error = send_transfer(&config, "  ", "text", "ciao", None).unwrap_err();
        assert!(error.contains("destinatario"), "{error}");
    }

    #[test]
    fn send_transfer_requires_a_file() {
        let config = ApiConfig {
            base_url: "http://127.0.0.1:8000".to_owned(),
            api_key: "k".to_owned(),
            ..ApiConfig::default()
        };
        let error = send_transfer(&config, "Jennifer", "file", "", None).unwrap_err();
        assert!(error.contains("file"), "{error}");
    }

    fn assert_eq_str(left: &str, right: &str) {
        assert_eq!(left, right);
    }
}
