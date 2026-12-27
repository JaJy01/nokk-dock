//! Task della dock: lista, creazione, aggiornamento, eliminazione.
//!
//! Le task vivono in locale (`tasks.json`) e, se il server NOKK è configurato
//! e raggiungibile, si allineano con `/api/v1/tasks` (GET, POST, PATCH, DELETE)
//! con header `X-API-Key`. In caso di conflitto vince la modifica più recente
//! (`updated_at`, secondi Unix).
//!
//! # Rotte NOKK
//!
//! - `GET /api/v1/tasks` → `{ "tasks": [ { "id", "title", "done", "due",
//!   "priority", "updated_at" } ] }`
//! - `POST /api/v1/tasks` con corpo `{ "title", "due", "priority" }` →
//!   `{ "id", ... }`
//! - `PATCH /api/v1/tasks/{id}` con corpo `{ "title", "done", "due",
//!   "priority", "updated_at" }`
//! - `DELETE /api/v1/tasks/{id}`

use crate::calendar::CalendarEvent;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Task {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub done: bool,
    /// Scadenza in formato ISO (`YYYY-MM-DD` o `YYYY-MM-DDTHH:MM`), opzionale.
    #[serde(default)]
    pub due: Option<String>,
    /// 0 = bassa, 1 = normale, 2 = alta.
    #[serde(default = "default_priority")]
    pub priority: u8,
    /// Secondi Unix dell'ultima modifica.
    #[serde(default)]
    pub updated_at: i64,
    /// Segna per eliminazione lato server (tombstone locale).
    #[serde(default)]
    pub deleted: bool,
}

fn default_priority() -> u8 {
    1
}

pub fn now_ts() -> i64 {
    chrono::Local::now().timestamp()
}

pub fn load_local(path: &Path) -> Vec<Task> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_local(path: &Path, tasks: &[Task]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(tasks) {
        let _ = std::fs::write(path, text);
    }
}

pub fn fetch_tasks(config: &crate::api::ApiConfig) -> Result<Vec<Task>, String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    let url = format!("{}/api/v1/tasks", config.base_url);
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
        .map_err(|e| format!("Connessione a NOKK non riuscita ({e})."))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    let array = value
        .get("tasks")
        .or_else(|| value.get("items"))
        .or_else(|| value.get("data"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    let mut tasks = Vec::with_capacity(array.len());
    for item in array {
        let id = item.get("id").map(|v| v.to_string().trim_matches('"').to_owned()).unwrap_or_default();
        let title = item.get("title").and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
        let done = item.get("done").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let due = item.get("due").and_then(serde_json::Value::as_str).map(str::to_owned);
        let priority = item.get("priority").and_then(serde_json::Value::as_u64).unwrap_or(1) as u8;
        let updated_at = item.get("updated_at").and_then(serde_json::Value::as_i64).unwrap_or(0);
        tasks.push(Task { id, title, done, due, priority: priority.min(2), updated_at, deleted: false });
    }
    Ok(tasks)
}

pub fn create_task(config: &crate::api::ApiConfig, task: &Task) -> Result<Task, String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    let payload = serde_json::json!({
        "title": task.title,
        "due": task.due,
        "priority": task.priority,
    });
    let url = format!("{}/api/v1/tasks", config.base_url);
    let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(config.timeout)).build().new_agent();
    let mut request = agent.post(&url);
    if !config.api_key.is_empty() {
        request = request.header("X-API-Key", &config.api_key);
    }
    let mut response = request
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .send(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned()))
        .map_err(|e| format!("Connessione a NOKK non riuscita ({e})."))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    let mut created = task.clone();
    if let Some(id) = value.get("id").map(|v| v.to_string().trim_matches('"').to_owned()) {
        if !id.is_empty() {
            created.id = id;
        }
    }
    if let Some(updated) = value.get("updated_at").and_then(serde_json::Value::as_i64) {
        created.updated_at = updated;
    }
    Ok(created)
}

pub fn update_task(config: &crate::api::ApiConfig, task: &Task) -> Result<(), String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    if task.id.is_empty() {
        return Err("Task senza id.".to_owned());
    }
    let payload = serde_json::json!({
        "title": task.title,
        "done": task.done,
        "due": task.due,
        "priority": task.priority,
        "updated_at": task.updated_at,
    });
    let url = format!("{}/api/v1/tasks/{}", config.base_url, task.id);
    let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(config.timeout)).build().new_agent();
    let mut request = agent.patch(&url).header("Content-Type", "application/json").header("Accept", "application/json").header("User-Agent", "nokk-dock-rs/0.1");
    if !config.api_key.is_empty() {
        request = request.header("X-API-Key", &config.api_key);
    }
    let mut response = request
        .send(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned()))
        .map_err(|e| format!("Connessione a NOKK non riuscita ({e})."))?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    Ok(())
}

pub fn delete_task(config: &crate::api::ApiConfig, id: &str) -> Result<(), String> {
    if !config.configured() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    if id.is_empty() {
        return Ok(());
    }
    let url = format!("{}/api/v1/tasks/{}", config.base_url, id);
    let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(config.timeout)).build().new_agent();
    let mut request = agent.delete(&url).header("Accept", "application/json").header("User-Agent", "nokk-dock-rs/0.1");
    if !config.api_key.is_empty() {
        request = request.header("X-API-Key", &config.api_key);
    }
    let mut response = request
        .call()
        .map_err(|e| format!("Connessione a NOKK non riuscita ({e})."))?;
    let status = response.status().as_u16();
    if status >= 400 && status != 404 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    Ok(())
}

/// Allinea le task locali con il server: vince la modifica più recente.
pub fn sync(config: &crate::api::ApiConfig, local: &[Task]) -> Result<Vec<Task>, String> {
    let server = fetch_tasks(config)?;
    let mut merged: Vec<Task> = Vec::new();
    let mut local_map: std::collections::BTreeMap<String, Task> = local.iter().cloned().map(|t| (t.id.clone(), t)).collect();
    // Aggiorna le esistenti.
    for s in &server {
        if let Some(l) = local_map.remove(&s.id) {
            if l.updated_at >= s.updated_at {
                merged.push(l);
            } else {
                merged.push(s.clone());
            }
        } else {
            merged.push(s.clone());
        }
    }
    // Task solo locali (nuove o modificate offline) si aggiungono.
    for (_, l) in local_map {
        if l.deleted {
            continue;
        }
        merged.push(l);
    }
    // Rimuovi i tombstone.
    merged.retain(|t| !t.deleted);
    Ok(merged)
}

/// Converte una nota in task, estraendo data/ora se presenti.
pub fn note_to_task(note: &str) -> Task {
    let (title, due_date, due_time) = crate::tools::parse_calendar_event(note, chrono::Local::now())
        .map(|(t, d, time)| (t, Some(d), time))
        .unwrap_or_else(|| (note.trim().to_owned(), None, None));
    let due = due_date.map(|d| match due_time {
        Some(time) => format!("{}T{}", d, time),
        None => d,
    });
    Task {
        id: format!("local:{}", chrono::Local::now().timestamp()),
        title,
        done: false,
        due,
        priority: 1,
        updated_at: now_ts(),
        deleted: false,
    }
}

// Helper per la UI: task con scadenza in un certo giorno.
pub fn tasks_for_day(tasks: &[Task], day: chrono::NaiveDate) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| {
            t.due
                .as_ref()
                .and_then(|d| chrono::NaiveDate::parse_from_str(&d[..d.len().min(10)], "%Y-%m-%d").ok())
                == Some(day)
        })
        .cloned()
        .collect()
}
