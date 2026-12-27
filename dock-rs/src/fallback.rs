//! NOKK di riserva: risposta di emergenza con una chiave OpenRouter.
//!
//! Si usa solo quando il server NOKK non si raggiunge o non risponde entro
//! l'attesa iniziale di 8 secondi (`api::FIRST_WAIT`). Manda la domanda a
//! `POST https://openrouter.ai/api/v1/chat/completions` con la chiave nel
//! header `Authorization: Bearer` e mostra la risposta come testo.
//!
//! Solo modelli gratuiti: l'id deve finire con `:free` oppure essere il router
//! `openrouter/free`. Un modello a pagamento viene rifiutato prima di qualsiasi
//! chiamata. Su Windows la chiave si salva protetta con DPAPI
//! (`fallback.api_key_protected`); in chiaro (`fallback.api_key`) solo come
//! ripiego o per file già esistenti.
//!
//! Limiti: solo testo (niente screenshot), 800 token di risposta, 4.000
//! caratteri in ingresso, 30 richieste all'ora. La chiave non compare mai
//! nei messaggi di errore.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Indirizzo predefinito del provider di riserva.
pub const DEFAULT_PROVIDER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
/// Modello predefinito di riserva: il router dei modelli gratuiti di
/// OpenRouter (verificato su <https://openrouter.ai/api/v1/models>).
pub const DEFAULT_MODEL: &str = "openrouter/free";
/// Router che sceglie solo fra i modelli gratuiti di OpenRouter.
pub const FREE_ROUTER: &str = "openrouter/free";
/// Attesa massima della risposta di riserva.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Token massimi della risposta di riserva.
pub const MAX_TOKENS: u32 = 800;
/// Caratteri massimi in ingresso (cronologia + domanda).
pub const MAX_INPUT_CHARS: usize = 4000;
/// Richieste di riserva consentite in un'ora.
pub const REQUESTS_PER_HOUR: usize = 30;
/// Finestra del limite di richieste.
pub const RATE_WINDOW: Duration = Duration::from_secs(3600);

/// Impostazioni lette da `dock.json` (sezione `fallback`).
#[derive(Clone, Debug)]
pub struct FallbackConfig {
    pub enabled: bool,
    pub api_key: String,
    pub provider_url: String,
    pub model: String,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            api_key: String::new(),
            provider_url: DEFAULT_PROVIDER_URL.to_owned(),
            model: DEFAULT_MODEL.to_owned(),
        }
    }
}

impl FallbackConfig {
    /// Legge `fallback.enabled`, `fallback.api_key` (o `api_key_protected`),
    /// `fallback.provider_url` e `fallback.model`. I valori vuoti tornano ai
    /// predefiniti.
    pub fn from_value(root: &Value) -> Self {
        let mut config = Self::default();
        let Some(section) = root.get("fallback").and_then(Value::as_object) else {
            return config;
        };
        if let Some(value) = section.get("enabled").and_then(Value::as_bool) {
            config.enabled = value;
        }
        if let Some(value) = section.get("api_key").and_then(Value::as_str) {
            config.api_key = value.trim().to_owned();
        }
        if config.api_key.is_empty() {
            if let Some(value) = section.get("api_key_protected").and_then(Value::as_str) {
                if let Some(key) = unprotect_key(value.trim()) {
                    config.api_key = key.trim().to_owned();
                }
            }
        }
        // Ripiego: se la chiave OpenRouter è stata messa per errore in
        // nokk.api_key (e sembra una chiave OpenRouter), la si usa lo stesso.
        if config.api_key.is_empty() {
            if let Some(nokk) = root.get("nokk").and_then(Value::as_object) {
                if let Some(value) = nokk.get("api_key").and_then(Value::as_str) {
                    let trimmed = value.trim();
                    if trimmed.starts_with("sk-or") {
                        config.api_key = trimmed.to_owned();
                    }
                }
            }
        }
        if let Some(value) = section.get("provider_url").and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                config.provider_url = trimmed.to_owned();
            }
        }
        if let Some(value) = section.get("model").and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                config.model = trimmed.to_owned();
            }
        }
        config
    }

    /// Vero se la riserva può rispondere: accesa, con chiave, indirizzo e
    /// modello.
    pub fn configured(&self) -> bool {
        self.enabled
            && !self.api_key.is_empty()
            && !self.provider_url.trim().is_empty()
            && !self.model.trim().is_empty()
    }
}

/// Vero solo per un modello gratuito di OpenRouter: id che finisce con
/// `:free` (con qualcosa prima) oppure il router `openrouter/free`.
pub fn is_free_model(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    model == FREE_ROUTER || (model.ends_with(":free") && model.len() > ":free".len())
}

/// Messaggio unico per un modello a pagamento (o non riconosciuto come
/// gratuito). Il dock non chiama OpenRouter in questo caso.
pub fn paid_model_message(model: &str) -> String {
    format!(
        "Sono ammessi solo modelli gratuiti di OpenRouter (id che finisce con :free o openrouter/free): «{}» non è gratuito. Scegli un modello gratuito in Impostazioni → NOKK di riserva.",
        model.trim()
    )
}

/// Solo Windows: protegge la chiave con DPAPI (utente corrente) e torna il
/// base64 da salvare in `fallback.api_key_protected`. Fuori da Windows torna
/// `None`.
#[cfg(windows)]
pub fn protect_key(key: &str) -> Option<String> {
    const SCRIPT: &str = "Add-Type -AssemblyName System.Security; $in = [Console]::In.ReadToEnd(); $b = [Text.Encoding]::UTF8.GetBytes($in); $p = [Security.Cryptography.ProtectedData]::Protect($b, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($p))";
    run_powershell(SCRIPT, key)
}

/// Fuori da Windows la protezione DPAPI non esiste: si tiene la chiave nel
/// campo in chiaro solo nel file, mai mostrata fuori dal campo mascherato.
#[cfg(not(windows))]
pub fn protect_key(_key: &str) -> Option<String> {
    None
}

/// Riporta in chiaro una chiave salvata con `protect_key`. Solo Windows.
#[cfg(windows)]
pub fn unprotect_key(stored: &str) -> Option<String> {
    const SCRIPT: &str = "Add-Type -AssemblyName System.Security; $in = [Console]::In.ReadToEnd(); $b = [Convert]::FromBase64String($in.Trim()); $p = [Security.Cryptography.ProtectedData]::Unprotect($b, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Text.Encoding]::UTF8.GetString($p))";
    run_powershell(SCRIPT, stored)
}

/// Fuori da Windows una chiave protetta non si può leggere.
#[cfg(not(windows))]
pub fn unprotect_key(_stored: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn run_powershell(script: &str, input: &str) -> Option<String> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new("powershell")
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

/// Scrive la chiave nella sezione `fallback` di `dock.json`. Se `protected`
/// c'è va in `api_key_protected` e `api_key` sparisce; altrimenti resta in
/// chiaro in `api_key`. Una chiave vuota toglie entrambi.
fn store_key(section: &mut Value, key: &str, protected: Option<String>) {
    let Some(map) = section.as_object_mut() else {
        return;
    };
    map.remove("api_key");
    map.remove("api_key_protected");
    let key = key.trim();
    if key.is_empty() {
        return;
    }
    if let Some(protected) = protected.filter(|value| !value.trim().is_empty()) {
        map.insert(
            "api_key_protected".to_owned(),
            Value::String(protected),
        );
    } else {
        map.insert("api_key".to_owned(), Value::String(key.to_owned()));
    }
}

/// Scrive la chiave di riserva in `fallback`: su Windows la protegge con
/// DPAPI, altrove (o se DPAPI non riesce) la lascia in `api_key`.
pub fn save_key(section: &mut Value, key: &str) {
    let protected = protect_key(key.trim());
    store_key(section, key, protected);
}

/// Limite in memoria: 30 richieste ogni ora, con ripartenza a finestra.
#[derive(Default)]
pub struct RateLimiter {
    hits: Mutex<Vec<Instant>>,
}

impl RateLimiter {
    /// Segna una richiesta adesso, se il limite lo permette.
    pub fn try_acquire(&self) -> Result<(), String> {
        self.try_acquire_at(Instant::now())
    }

    /// Come `try_acquire`, con l'istante scelto (per i test).
    pub fn try_acquire_at(&self, now: Instant) -> Result<(), String> {
        let mut hits = self.hits.lock().unwrap_or_else(|error| error.into_inner());
        hits.retain(|at| now.saturating_duration_since(*at) < RATE_WINDOW);
        if hits.len() >= REQUESTS_PER_HOUR {
            let oldest = hits[0];
            let wait = RATE_WINDOW.saturating_sub(now.saturating_duration_since(oldest));
            let minutes = ((wait.as_secs() + 59) / 60).max(1);
            return Err(format!(
                "Limite di NOKK di riserva raggiunto: {REQUESTS_PER_HOUR} richieste all'ora. Riprova tra {minutes} min."
            ));
        }
        hits.push(now);
        Ok(())
    }
}

fn redact(text: &str, key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return text.to_owned();
    }
    text.replace(key, "***")
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn transport_message(error: &ureq::Error, key: &str) -> String {
    let message = match error {
        ureq::Error::Timeout(_) => "NOKK di riserva non ha risposto in tempo.".to_owned(),
        ureq::Error::Io(io_error) => {
            format!("NOKK di riserva non è raggiungibile ({io_error}).")
        }
        other => format!("NOKK di riserva non è raggiungibile ({other})."),
    };
    redact(&message, key)
}

fn parse(body: &str) -> Value {
    serde_json::from_str::<Value>(body)
        .ok()
        .filter(Value::is_object)
        .unwrap_or(Value::Null)
}

fn error_detail(body: &Value) -> String {
    let error = body.get("error");
    error
        .and_then(|value| value.get("message").and_then(Value::as_str))
        .or_else(|| error.and_then(Value::as_str))
        .or_else(|| body.get("detail").and_then(Value::as_str))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
}

fn missing_key_message() -> String {
    "Chiave di riserva mancante: aggiungila in Impostazioni → NOKK di riserva.".to_owned()
}

fn wrong_key_message() -> String {
    "Chiave di riserva non valida. Controllala in Impostazioni → NOKK di riserva.".to_owned()
}

fn rate_message() -> String {
    "Troppe richieste ai modelli gratuiti di OpenRouter (errore 429): riprova tra poco. I modelli gratuiti hanno un limite di richieste al minuto e al giorno.".to_owned()
}

/// Traduce lo stato HTTP di OpenRouter in una frase utile.
pub fn error_message(status: u16, body: &Value, key: &str) -> String {
    let detail = redact(&error_detail(body), key);
    match status {
        401 | 403 => wrong_key_message(),
        402 => "La chiave di riserva non ha credito sufficiente.".to_owned(),
        429 => rate_message(),
        400 => {
            if detail.is_empty() {
                "La richiesta a NOKK di riserva non è valida.".to_owned()
            } else {
                detail
            }
        }
        status if status >= 500 => {
            if detail.is_empty() {
                format!("NOKK di riserva ha risposto con un errore interno ({status}).")
            } else {
                detail
            }
        }
        status => {
            if detail.is_empty() {
                format!("NOKK di riserva ha risposto {status}.")
            } else {
                detail
            }
        }
    }
}

/// Messaggi per il provider: solo testo. La domanda viene accorciata a
/// `MAX_INPUT_CHARS`; la cronologia entra dal fondo finché c'è spazio.
pub fn fit_messages(text: &str, history: &[(String, String)]) -> Vec<Value> {
    let mut question: String = text.trim().chars().take(MAX_INPUT_CHARS).collect();
    if question.is_empty() {
        question = "Ciao".to_owned();
    }
    let mut total = question.chars().count();
    let mut messages: Vec<Value> = Vec::new();
    for (role, content) in history.iter().rev() {
        let len = content.chars().count();
        if total + len > MAX_INPUT_CHARS {
            break;
        }
        total += len;
        let role = match role.as_str() {
            "assistant" => "assistant",
            _ => "user",
        };
        messages.push(json!({"role": role, "content": content}));
    }
    messages.reverse();
    messages.push(json!({"role": "user", "content": question}));
    messages
}

fn content(body: &Value) -> String {
    let message = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"));
    let Some(message) = message else {
        return String::new();
    };
    if let Some(text) = message.get("content").and_then(Value::as_str) {
        return text.trim().to_owned();
    }
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
                .trim()
                .to_owned()
        })
        .unwrap_or_default()
}

fn send_chat(config: &FallbackConfig, messages: Vec<Value>, max_tokens: u32) -> Result<String, String> {
    if !is_free_model(&config.model) {
        return Err(paid_model_message(&config.model));
    }
    let key = config.api_key.trim();
    let url = config.provider_url.trim();
    let payload = json!({
        "model": config.model.trim(),
        "max_tokens": max_tokens,
        "messages": messages,
    });
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    let response = agent(REQUEST_TIMEOUT)
        .post(url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("HTTP-Referer", "https://github.com/MrFranz2010/nokk-dock")
        .header("X-Title", "NOKK Dock")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .send(body)
        .map_err(|error| transport_message(&error, key))?;
    let status = response.status().as_u16();
    let text = {
        let mut response = response;
        response.body_mut().read_to_string().unwrap_or_default()
    };
    let parsed = parse(&text);
    if status >= 400 {
        return Err(redact(&error_message(status, &parsed, key), key));
    }
    let reply = content(&parsed);
    if reply.is_empty() {
        let detail = redact(&error_detail(&parsed), key);
        return Err(if detail.is_empty() {
            "NOKK di riserva non ha dato una risposta.".to_owned()
        } else {
            detail
        });
    }
    Ok(reply)
}

/// Chiede la risposta a NOKK di riserva. La chiave non compare mai nel
/// risultato né negli errori.
pub fn ask(
    config: &FallbackConfig,
    text: &str,
    history: &[(String, String)],
    limiter: &RateLimiter,
) -> Result<String, String> {
    if config.api_key.trim().is_empty() {
        return Err(missing_key_message());
    }
    if config.provider_url.trim().is_empty() {
        return Err("Indica l'indirizzo del provider di riserva in dock.json.".to_owned());
    }
    if config.model.trim().is_empty() {
        return Err("Indica il modello di riserva in dock.json.".to_owned());
    }
    if !is_free_model(&config.model) {
        return Err(paid_model_message(&config.model));
    }
    limiter.try_acquire()?;
    send_chat(config, fit_messages(text, history), MAX_TOKENS)
}

/// Indirizzo `/key` di OpenRouter ricavato da quello della chat.
pub fn key_endpoint(provider_url: &str) -> Option<String> {
    let base = provider_url.trim().trim_end_matches('/');
    base.strip_suffix("/chat/completions")
        .map(|prefix| format!("{prefix}/key"))
}

/// Prova la chiave senza spendere token: su OpenRouter chiede `/key`, sugli
/// altri provider manda una richiesta minima (1 token).
pub fn test_key(config: &FallbackConfig) -> Result<String, String> {
    if config.api_key.trim().is_empty() {
        return Err(missing_key_message());
    }
    if !is_free_model(&config.model) {
        return Err(paid_model_message(&config.model));
    }
    let key = config.api_key.trim();
    let url = config.provider_url.trim().trim_end_matches('/').to_owned();
    if let Some(key_url) = key_endpoint(&url) {
        let response = agent(Duration::from_secs(15))
            .get(&key_url)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json")
            .header("User-Agent", "nokk-dock-rs/0.1")
            .call()
            .map_err(|error| transport_message(&error, key))?;
        let status = response.status().as_u16();
        let text = {
            let mut response = response;
            response.body_mut().read_to_string().unwrap_or_default()
        };
        let parsed = parse(&text);
        if status >= 400 {
            return Err(redact(&error_message(status, &parsed, key), key));
        }
        return Ok("Chiave di riserva valida.".to_owned());
    }
    let probe = vec![json!({"role": "user", "content": "ping"})];
    send_chat(config, probe, 1)?;
    Ok("Chiave di riserva valida.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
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
                    if let Some(value) = header
                        .to_ascii_lowercase()
                        .strip_prefix("content-length:")
                    {
                        length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut payload = vec![0u8; length];
                if length > 0 {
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
        (format!("http://127.0.0.1:{port}/api/v1/chat/completions"), rx)
    }

    fn config(base: String) -> FallbackConfig {
        FallbackConfig {
            api_key: "sk-or-test".to_owned(),
            provider_url: base,
            ..FallbackConfig::default()
        }
    }

    #[test]
    fn default_model_is_a_free_openrouter_model() {
        assert!(
            DEFAULT_MODEL.ends_with(":free") || DEFAULT_MODEL == FREE_ROUTER,
            "{DEFAULT_MODEL}"
        );
        assert!(is_free_model(DEFAULT_MODEL), "{DEFAULT_MODEL}");
        let empty = FallbackConfig::default();
        assert!(is_free_model(&empty.model), "{}", empty.model);
    }

    #[test]
    fn free_model_allowlist_accepts_only_free_ids_and_the_free_router() {
        assert!(is_free_model("openrouter/free"));
        assert!(is_free_model(" openrouter/free "));
        assert!(is_free_model("z-ai/glm-5.3:free"));
        assert!(is_free_model("google/gemma-4-31b-it:free"));
        assert!(!is_free_model("openai/gpt-4o-mini"));
        assert!(!is_free_model("openai/gpt-4.1-mini"));
        assert!(!is_free_model("deepseek/deepseek-chat"));
        assert!(!is_free_model("openrouter/free/paid"));
        assert!(!is_free_model(":free"));
        assert!(!is_free_model(""));
    }

    #[test]
    fn a_paid_model_is_rejected_before_any_openrouter_call() {
        let (base, requests) = serve(vec![(
            200,
            r#"{"choices":[{"message":{"content":"Non deve passare."}}]}"#,
        )]);
        let paid = FallbackConfig {
            model: "openai/gpt-4o-mini".to_owned(),
            ..config(base.clone())
        };
        // Resta "configurato" per far arrivare il messaggio chiaro al posto
        // del generico "server NOKK irraggiungibile".
        assert!(paid.configured());
        let limiter = RateLimiter::default();
        let error = ask(&paid, "Ciao", &[], &limiter).unwrap_err();
        assert!(error.contains("solo modelli gratuiti"), "{error}");
        assert!(error.contains("openai/gpt-4o-mini"), "{error}");
        assert!(error.contains(":free"), "{error}");
        let error = test_key(&paid).unwrap_err();
        assert!(error.contains("solo modelli gratuiti"), "{error}");
        // Nessuna richiesta è partita verso il provider.
        assert!(requests.try_recv().is_err());
        // La richiesta a pagamento non consuma nemmeno il limite locale.
        let limiter = RateLimiter::default();
        for _ in 0..REQUESTS_PER_HOUR {
            limiter.try_acquire().unwrap();
        }
        let error = ask(&paid, "Ciao", &[], &limiter).unwrap_err();
        assert!(error.contains("solo modelli gratuiti"), "{error}");
    }

    #[test]
    fn a_protected_or_plain_key_is_read_back_from_the_config() {
        let plain = FallbackConfig::from_value(&json!({
            "fallback": { "api_key": " sk-or-plain " }
        }));
        assert_eq!(plain.api_key, "sk-or-plain");
        // Una chiave protetta illeggibile (fuori da Windows o file rovinato) non
        // rompe la lettura: la chiave resta vuota e il resto del file vale.
        let protected = FallbackConfig::from_value(&json!({
            "fallback": {
                "api_key_protected": "AAAA",
                "model": "z-ai/glm-5.3:free",
                "enabled": true
            }
        }));
        assert_eq!(protected.model, "z-ai/glm-5.3:free");
        assert!(protected.enabled);
        #[cfg(not(windows))]
        assert!(protected.api_key.is_empty());
    }

    #[test]
    fn saved_key_prefers_the_protected_field_when_present() {
        let mut protected = json!({ "api_key": "vecchia" });
        store_key(&mut protected, "sk-or-nuova", Some("Y2lwaGVy".to_owned()));
        assert_eq!(protected["api_key_protected"], "Y2lwaGVy");
        assert!(protected.get("api_key").is_none());

        let mut plain = json!({ "api_key_protected": "Y2lwaGVy" });
        store_key(&mut plain, "sk-or-chiara", None);
        assert_eq!(plain["api_key"], "sk-or-chiara");
        assert!(plain.get("api_key_protected").is_none());

        let mut cleared = json!({ "api_key": "x", "api_key_protected": "y" });
        store_key(&mut cleared, "  ", Some("Y2lwaGVy".to_owned()));
        assert!(cleared.get("api_key").is_none());
        assert!(cleared.get("api_key_protected").is_none());

        // Fuori da Windows `save_key` tiene la chiave in `api_key` come prima.
        let mut saved = json!({});
        save_key(&mut saved, " sk-or-test ");
        #[cfg(not(windows))]
        assert_eq!(saved["api_key"], "sk-or-test");
        #[cfg(windows)]
        assert!(saved.get("api_key").is_some() || saved.get("api_key_protected").is_some());
    }

    #[test]
    fn reads_the_fallback_section_with_defaults() {
        let empty = FallbackConfig::from_value(&json!({}));
        assert!(empty.enabled);
        assert_eq!(empty.provider_url, DEFAULT_PROVIDER_URL);
        assert_eq!(empty.model, DEFAULT_MODEL);
        assert!(!empty.configured());

        let custom = FallbackConfig::from_value(&json!({
            "fallback": {
                "enabled": false,
                "api_key": " sk-or-abc ",
                "provider_url": "https://example.test/v1/chat/completions",
                "model": " openai/gpt-4.1-mini "
            }
        }));
        assert!(!custom.enabled);
        assert_eq!(custom.api_key, "sk-or-abc");
        assert_eq!(custom.provider_url, "https://example.test/v1/chat/completions");
        assert_eq!(custom.model, "openai/gpt-4.1-mini");
        assert!(!custom.configured());
    }

    #[test]
    fn missing_key_is_reported_before_any_request() {
        let config = FallbackConfig {
            provider_url: "http://127.0.0.1:1/api/v1/chat/completions".to_owned(),
            ..FallbackConfig::default()
        };
        let limiter = RateLimiter::default();
        let error = ask(&config, "Ciao", &[], &limiter).unwrap_err();
        assert!(error.contains("Chiave di riserva mancante"), "{error}");
        let error = test_key(&config).unwrap_err();
        assert!(error.contains("Chiave di riserva mancante"), "{error}");
    }

    #[test]
    fn sends_bearer_key_model_and_token_limit() {
        let (base, requests) = serve(vec![(
            200,
            r#"{"choices":[{"message":{"content":"Risposta di riserva."}}]}"#,
        )]);
        let limiter = RateLimiter::default();
        let reply = ask(&config(base), "Ciao", &[], &limiter).unwrap();
        assert_eq!(reply, "Risposta di riserva.");
        let request = requests.recv().unwrap();
        assert!(
            request.contains("Authorization: Bearer sk-or-test")
                || request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer sk-or-test"),
            "{request}"
        );
        assert!(
            request.contains(&format!("\"model\":\"{DEFAULT_MODEL}\"")),
            "{request}"
        );
        assert!(is_free_model(DEFAULT_MODEL));
        assert!(request.contains("\"max_tokens\":800"), "{request}");
        assert!(request.contains("\"messages\""), "{request}");
    }

    #[test]
    fn unauthorized_key_turns_into_a_readable_message_without_the_key() {
        let (base, _requests) = serve(vec![(401, r#"{"error":{"message":"No auth"}}"#)]);
        let limiter = RateLimiter::default();
        let error = ask(&config(base), "Ciao", &[], &limiter).unwrap_err();
        assert!(error.contains("Chiave di riserva non valida"), "{error}");
        assert!(!error.contains("sk-or-test"), "{error}");

        let (base, _requests) = serve(vec![(403, r#"{"error":{"message":"Forbidden"}}"#)]);
        let error = test_key(&config(base)).unwrap_err();
        assert!(error.contains("Chiave di riserva non valida"), "{error}");
        assert!(!error.contains("sk-or-test"), "{error}");
    }

    #[test]
    fn rate_limit_from_provider_is_explained() {
        let (base, _requests) = serve(vec![(429, r#"{"error":{"message":"Too many"}}"#)]);
        let error = ask(&config(base), "Ciao", &[], &RateLimiter::default()).unwrap_err();
        assert!(error.contains("Troppe richieste"), "{error}");
        assert!(error.contains("gratuiti"), "{error}");
        assert!(error.contains("429"), "{error}");
        assert!(!error.contains("sk-or-test"), "{error}");
    }

    #[test]
    fn server_detail_cannot_leak_the_key() {
        let (base, _requests) = serve(vec![(
            500,
            r#"{"error":{"message":"bad key sk-or-test"}}"#,
        )]);
        let error = ask(&config(base), "Ciao", &[], &RateLimiter::default()).unwrap_err();
        assert!(!error.contains("sk-or-test"), "{error}");
        assert!(error.contains("***"), "{error}");
    }

    #[test]
    fn unreachable_provider_does_not_expose_the_key() {
        let config = FallbackConfig {
            provider_url: "http://127.0.0.1:1/v1/chat/completions".to_owned(),
            ..config(String::new())
        };
        let error = ask(&config, "Ciao", &[], &RateLimiter::default()).unwrap_err();
        assert!(error.contains("non è raggiungibile"), "{error}");
        assert!(!error.contains("sk-or-test"), "{error}");
    }

    #[test]
    fn local_limiter_blocks_the_thirty_first_request() {
        let limiter = RateLimiter::default();
        let start = Instant::now();
        for index in 0..REQUESTS_PER_HOUR {
            limiter
                .try_acquire_at(start + Duration::from_secs(index as u64))
                .unwrap();
        }
        let error = limiter
            .try_acquire_at(start + Duration::from_secs(120))
            .unwrap_err();
        assert!(error.contains("30 richieste all'ora"), "{error}");
        // Dopo un'ora la finestra riparte.
        limiter
            .try_acquire_at(start + RATE_WINDOW + Duration::from_secs(1))
            .unwrap();
    }

    #[test]
    fn input_is_cut_to_four_thousand_characters() {
        let long = "a".repeat(MAX_INPUT_CHARS + 500);
        let messages = fit_messages(&long, &[]);
        assert_eq!(messages.len(), 1);
        let content = messages[0]["content"].as_str().unwrap();
        assert_eq!(content.chars().count(), MAX_INPUT_CHARS);
    }

    #[test]
    fn oldest_history_is_dropped_to_stay_under_the_limit() {
        let history = vec![
            ("user".to_owned(), "v".repeat(3000)),
            ("assistant".to_owned(), "r".repeat(1200)),
        ];
        let messages = fit_messages("domanda", &history);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "assistant");
        let total: usize = messages
            .iter()
            .map(|message| message["content"].as_str().unwrap().chars().count())
            .sum();
        assert!(total <= MAX_INPUT_CHARS);
    }

    #[test]
    fn payload_is_text_only() {
        let (base, requests) = serve(vec![(
            200,
            r#"{"choices":[{"message":{"content":"Ok."}}]}"#,
        )]);
        ask(&config(base), "Ciao", &[], &RateLimiter::default()).unwrap();
        let request = requests.recv().unwrap();
        assert!(!request.contains("attachments"), "{request}");
        assert!(!request.contains("image"), "{request}");
    }

    #[test]
    fn key_endpoint_is_derived_from_the_chat_url() {
        assert_eq!(
            key_endpoint(DEFAULT_PROVIDER_URL).as_deref(),
            Some("https://openrouter.ai/api/v1/key")
        );
        assert_eq!(key_endpoint("https://example.test/v1/chat"), None);
    }

    #[test]
    fn test_key_checks_the_key_endpoint_without_spending_tokens() {
        let (base, requests) = serve(vec![(200, r#"{"data":{"label":"test"}}"#)]);
        let message = test_key(&config(base)).unwrap();
        assert!(message.contains("valida"), "{message}");
        let request = requests.recv().unwrap();
        assert!(request.starts_with("GET /api/v1/key "), "{request}");
        assert!(
            request.contains("Authorization: Bearer sk-or-test")
                || request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer sk-or-test"),
            "{request}"
        );
    }
}
