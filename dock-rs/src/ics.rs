//! Calendari ICS pubblici (Google «indirizzo segreto in formato iCal», Apple).
//!
//! Solo HTTPS, nessun account. Il file viene salvato in locale per l'uso offline.
//! Ricorrenze gestite: FREQ=DAILY e FREQ=WEEKLY (con BYDAY, INTERVAL, COUNT,
//! UNTIL) e EXDATE. Non gestite: FREQ=MONTHLY/YEARLY, RDATE, fusi orari diversi
//! da UTC/locale (si tratta l'orario come locale), e regole complesse.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Utc};
use crate::calendar::CalendarEvent;

/// Scarica il file ICS da un URL HTTPS.
pub fn fetch_ics(url: &str) -> Result<String, String> {
    if !url.trim().to_lowercase().starts_with("https://") {
        return Err("L'indirizzo ICS deve essere HTTPS.".to_owned());
    }
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .build()
        .new_agent();
    let mut response = agent
        .get(url.trim())
        .header("User-Agent", "nokk-dock-rs/0.1")
        .call()
        .map_err(|error| format!("Calendario ICS non raggiungibile ({error})."))?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(format!("Il calendario ICS ha risposto {status}."));
    }
    response
        .body_mut()
        .read_to_string()
        .map_err(|error| format!("File ICS non leggibile ({error})."))
}

pub fn load_cache(path: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

pub fn save_cache(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, text);
}

/// Espande il file ICS in eventi compresi tra `range_start` e `range_end`.
pub fn parse_ics(text: &str, range_start: NaiveDate, range_end: NaiveDate) -> Vec<CalendarEvent> {
    // Unfold delle righe (RFC 5545).
    let mut unfolded: Vec<String> = Vec::new();
    for line in text.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !unfolded.is_empty() {
            let last = unfolded.last_mut().unwrap();
            last.push_str(line.trim_start_matches([' ', '\t']));
        } else {
            unfolded.push(line.to_owned());
        }
    }

    let mut events = Vec::new();
    let mut in_event = false;
    let mut props: Vec<(String, String)> = Vec::new();
    for line in unfolded {
        let trimmed = line.trim();
        if trimmed == "BEGIN:VEVENT" {
            in_event = true;
            props.clear();
            continue;
        }
        if trimmed == "END:VEVENT" {
            if in_event {
                if let Some(event_props) = collect_props(&props) {
                    expand_event(event_props, range_start, range_end, &mut events);
                }
            }
            in_event = false;
            props.clear();
            continue;
        }
        if in_event {
            if let Some((name, value)) = split_prop(trimmed) {
                props.push((name, value));
            }
        }
    }
    events
}

struct EventProps {
    uid: String,
    summary: String,
    location: Option<String>,
    start: NaiveDateTime,
    all_day: bool,
    end: Option<NaiveDateTime>,
    rrule: Option<String>,
    exdates: Vec<NaiveDate>,
}

fn collect_props(props: &[(String, String)]) -> Option<EventProps> {
    let mut uid = String::new();
    let mut summary = String::new();
    let mut location = None;
    let mut start = None;
    let mut all_day = false;
    let mut end = None;
    let mut rrule = None;
    let mut exdates = Vec::new();
    for (name, value) in props {
        let upper = name.to_uppercase();
        if upper == "UID" {
            uid = value.clone();
        } else if upper == "SUMMARY" {
            summary = unescape(value);
        } else if upper == "LOCATION" {
            location = Some(unescape(value));
        } else if upper == "DTSTART" || upper.starts_with("DTSTART;") {
            if let Some((dt, ad)) = parse_dt(value) {
                start = Some(dt);
                all_day = ad;
            }
        } else if upper == "DTEND" || upper.starts_with("DTEND;") {
            if let Some((dt, _)) = parse_dt(value) {
                end = Some(dt);
            }
        } else if upper == "RRULE" {
            rrule = Some(value.clone());
        } else if upper == "EXDATE" || upper.starts_with("EXDATE;") {
            for part in value.split(',') {
                if let Some((dt, _)) = parse_dt(part) {
                    exdates.push(dt.date());
                }
            }
        }
    }
    let start = start?;
    if summary.is_empty() {
        summary = "(senza titolo)".to_owned();
    }
    if uid.is_empty() {
        uid = summary.clone();
    }
    Some(EventProps {
        uid,
        summary,
        location,
        start,
        all_day,
        end,
        rrule,
        exdates,
    })
}

fn split_prop(line: &str) -> Option<(String, String)> {
    let colon = line.find(':')?;
    let name = line[..colon].to_owned();
    let value = line[colon + 1..].to_owned();
    Some((name, value))
}

fn unescape(value: &str) -> String {
    value
        .replace("\\n", "\n")
        .replace("\\N", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

fn parse_dt(value: &str) -> Option<(NaiveDateTime, bool)> {
    let value = value.trim();
    // UTC con Z
    if let Some(stripped) = value.strip_suffix('Z') {
        if stripped.len() == 15 && stripped.contains('T') {
            let dt = NaiveDateTime::parse_from_str(stripped, "%Y%m%dT%H%M%S").ok()?;
            let utc = dt.and_utc();
            let local = utc.with_timezone(&chrono::Local);
            return Some((local.naive_local(), false));
        }
        if stripped.len() == 8 {
            let date = NaiveDate::parse_from_str(stripped, "%Y%m%d").ok()?;
            return Some((date.and_hms_opt(0, 0, 0).unwrap(), true));
        }
    }
    if value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
        return Some((date.and_hms_opt(0, 0, 0).unwrap(), true));
    }
    if value.len() == 15 && value.contains('T') {
        let dt = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
        return Some((dt, false));
    }
    None
}

fn expand_event(props: EventProps, range_start: NaiveDate, range_end: NaiveDate, out: &mut Vec<CalendarEvent>) {
    let duration = props
        .end
        .map(|end| end - props.start)
        .unwrap_or_else(|| Duration::hours(1));
    // Senza ricorrenza: evento singolo.
    let Some(rrule) = props.rrule.clone() else {
        let date = props.start.date();
        if date >= range_start && date <= range_end {
            push_occurrence(out, &props, props.start, duration, props.all_day);
        }
        return;
    };
    // Parse parametri RRULE.
    let mut freq = String::new();
    let mut interval: i64 = 1;
    let mut count: Option<usize> = None;
    let mut until: Option<NaiveDateTime> = None;
    let mut byday: Vec<String> = Vec::new();
    for part in rrule.split(';') {
        let mut pieces = part.splitn(2, '=');
        let key = pieces.next().unwrap_or("").to_uppercase();
        let val = pieces.next().unwrap_or("");
        match key.as_str() {
            "FREQ" => freq = val.to_uppercase(),
            "INTERVAL" => interval = val.parse().unwrap_or(1).max(1),
            "COUNT" => count = val.parse().ok(),
            "UNTIL" => {
                if let Some((dt, _)) = parse_dt(val) {
                    until = Some(dt);
                }
            }
            "BYDAY" => {
                byday = val.split(',').map(|s| s.trim().to_uppercase()).collect();
            }
            _ => {}
        }
    }

    let mut emitted = 0usize;
    match freq.as_str() {
        "DAILY" => {
            let mut current = props.start;
            while current.date() <= range_end {
                if current.date() >= range_start
                    && current.date() >= props.start.date()
                    && !props.exdates.contains(&current.date())
                {
                    if let Some(u) = until {
                        if current > u {
                            break;
                        }
                    }
                    push_occurrence(out, &props, current, duration, props.all_day);
                    emitted += 1;
                    if let Some(c) = count {
                        if emitted >= c {
                            break;
                        }
                    }
                }
                current = current + Duration::days(interval);
                if current.date() > range_end {
                    break;
                }
            }
        }
        "WEEKLY" => {
            if byday.is_empty() {
                byday = vec![weekday_code(props.start.date().weekday())];
            }
            let mut date = props.start.date();
            // Parti dall'inizio della settimana del DTSTART.
            while date <= range_end {
                if date >= props.start.date() && date <= range_end && date >= range_start {
                    let week_diff = (date - props.start.date()).num_days() / 7;
                    if week_diff % interval == 0 && byday.contains(&weekday_code(date.weekday())) {
                        if !props.exdates.contains(&date) {
                            let dt = if props.all_day {
                                date.and_hms_opt(0, 0, 0).unwrap()
                            } else {
                                date.and_time(props.start.time())
                            };
                            if let Some(u) = until {
                                if dt > u {
                                    // stop
                                } else {
                                    push_occurrence(out, &props, dt, duration, props.all_day);
                                    emitted += 1;
                                }
                            } else {
                                push_occurrence(out, &props, dt, duration, props.all_day);
                                emitted += 1;
                            }
                            if let Some(c) = count {
                                if emitted >= c {
                                    break;
                                }
                            }
                        }
                    }
                }
                date = date + Duration::days(1);
            }
        }
        _ => {
            // FREQ non gestita: evento singolo se in range.
            let date = props.start.date();
            if date >= range_start && date <= range_end {
                push_occurrence(out, &props, props.start, duration, props.all_day);
            }
        }
    }
    let _ = range_start;
}

fn push_occurrence(
    out: &mut Vec<CalendarEvent>,
    props: &EventProps,
    start: NaiveDateTime,
    duration: Duration,
    all_day: bool,
) {
    let end = start + duration;
    out.push(CalendarEvent {
        id: format!("ics:{}:{}", props.uid, start.format("%Y%m%dT%H%M%S")),
        title: props.summary.clone(),
        start: if all_day {
            start.date().format("%Y-%m-%d").to_string()
        } else {
            start.format("%Y-%m-%dT%H:%M").to_string()
        },
        end: Some(if all_day {
            end.date().format("%Y-%m-%d").to_string()
        } else {
            end.format("%Y-%m-%dT%H:%M").to_string()
        }),
        location: props.location.clone(),
        all_day,
    });
}

fn weekday_code(weekday: chrono::Weekday) -> String {
    match weekday {
        chrono::Weekday::Mon => "MO",
        chrono::Weekday::Tue => "TU",
        chrono::Weekday::Wed => "WE",
        chrono::Weekday::Thu => "TH",
        chrono::Weekday::Fri => "FR",
        chrono::Weekday::Sat => "SA",
        chrono::Weekday::Sun => "SU",
    }
    .to_owned()
}
