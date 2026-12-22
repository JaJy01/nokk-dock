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

/// Impostazioni lette da `dock.json` (sezione `nokk`).
#[derive(Clone, Debug)]
pub struct ApiConfig {
    pub base_url: String,
    pub api_key: String,
    pub mode: String,
    pub timeout: Duration,
    /// Controllo del desktop: `off` (predefinito), `ask` o `on`.
    pub desktop: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8000".to_owned(),
            api_key: String::new(),
            mode: String::new(),
            timeout: Duration::from_secs(240),
            desktop: "off".to_owned(),
        }
    }
}

impl ApiConfig {
    /// Legge `nokk.base_url`, `nokk.api_key`, `nokk.mode`, `nokk.timeout` e
    /// `nokk.desktop` (`off` se manca).
    pub fn from_value(root: &Value) -> Self {
        let mut config = Self::default();
        let Some(nokk) = root.get("nokk").and_then(Value::as_object) else {
            return config;
        };
        if let Some(value) = nokk.get("base_url").and_then(Value::as_str) {
            let trimmed = value.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                config.base_url = trimmed.to_owned();
            }
        }
        if let Some(value) = nokk.get("api_key").and_then(Value::as_str) {
            config.api_key = value.trim().to_owned();
        }
        if let Some(value) = nokk.get("mode").and_then(Value::as_str) {
            config.mode = value.trim().to_owned();
        }
        if let Some(value) = nokk.get("timeout").and_then(Value::as_u64) {
            config.timeout = Duration::from_secs(value.clamp(30, 900));
        }
        if let Some(value) = nokk.get("desktop").and_then(Value::as_str) {
            let mode = value.trim();
            if matches!(mode, "off" | "ask" | "on") {
                config.desktop = mode.to_owned();
            }
        }
        config
    }

    /// Legge il file di configurazione del dock; i default se non esiste.
    pub fn from_file(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(value) => Self::from_value(&value),
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    pub fn configured(&self) -> bool {
        !self.api_key.is_empty() && !self.base_url.is_empty()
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
    Reply(String),
    Error(String),
    /// NOKK chiede il consenso prima di un'azione sul desktop.
    Approval {
        job_id: String,
        action_id: String,
        summary: String,
    },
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
    if config.base_url.trim().is_empty() {
        return Err("Indica l'indirizzo di NOKK in dock.json.".to_owned());
    }
    if config.api_key.trim().is_empty() {
        return Err("Chiave API mancante: creala in NOKK → Impostazioni → API.".to_owned());
    }
    let timeout = config.timeout;
    let agent = agent(timeout);
    let mut payload = Map::new();
    payload.insert("messages".to_owned(), json!(messages(text, image, history)));
    if !config.mode.trim().is_empty() {
        payload.insert("mode".to_owned(), json!(config.mode.trim()));
    }
    payload.insert("desktop_mode".to_owned(), json!(config.desktop));
    let payload = Value::Object(payload);
    let url = format!("{}{API_PREFIX}/chat", config.base_url);
    on_event(AskEvent::Status("NOKK sta pensando…".to_owned()));
    let (status, body) = call(
        &agent,
        "POST",
        &url,
        &config.api_key,
        Some(&payload),
    )?;
    if status >= 400 {
        return Err(error_message(status, &body));
    }
    let Some(job_id) = body.get("job_id").map(|value| value.to_string()) else {
        return match body.get("reply").and_then(Value::as_str) {
            Some(reply) if !reply.is_empty() => Ok(reply.to_owned()),
            _ => Err("NOKK non ha avviato la richiesta.".to_owned()),
        };
    };
    let job_id = job_id.trim_matches('"').to_owned();
    wait_job(&agent, config, &job_id, timeout, on_event)
}

fn wait_job(
    agent: &ureq::Agent,
    config: &ApiConfig,
    job_id: &str,
    timeout: Duration,
    on_event: &dyn Fn(AskEvent),
) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let mut last_partial = String::new();
    let mut last_approval = String::new();
    let url = format!("{}{API_PREFIX}/jobs/{job_id}", config.base_url);
    while Instant::now() < deadline {
        let (status, body) = call(agent, "GET", &url, &config.api_key, None)?;
        if status >= 400 {
            return Err(error_message(status, &body));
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
                return Err(message.to_owned());
            }
            Some("cancelled") => return Err("Richiesta annullata.".to_owned()),
            Some("awaiting_approval") => {
                let action = body.get("action");
                let desktop = action
                    .and_then(|value| value.get("kind"))
                    .and_then(Value::as_str)
                    == Some("desktop");
                if !desktop {
                    return Err("NOKK attende l'approvazione di un comando: aprilo nel \
                                browser per confermare, poi riprova."
                        .to_owned());
                }
                let action_id = action
                    .and_then(|value| value.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if !action_id.is_empty() && action_id != last_approval {
                    last_approval = action_id.clone();
                    let summary = action
                        .and_then(|value| value.get("summary"))
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .unwrap_or("Azione sul desktop")
                        .to_owned();
                    on_event(AskEvent::Approval {
                        job_id: job_id.to_owned(),
                        action_id,
                        summary,
                    });
                }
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
    Err("NOKK non ha risposto entro il tempo massimo. Controlla la pagina di NOKK.".to_owned())
}

/// Manda la risposta dell'utente alla richiesta di conferma di un job.
pub fn approve(
    config: &ApiConfig,
    job_id: &str,
    action_id: &str,
    approved: bool,
) -> Result<(), String> {
    let agent = agent(Duration::from_secs(30));
    let url = format!("{}{API_PREFIX}/jobs/{job_id}/approval", config.base_url);
    let payload = json!({"action_id": action_id, "approved": approved});
    let (status, body) = call(&agent, "POST", &url, &config.api_key, Some(&payload))?;
    if status >= 400 {
        return Err(error_message(status, &body));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::sync::Arc;

    /// Server usa-e-getta: risponde alle richieste con le risposte in coda.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let responses = Arc::new(responses);
        std::thread::spawn(move || {
            for (status, body) in responses.iter() {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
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
                    reader.read_exact(&mut payload).unwrap();
                }
                request.push_str(&String::from_utf8_lossy(&payload));
                let _ = tx.send(request);
                let mut stream = stream;
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://127.0.0.1:{port}"), rx)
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
            r#"{"nokk":{"base_url":"http://10.0.0.5:9000/","api_key":" nokk_abc ","mode":"codice","timeout":60,"desktop":"ask"}}"#,
        )
        .unwrap();
        let config = ApiConfig::from_file(&temp);
        assert_eq!(config.base_url, "http://10.0.0.5:9000");
        assert_eq!(config.api_key, "nokk_abc");
        assert_eq!(config.mode, "codice");
        assert_eq!(config.timeout, Duration::from_secs(60));
        assert_eq!(config.desktop, "ask");
        assert!(config.configured());
        let _ = std::fs::remove_file(&temp);
    }

    #[test]
    fn missing_config_file_keeps_defaults() {
        let config = ApiConfig::from_file(Path::new("/nonexistent/dock.json"));
        assert_eq!(config.base_url, "http://127.0.0.1:8000");
        assert_eq!(config.desktop, "off");
        assert!(!config.configured());
    }

    #[test]
    fn desktop_mode_is_sent_with_each_question() {
        let (base, requests) = serve(vec![
            (200, r#"{"reply":"Ciao."}"#),
            (200, r#"{"reply":"Ciao."}"#),
        ]);
        let mut config = config(base);
        ask(&config, "Ciao", None, &[], &|_event| {}).unwrap();
        let first = requests.recv().unwrap();
        assert!(first.contains("\"desktop_mode\":\"off\""), "{first}");
        config.desktop = "ask".to_owned();
        ask(&config, "Apri Blocco note", None, &[], &|_event| {}).unwrap();
        let second = requests.recv().unwrap();
        assert!(second.contains("\"desktop_mode\":\"ask\""), "{second}");
        let parsed = ApiConfig::from_value(&json!({"nokk": {"desktop": "on"}}));
        assert_eq!(parsed.desktop, "on");
        let fallback = ApiConfig::from_value(&json!({"nokk": {"desktop": "boh"}}));
        assert_eq!(fallback.desktop, "off");
    }

    #[test]
    fn desktop_approval_is_reported_to_the_window() {
        let (base, _requests) = serve(vec![
            (200, r#"{"job_id":"job-1"}"#),
            (200, r#"{"status":"awaiting_approval","action":{"id":"a1","kind":"desktop","summary":"Aprire l'app «notepad»"}}"#),
            (200, r#"{"status":"running"}"#),
            (200, r#"{"status":"complete","reply":"Fatto."}"#),
        ]);
        let approvals = std::sync::Mutex::new(Vec::new());
        let reply = ask(&config(base), "Apri Blocco note", None, &[], &|event| {
            if let AskEvent::Approval {
                job_id,
                action_id,
                summary,
            } = event
            {
                approvals
                    .lock()
                    .unwrap()
                    .push((job_id, action_id, summary));
            }
        })
        .unwrap();
        self::tests::assert_eq_str(&reply, "Fatto.");
        let approvals = approvals.lock().unwrap();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].0, "job-1");
        assert_eq!(approvals[0].1, "a1");
        assert_eq!(approvals[0].2, "Aprire l'app «notepad»");
    }

    #[test]
    fn approving_a_desktop_action_posts_the_choice() {
        let (base, requests) = serve(vec![(200, r#"{"ok":true}"#)]);
        approve(&config(base), "job-1", "a1", true).unwrap();
        let request = requests.recv().unwrap();
        assert!(request.contains("POST /api/v1/jobs/job-1/approval"), "{request}");
        assert!(request.contains("\"action_id\":\"a1\""), "{request}");
        assert!(request.contains("\"approved\":true"), "{request}");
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
        let temp = std::env::temp_dir().join("nokk-shot-test.png");
        std::fs::write(&temp, b"\x89PNG\r\n\x1a\n").unwrap();
        let image = image_from_file(temp.to_str().unwrap()).unwrap();
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.data, "iVBORw0KGgo=");
        let messages = messages("Guarda", Some(&image), &[]);
        assert!(messages[0]["attachments"][0]["data"].is_string());
        let _ = std::fs::remove_file(&temp);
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

    fn assert_eq_str(left: &str, right: &str) {
        assert_eq!(left, right);
    }
}
