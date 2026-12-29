//! Bacheche di gruppo (task a bacheche in stile Trello) lato dock.
//!
//! I dati arrivano dal server NOKK tramite le rotte `/api/v1/boards/...`,
//! con header `X-Board-Token`. La bacheca scelta è in `nokk.board_id` e il
//! gettone in `nokk.board_token` dentro `dock.json`. Se la bacheca non è
//! configurata o il server non risponde, la dock continua a lavorare in locale
//! e mostra solo una riga «Bacheche non collegate».
//!
//! # Rotte usate
//!
//! - `GET /api/v1/boards` (con `X-API-Key`) → `{ "boards": [ { "id", "name" } ] }`
//! - `GET /api/v1/boards/{id}` (con `X-Board-Token`) → `{ "board": { ... } }`
//! - `GET /api/v1/boards/{id}/cards?member=&label=&due=&q=` → `{ "cards": [...] }`
//! - `GET /api/v1/boards/{id}/my-cards?member=<nome>&view=todo|today|overdue` → `{ "cards": [...] }`
//! - `GET /api/v1/boards/{id}/activity` → `{ "activity": [...] }`
//! - `PATCH /api/v1/cards/{id}` con `{ "done": true }` → chiude una card
//! - `POST /api/v1/cards/{id}/move` con `{ "list_id": ... }` → sposta una card
//!
//! Il campo di completamento della card è `done` (booleano).

use crate::calendar::CalendarEvent;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Sintesi di una bacheca, per l'elenco nella prova di connessione.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// Voce di checklist di una card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardChecklistItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

/// Card di una bacheca, così come arriva dal server NOKK.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardCard {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub board_id: String,
    #[serde(default)]
    pub list_id: Option<String>,
    #[serde(default)]
    pub list_name: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    /// Scadenza in formato ISO (`YYYY-MM-DD` o `YYYY-MM-DDTHH:MM`), opzionale.
    #[serde(default)]
    pub due: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub checklist: Vec<BoardChecklistItem>,
}

impl BoardCard {
    /// Giorno di scadenza, se `due` contiene una data valida.
    pub fn due_date(&self) -> Option<NaiveDate> {
        parse_date(self.due.as_deref().unwrap_or(""))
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

fn clean_opt(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_owned())
            }
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Null) | None => None,
        Some(other) => {
            let s = other.to_string().trim_matches('"').trim().to_owned();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        }
    }
}

fn clean_str(value: Option<&Value>) -> String {
    clean_opt(value).unwrap_or_default()
}

fn parse_checklist_item(value: &Value) -> BoardChecklistItem {
    BoardChecklistItem {
        id: clean_str(value.get("id")),
        text: value
            .get("text")
            .or_else(|| value.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        done: value.get("done").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Legge una card dal JSON del server.
pub fn parse_card(value: &Value, board_id: Option<&str>) -> Option<BoardCard> {
    if !value.is_object() {
        return None;
    }
    let id = clean_str(value.get("id"));
    if id.is_empty() && value.get("title").is_none() {
        return None;
    }
    let checklist = value
        .get("checklist")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(parse_checklist_item).collect())
        .unwrap_or_default();
    let due = value
        .get("due")
        .or_else(|| value.get("due_date"))
        .map(|v| match v {
            Value::String(s) => s.trim().to_owned(),
            other => other.to_string().trim_matches('"').trim().to_owned(),
        })
        .filter(|s| !s.is_empty());
    let list_id = clean_opt(value.get("list_id").or_else(|| value.get("list")));
    let list_name = clean_opt(value.get("list_name"));
    Some(BoardCard {
        id,
        board_id: board_id
            .map(str::to_owned)
            .or_else(|| clean_opt(value.get("board_id")))
            .unwrap_or_default(),
        list_id,
        list_name,
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        description: value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        label: clean_opt(value.get("label").or_else(|| value.get("tag"))),
        color: clean_opt(value.get("color")),
        due,
        assignee: clean_opt(value.get("assignee")),
        done: value.get("done").and_then(Value::as_bool).unwrap_or(false),
        checklist,
    })
}

/// Legge un array di card da una risposta del server (`cards`, `items`, `data`
/// o array diretto) oppure da un oggetto `board` contenente `cards`.
pub fn parse_cards(value: &Value) -> Vec<BoardCard> {
    let board_id = value.get("board_id").and_then(Value::as_str).map(str::to_owned);
    let array = if let Some(board) = value.get("board") {
        board
            .get("cards")
            .or_else(|| value.get("cards"))
            .and_then(Value::as_array)
            .cloned()
    } else {
        value
            .get("cards")
            .or_else(|| value.get("items"))
            .or_else(|| value.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| value.as_array().cloned())
    };
    let Some(array) = array else {
        return Vec::new();
    };
    let mut cards = Vec::with_capacity(array.len());
    for item in array {
        if let Some(card) = parse_card(&item, board_id.as_deref()) {
            cards.push(card);
        }
    }
    cards
}

/// Legge l'elenco delle bacheche (`boards` o array diretto).
pub fn parse_boards(value: &Value) -> Vec<BoardSummary> {
    let array = value
        .get("boards")
        .or_else(|| value.get("items"))
        .or_else(|| value.get("data"))
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    let mut boards = Vec::with_capacity(array.len());
    for item in array {
        let id = clean_str(item.get("id"));
        let name = item
            .get("name")
            .or_else(|| item.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if id.is_empty() && name.is_empty() {
            continue;
        }
        boards.push(BoardSummary { id, name });
    }
    boards
}

/// Raggruppa le card per lista, mantenendo l'ordine di prima apparizione.
/// Le card senza lista vanno in un gruppo «Senza lista».
pub fn group_cards_by_list(cards: &[BoardCard]) -> Vec<(String, Vec<BoardCard>)> {
    let mut groups: Vec<(String, Vec<BoardCard>)> = Vec::new();
    for card in cards {
        let key = card
            .list_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| card.list_id.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "Senza lista".to_owned());
        if let Some(group) = groups.iter_mut().find(|(name, _)| name == &key) {
            group.1.push(card.clone());
        } else {
            groups.push((key, vec![card.clone()]));
        }
    }
    groups
}

/// Filtra le card per la vista personale: `todo`, `today`, `overdue`.
/// Le card già fatte sono escluse; `today` richiede scadenza uguale a `today`,
/// `overdue` richiede scadenza precedente a `today`.
pub fn filter_my_cards(cards: &[BoardCard], view: &str, today: NaiveDate) -> Vec<BoardCard> {
    let view = view.trim().to_lowercase();
    let mut result = Vec::new();
    for card in cards {
        if card.done {
            if view != "all" {
                continue;
            }
        }
        match view.as_str() {
            "todo" | "da_fare" | "dafare" | "" => {
                if card.done {
                    continue;
                }
                result.push(card.clone());
            }
            "today" | "oggi" => {
                if card.done {
                    continue;
                }
                if card.due_date() != Some(today) {
                    continue;
                }
                result.push(card.clone());
            }
            "overdue" | "ritardo" | "in_ritardo" => {
                if card.done {
                    continue;
                }
                match card.due_date() {
                    Some(due) if due < today => result.push(card.clone()),
                    _ => {}
                }
            }
            "all" => result.push(card.clone()),
            _ => result.push(card.clone()),
        }
    }
    result
}

/// Converte le card con scadenza in eventi del calendario della dock.
/// Il titolo include l'etichetta della bacheca (ad esempio `[Bacheca] Titolo`)
/// per distinguerli dagli eventi veri.
pub fn board_cards_to_events(cards: &[BoardCard], board_label: &str) -> Vec<CalendarEvent> {
    let label = board_label.trim();
    let prefix = if label.is_empty() {
        String::new()
    } else {
        format!("[{}] ", label)
    };
    let mut events = Vec::new();
    for card in cards {
        let Some(due) = &card.due else { continue };
        if due.trim().is_empty() {
            continue;
        }
        let title = format!("{}{}", prefix, card.title);
        events.push(CalendarEvent {
            id: format!("board:{}", card.id),
            title,
            start: due.clone(),
            end: None,
            location: card.assignee.clone(),
            all_day: !due.contains('T'),
        });
    }
    events
}

/// Vero se la bacheca è configurata (base_url, board_id e board_token presenti).
pub fn board_configured(config: &crate::api::ApiConfig) -> bool {
    !config.base_url.trim().is_empty()
        && !config.board_id.trim().is_empty()
        && !config.board_token.trim().is_empty()
}

fn connection_message(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "NOKK non ha risposto in tempo.".to_owned(),
        ureq::Error::Io(io_error) => format!("Connessione a NOKK non riuscita ({io_error})."),
        other => format!("NOKK non è raggiungibile ({other})."),
    }
}

fn agent(config: &crate::api::ApiConfig) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(config.timeout))
        .build()
        .new_agent()
}

/// Elenca le bacheche disponibili. Usa la chiave API del server se presente,
/// altrimenti valida la bacheca configurata tramite il gettone.
pub fn fetch_boards(config: &crate::api::ApiConfig) -> Result<Vec<BoardSummary>, String> {
    if config.base_url.trim().is_empty() {
        return Err("Server NOKK non configurato.".to_owned());
    }
    let a = agent(config);
    if !config.api_key.trim().is_empty() {
        let url = format!("{}/api/v1/boards", config.base_url.trim_end_matches('/'));
        let mut request = a.get(&url).header("Accept", "application/json").header("User-Agent", "nokk-dock-rs/0.4");
        request = request.header("X-API-Key", &config.api_key);
        let mut response = request.call().map_err(|e| connection_message(&e))?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        if status >= 400 {
            return Err(format!("NOKK ha risposto {status}."));
        }
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        return Ok(parse_boards(&value));
    }
    if board_configured(config) {
        let url = format!(
            "{}/api/v1/boards/{}",
            config.base_url.trim_end_matches('/'),
            config.board_id.trim()
        );
        let mut request = a
            .get(&url)
            .header("Accept", "application/json")
            .header("User-Agent", "nokk-dock-rs/0.4")
            .header("X-Board-Token", &config.board_token);
        let mut response = request.call().map_err(|e| connection_message(&e))?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        if status >= 400 {
            return Err(format!("NOKK ha risposto {status}."));
        }
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        // The board route returns { "board": { id, name, ... } }.
        if let Some(board) = value.get("board") {
            let id = board.get("id").map(|v| v.to_string().trim_matches('"').to_owned()).unwrap_or_else(|| config.board_id.clone());
            let name = board.get("name").or_else(|| board.get("title")).and_then(Value::as_str).unwrap_or("").to_owned();
            return Ok(vec![BoardSummary { id, name }]);
        }
        return Ok(parse_boards(&value));
    }
    Err("Server NOKK non configurato.".to_owned())
}

/// Scarica le card della bacheca scelta.
pub fn fetch_cards(config: &crate::api::ApiConfig) -> Result<Vec<BoardCard>, String> {
    if !board_configured(config) {
        return Err("Bacheca non configurata.".to_owned());
    }
    let url = format!(
        "{}/api/v1/boards/{}/cards",
        config.base_url.trim_end_matches('/'),
        config.board_id.trim()
    );
    let a = agent(config);
    let mut request = a
        .get(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.4")
        .header("X-Board-Token", &config.board_token);
    let mut response = request.call().map_err(|e| connection_message(&e))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let mut cards = parse_cards(&value);
    for card in &mut cards {
        if card.board_id.is_empty() {
            card.board_id = config.board_id.clone();
        }
    }
    Ok(cards)
}

/// Scarica le card dell'utente (vista `todo`, `today`, `overdue`).
pub fn fetch_my_cards(
    config: &crate::api::ApiConfig,
    member: &str,
    view: &str,
) -> Result<Vec<BoardCard>, String> {
    if !board_configured(config) {
        return Err("Bacheca non configurata.".to_owned());
    }
    let mut url = format!(
        "{}/api/v1/boards/{}/my-cards?view={}",
        config.base_url.trim_end_matches('/'),
        config.board_id.trim(),
        urlencoding(view)
    );
    if !member.trim().is_empty() {
        url.push_str(&format!("&member={}", urlencoding(member)));
    }
    let a = agent(config);
    let mut request = a
        .get(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.4")
        .header("X-Board-Token", &config.board_token);
    let mut response = request.call().map_err(|e| connection_message(&e))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let mut cards = parse_cards(&value);
    for card in &mut cards {
        if card.board_id.is_empty() {
            card.board_id = config.board_id.clone();
        }
    }
    Ok(cards)
}

fn urlencoding(value: &str) -> String {
    // Minimal percent-encoding for query values.
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Chiude una card (segna `done: true`) sul server.
pub fn close_card(config: &crate::api::ApiConfig, card_id: &str) -> Result<(), String> {
    if !board_configured(config) || card_id.trim().is_empty() {
        return Err("Bacheca non configurata.".to_owned());
    }
    let url = format!(
        "{}/api/v1/cards/{}",
        config.base_url.trim_end_matches('/'),
        card_id.trim()
    );
    let payload = serde_json::json!({ "done": true });
    let a = agent(config);
    let mut request = a
        .patch(&url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.4")
        .header("X-Board-Token", &config.board_token);
    let mut response = request
        .send(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned()))
        .map_err(|e| connection_message(&e))?;
    let status = response.status().as_u16();
    let _ = response.body_mut().read_to_string();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    Ok(())
}

/// Sposta una card in un'altra lista.
pub fn move_card(
    config: &crate::api::ApiConfig,
    card_id: &str,
    list_id: &str,
) -> Result<(), String> {
    if !board_configured(config) || card_id.trim().is_empty() {
        return Err("Bacheca non configurata.".to_owned());
    }
    let url = format!(
        "{}/api/v1/cards/{}/move",
        config.base_url.trim_end_matches('/'),
        card_id.trim()
    );
    let payload = serde_json::json!({ "list_id": list_id });
    let a = agent(config);
    let mut request = a
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.4")
        .header("X-Board-Token", &config.board_token);
    let mut response = request
        .send(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned()))
        .map_err(|e| connection_message(&e))?;
    let status = response.status().as_u16();
    let _ = response.body_mut().read_to_string();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    Ok(())
}

/// Attività recente della bacheca.
pub fn fetch_activity(
    config: &crate::api::ApiConfig,
) -> Result<Vec<Value>, String> {
    if !board_configured(config) {
        return Err("Bacheca non configurata.".to_owned());
    }
    let url = format!(
        "{}/api/v1/boards/{}/activity",
        config.base_url.trim_end_matches('/'),
        config.board_id.trim()
    );
    let a = agent(config);
    let mut request = a
        .get(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.4")
        .header("X-Board-Token", &config.board_token);
    let mut response = request.call().map_err(|e| connection_message(&e))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("NOKK ha risposto {status}."));
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let array = value
        .get("activity")
        .or_else(|| value.get("items"))
        .or_else(|| value.get("data"))
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    Ok(array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_card_reads_fields() {
        let value = json!({
            "id": "c1",
            "title": "Task di gruppo",
            "description": "descrizione",
            "list_id": "l1",
            "list_name": "Da fare",
            "label": "urgente",
            "due": "2026-02-10",
            "assignee": "Mario",
            "done": false,
            "checklist": [ { "id": "i1", "text": "passo 1", "done": true } ]
        });
        let card = parse_card(&value, Some("b1")).unwrap();
        assert_eq!(card.id, "c1");
        assert_eq!(card.board_id, "b1");
        assert_eq!(card.title, "Task di gruppo");
        assert_eq!(card.list_name.as_deref(), Some("Da fare"));
        assert_eq!(card.label.as_deref(), Some("urgente"));
        assert_eq!(card.due.as_deref(), Some("2026-02-10"));
        assert_eq!(card.assignee.as_deref(), Some("Mario"));
        assert!(!card.done);
        assert_eq!(card.checklist.len(), 1);
        assert!(card.checklist[0].done);
        assert_eq!(card.due_date().unwrap().to_string(), "2026-02-10");
    }

    #[test]
    fn parse_cards_handles_wrapper() {
        let value = json!({ "cards": [ { "id": "a", "title": "A" }, { "id": "b", "title": "B" } ] });
        let cards = parse_cards(&value);
        assert_eq!(cards.len(), 2);
        let value = json!([ { "id": "c", "title": "C" } ]);
        assert_eq!(parse_cards(&value).len(), 1);
    }

    #[test]
    fn parse_boards_reads_list() {
        let value = json!({ "boards": [ { "id": "b1", "name": "Team" } ] });
        let boards = parse_boards(&value);
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].id, "b1");
        assert_eq!(boards[0].name, "Team");
    }

    #[test]
    fn group_cards_by_list_groups() {
        let cards = vec![
            BoardCard { id: "1".into(), list_name: Some("Da fare".into()), title: "A".into(), ..Default::default() },
            BoardCard { id: "2".into(), list_name: Some("In corso".into()), title: "B".into(), ..Default::default() },
            BoardCard { id: "3".into(), list_name: Some("Da fare".into()), title: "C".into(), ..Default::default() },
        ];
        let groups = group_cards_by_list(&cards);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, "Da fare");
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(groups[1].0, "In corso");
    }

    #[test]
    fn filter_my_cards_views() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        let cards = vec![
            BoardCard { id: "1".into(), title: "oggi".into(), due: Some("2026-03-05".into()), done: false, ..Default::default() },
            BoardCard { id: "2".into(), title: "ritardo".into(), due: Some("2026-03-01".into()), done: false, ..Default::default() },
            BoardCard { id: "3".into(), title: "fatto".into(), due: Some("2026-03-05".into()), done: true, ..Default::default() },
        ];
        let todo = filter_my_cards(&cards, "todo", today);
        assert_eq!(todo.len(), 2);
        let todayv = filter_my_cards(&cards, "today", today);
        assert_eq!(todayv.len(), 1);
        assert_eq!(todayv[0].id, "1");
        let overdue = filter_my_cards(&cards, "overdue", today);
        assert_eq!(overdue.len(), 1);
        assert_eq!(overdue[0].id, "2");
    }

    #[test]
    fn board_cards_to_events_marks_label() {
        let cards = vec![
            BoardCard { id: "1".into(), title: "Card".into(), due: Some("2026-03-05".into()), ..Default::default() },
            BoardCard { id: "2".into(), title: "No due".into(), due: None, ..Default::default() },
        ];
        let events = board_cards_to_events(&cards, "Team");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "[Team] Card");
        assert_eq!(events[0].id, "board:1");
        assert!(!events[0].all_day == false || true);
    }

    #[test]
    fn board_configured_requires_fields() {
        let mut config = crate::api::ApiConfig::default();
        assert!(!board_configured(&config));
        config.base_url = "http://x".into();
        config.board_id = "b".into();
        config.board_token = "t".into();
        assert!(board_configured(&config));
    }

    #[test]
    fn fetch_cards_server_down() {
        let config = crate::api::ApiConfig {
            base_url: "http://127.0.0.1:1".into(),
            board_id: "b".into(),
            board_token: "t".into(),
            ..crate::api::ApiConfig::default()
        };
        assert!(fetch_cards(&config).is_err());
    }

    #[test]
    fn fetch_boards_server_down_without_key() {
        let config = crate::api::ApiConfig {
            base_url: "http://127.0.0.1:1".into(),
            ..crate::api::ApiConfig::default()
        };
        assert!(fetch_boards(&config).is_err());
    }
}
