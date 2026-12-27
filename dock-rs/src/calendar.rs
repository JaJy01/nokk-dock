//! Calendario della dock.
//!
//! Gli eventi arrivano dal server NOKK quando è configurato e raggiungibile;
//! altrimenti la scheda resta utilizzabile con un calendario vuoto e un avviso
//! discreto. La parte task arriverà in un secondo momento: la struttura qui
//! presente (`CalendarEvent`) è pensata per essere estesa.
//!
//! # Rotta prevista sul server NOKK
//!
//! ```text
//! GET {base_url}/api/v1/calendar/events?from=YYYY-MM-DD&to=YYYY-MM-DD
//! Header: X-API-Key: <api_key>
//!
//! Risposta attesa:
//! {
//!   "events": [
//!     { "id": "...", "title": "...", "start": "YYYY-MM-DDTHH:MM",
//!       "end": "YYYY-MM-DDTHH:MM", "location": "..." }
//!   ]
//! }
//! ```
//!
//! Il server può anche usare le chiavi `items` o `data` al posto di `events`,
//! e `summary`/`name` al posto di `title`. Date senza ora (`YYYY-MM-DD`) sono
//! accettate. Se il server non implementa ancora la rotta, la dock mostra il
//! calendario vuoto e l'avviso «in locale».

use chrono::NaiveDate;
use serde_json::Value;

/// Un evento del calendario, così come arriva dal server NOKK.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    /// Data/ora di inizio in formato ISO (`YYYY-MM-DD` o `YYYY-MM-DDTHH:MM`).
    pub start: String,
    pub end: Option<String>,
    pub location: Option<String>,
    #[serde(default)]
    pub all_day: bool,
}

impl CalendarEvent {
    /// Giorno dell'evento, se `start` contiene una data valida.
    pub fn date(&self) -> Option<NaiveDate> {
        parse_date(&self.start)
    }
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let prefix = if trimmed.len() >= 10 {
        &trimmed[..10]
    } else {
        trimmed
    };
    NaiveDate::parse_from_str(prefix, "%Y-%m-%d").ok()
}

/// Scarica gli eventi compresi tra `from` e `to` (inclusi) dal server NOKK.
pub fn fetch_events(
    config: &crate::api::ApiConfig,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<CalendarEvent>, String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    let url = format!(
        "{}/api/v1/calendar/events?from={}&to={}",
        config.base_url,
        from.format("%Y-%m-%d"),
        to.format("%Y-%m-%d")
    );
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(config.timeout))
        .build()
        .new_agent();
    let mut request = agent.get(&url);
    if !config.api_key.is_empty() {
        request = request.header("X-API-Key", &config.api_key);
    }
    let mut response = request
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .call()
        .map_err(|error| connection_message(&error))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(if status == 404 {
            "NOKK non espone ancora il calendario (rotta da implementare).".to_owned()
        } else {
            format!("NOKK ha risposto {status}.")
        });
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok(parse_events(&value))
}

/// Legge la risposta del server: `events`, `items`, `data` o un array diretto.
pub fn parse_events(value: &Value) -> Vec<CalendarEvent> {
    let array = value
        .get("events")
        .or_else(|| value.get("items"))
        .or_else(|| value.get("data"))
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    let mut events = Vec::with_capacity(array.len());
    for item in array {
        let id = match item.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let title = item
            .get("title")
            .or_else(|| item.get("summary"))
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("(senza titolo)")
            .to_owned();
        let start = match item.get("start") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(other) => other.to_string().trim_matches('"').to_owned(),
            None => item
                .get("start_date")
                .or_else(|| item.get("date"))
                .or_else(|| item.get("datetime"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        };
        let end = item
            .get("end")
            .or_else(|| item.get("end_date"))
            .map(|value| match value {
                Value::String(s) => s.clone(),
                other => other.to_string().trim_matches('"').to_owned(),
            });
        let location = item
            .get("location")
            .or_else(|| item.get("place"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let all_day = item
            .get("all_day")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        events.push(CalendarEvent {
            id,
            title,
            start,
            end,
            location,
            all_day,
        });
    }
    events
}

/// Tenta di creare un evento sul server NOKK.
/// Restituisce il messaggio di esito, oppure un errore (il chiamante salva
/// in locale se il server non supporta la rotta).
pub fn create_event(config: &crate::api::ApiConfig, event: &CalendarEvent) -> Result<String, String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    let payload = serde_json::json!({
        "title": event.title,
        "start": event.start,
        "end": event.end,
        "location": event.location,
        "all_day": event.all_day,
    });
    let url = format!("{}/api/v1/calendar/events", config.base_url);
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(config.timeout))
        .build()
        .new_agent();
    let mut request = agent.post(&url);
    if !config.api_key.is_empty() {
        request = request.header("X-API-Key", &config.api_key);
    }
    let mut response = request
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .send(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned()))
        .map_err(|error| connection_message(&error))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(if status == 404 || status == 405 {
            "NOKK non supporta ancora la creazione eventi.".to_owned()
        } else {
            format!("NOKK ha risposto {status}.")
        });
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    Ok(value
        .get("message")
        .or_else(|| value.get("status"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Evento creato.")
        .to_owned())
}

/// Carica gli eventi salvati in locale.
pub fn load_local_events(path: &std::path::Path) -> Vec<CalendarEvent> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Salva gli eventi locali su disco.
pub fn save_local_events(path: &std::path::Path, events: &[CalendarEvent]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(events) {
        let _ = std::fs::write(path, text);
    }
}

fn connection_message(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "NOKK non ha risposto in tempo.".to_owned(),
        ureq::Error::Io(io_error) => format!("Connessione a NOKK non riuscita ({io_error})."),
        other => format!("NOKK non è raggiungibile ({other})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_events_reads_events_key() {
        let value = json!({
            "events": [
                { "id": 1, "title": "Riunione", "start": "2026-01-05T10:00", "location": "Ufficio" },
                { "id": 2, "summary": "Palestra", "date": "2026-01-06" }
            ]
        });
        let events = parse_events(&value);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].title, "Riunione");
        assert_eq!(events[0].date().unwrap().to_string(), "2026-01-05");
        assert_eq!(events[1].title, "Palestra");
        assert_eq!(events[1].date().unwrap().to_string(), "2026-01-06");
    }

    #[test]
    fn parse_events_handles_items_and_direct_array() {
        let value = json!([
            { "name": "A", "start": "2026-02-01" }
        ]);
        let events = parse_events(&value);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "A");
        let value = json!({ "items": [ { "title": "B", "start_date": "2026-02-02" } ] });
        let events = parse_events(&value);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "B");
    }

    #[test]
    fn fetch_events_requires_configuration() {
        let config = crate::api::ApiConfig::default();
        let error = fetch_events(
            &config,
            chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(),
        )
        .unwrap_err();
        assert!(error.contains("configurato"), "{error}");
    }

    #[test]
    fn fetch_events_reads_from_server() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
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
                let mut stream = stream;
                let body = r#"{"events":[{"id":"1","title":"Sync","start":"2026-01-05"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let config = crate::api::ApiConfig {
            base_url: format!("http://127.0.0.1:{port}"),
            api_key: "k".to_owned(),
            ..crate::api::ApiConfig::default()
        };
        let events = fetch_events(
            &config,
            chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(),
        )
        .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Sync");
    }
}
