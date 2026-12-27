//! Assistente vocale integrato nel notch: stati, comandi sul PC e cronologia.
//!
//! Il notch può essere usato come un piccolo assistente (stile "Jarvis"):
//! ascolta, pensa, parla, ed esegue comandi concreti sul PC. Questo modulo
//! tiene la logica pura (stati, riconoscimento dei comandi, messaggi di errore,
//! gestione della cronologia) separata dall'interfaccia, così è testabile
//! senza finestra.

use serde_json::Value;

/// Stato dell'assistente nel notch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssistantState {
    /// In riposo: il notch è chiuso o fermo.
    Idle,
    /// Sta ascoltando la voce di Franz.
    Listening,
    /// Sta pensando alla risposta (chiamata a NOKK o elaborazione).
    Thinking,
    /// Sta parlando (testo o voce).
    Speaking,
    /// Errore chiaro, per esempio NOKK non raggiungibile.
    Error(String),
}

impl AssistantState {
    /// Etichetta breve in italiano, mostrata nel notch.
    pub fn label(&self) -> String {
        match self {
            AssistantState::Idle => "Pronto".to_owned(),
            AssistantState::Listening => "Ascolto…".to_owned(),
            AssistantState::Thinking => "Penso…".to_owned(),
            AssistantState::Speaking => "Parlo…".to_owned(),
            AssistantState::Error(message) => format!("Errore: {message}"),
        }
    }

    /// Vero se l'assistente è attivo (non in riposo).
    pub fn is_active(&self) -> bool {
        !matches!(self, AssistantState::Idle)
    }
}

/// Comando concreto sul PC riconosciuto da voce o testo nel notch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssistantCommand {
    /// Apre un'app o un sito.
    Open(String),
    /// Cerca file per nome.
    SearchFiles(String),
    /// Avvia un timer.
    TimerOn(String),
    /// Annulla un timer.
    TimerOff(String),
    /// Alza il volume.
    VolumeUp,
    /// Abbassa il volume.
    VolumeDown,
    /// Mette in pausa o riprende la musica.
    PauseMusic,
    /// Apre il launcher di NOKK.
    OpenLauncher,
    /// Domanda libera per NOKK (testo o voce).
    Chat(String),
}

/// Messaggio chiaro quando NOKK non è raggiungibile: il notch resta usabile.
pub fn unreachable_message() -> &'static str {
    "NOKK non è raggiungibile. Riprovo più tardi; nel frattempo puoi usare i comandi locali."
}

/// Massimo numero di scambi recenti tenuti nella cronologia.
pub const HISTORY_LIMIT: usize = 6;

/// Taglia la cronologia ai `HISTORY_LIMIT` scambi più recenti.
pub fn trim_history(history: &mut Vec<(String, String)>) {
    trim_history_to(history, HISTORY_LIMIT);
}

/// Taglia la cronologia a `limit` scambi (coppie utente/assistente).
pub fn trim_history_to(history: &mut Vec<(String, String)>, limit: usize) {
    // Ogni scambio è una coppia: si conta in coppie, non in righe.
    let max_rows = limit.saturating_mul(2);
    if history.len() > max_rows {
        let start = history.len() - max_rows;
        history.drain(0..start);
    }
}

/// Riconosce un comando concreto dal testo. Se non è un comando, è una chat.
pub fn parse_command(text: &str) -> AssistantCommand {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    // Comandi sul volume.
    if lower == "alza volume" || lower == "volume su" || lower == "aumenta volume" {
        return AssistantCommand::VolumeUp;
    }
    if lower == "abbassa volume" || lower == "volume giu" || lower == "volume giù" || lower == "diminuisci volume" {
        return AssistantCommand::VolumeDown;
    }
    // Pausa musica.
    if lower == "pausa musica" || lower == "pausa" || lower == "stop musica" || lower == "riproduci" {
        return AssistantCommand::PauseMusic;
    }
    // Apri launcher.
    if lower == "apri launcher" || lower == "launcher" || lower == "apri lo strumento" {
        return AssistantCommand::OpenLauncher;
    }
    // Timer.
    if let Some(rest) = lower.strip_prefix("timer ") {
        // "timer 5 min" -> on; "timer stop" / "annulla timer" -> off
        if rest == "stop" || rest == "off" || rest.starts_with("annulla") {
            return AssistantCommand::TimerOff(trimmed.to_owned());
        }
        return AssistantCommand::TimerOn(trimmed.to_owned());
    }
    if lower.starts_with("sveglia ") {
        return AssistantCommand::TimerOn(trimmed.to_owned());
    }
    // Ricerca file.
    if lower.starts_with("cerca file ") || lower.starts_with("file ") {
        let query = trimmed
            .trim_start_matches(|c: char| c.is_alphabetic() || c.is_whitespace())
            .trim()
            .to_owned();
        // Mantieni il testo originale se lo stripping ha tolto troppo.
        let query = if query.is_empty() { trimmed.to_owned() } else { query };
        return AssistantCommand::SearchFiles(query);
    }
    // Apri app o sito.
    if let Some(rest) = lower.strip_prefix("apri ") {
        let target = rest.trim();
        if target.starts_with("http://") || target.starts_with("https://") || target.contains('.') {
            return AssistantCommand::Open(target.to_owned());
        }
        // "apri spotify", "apri blocco note"
        return AssistantCommand::Open(trimmed.to_owned());
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return AssistantCommand::Open(trimmed.to_owned());
    }
    // Tutto il resto è una domanda per NOKK.
    AssistantCommand::Chat(trimmed.to_owned())
}

/// Passaggio di stato dopo aver sentito la voce: se c'è testo, si pensa.
pub fn state_after_hearing(text: &str) -> AssistantState {
    if text.trim().is_empty() {
        AssistantState::Listening
    } else {
        AssistantState::Thinking
    }
}

/// Passaggio di stato quando arriva la risposta: si parla.
pub fn state_after_reply() -> AssistantState {
    AssistantState::Speaking
}

/// Ritorno al riposo dopo aver parlato.
pub fn idle_state() -> AssistantState {
    AssistantState::Idle
}

/// Voce disponibile: vero se l'URL del servizio vocale non è vuoto.
pub fn voice_available(voice_url: &str) -> bool {
    !voice_url.trim().is_empty()
}

/// Formatta la risposta per il notch (testo compatto).
pub fn compact_reply(text: &str, max_chars: usize) -> String {
    crate::small::compact_text(text, max_chars)
}

/// Legge una chiave booleana da un valore JSON (default false).
pub fn json_bool(root: &Value, key: &str) -> bool {
    root.get(key).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_in_italian() {
        assert_eq!(AssistantState::Idle.label(), "Pronto");
        assert_eq!(AssistantState::Listening.label(), "Ascolto…");
        assert_eq!(AssistantState::Thinking.label(), "Penso…");
        assert_eq!(AssistantState::Speaking.label(), "Parlo…");
        assert!(AssistantState::Error("boom".to_owned()).label().contains("boom"));
    }

    #[test]
    fn active_states() {
        assert!(!AssistantState::Idle.is_active());
        assert!(AssistantState::Listening.is_active());
        assert!(AssistantState::Thinking.is_active());
        assert!(AssistantState::Speaking.is_active());
        assert!(AssistantState::Error("x".to_owned()).is_active());
    }

    #[test]
    fn unreachable_message_is_clear() {
        let message = unreachable_message();
        assert!(message.contains("non è raggiungibile"));
        assert!(!message.is_empty());
    }

    #[test]
    fn history_is_trimmed_to_recent_exchanges() {
        let mut history = Vec::new();
        for i in 0..10 {
            history.push(("user".to_owned(), format!("q{i}")));
            history.push(("assistant".to_owned(), format!("a{i}")));
        }
        assert_eq!(history.len(), 20);
        trim_history(&mut history);
        assert_eq!(history.len(), HISTORY_LIMIT * 2);
        assert_eq!(history[0].1, "q4");
        assert_eq!(history.last().unwrap().1, "a9");
    }

    #[test]
    fn trim_history_to_custom_limit() {
        let mut history = vec![
            ("user".to_owned(), "q0".to_owned()),
            ("assistant".to_owned(), "a0".to_owned()),
            ("user".to_owned(), "q1".to_owned()),
            ("assistant".to_owned(), "a1".to_owned()),
        ];
        trim_history_to(&mut history, 1);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].1, "q1");
    }

    #[test]
    fn parse_volume_commands() {
        assert_eq!(parse_command("alza volume"), AssistantCommand::VolumeUp);
        assert_eq!(parse_command("abbassa volume"), AssistantCommand::VolumeDown);
        assert_eq!(parse_command("pausa musica"), AssistantCommand::PauseMusic);
        assert_eq!(parse_command("apri launcher"), AssistantCommand::OpenLauncher);
    }

    #[test]
    fn parse_timer_commands() {
        assert!(matches!(parse_command("timer 5 min"), AssistantCommand::TimerOn(_)));
        assert!(matches!(parse_command("sveglia 7:30"), AssistantCommand::TimerOn(_)));
        assert!(matches!(parse_command("timer stop"), AssistantCommand::TimerOff(_)));
    }

    #[test]
    fn parse_file_search() {
        match parse_command("cerca file relazione") {
            AssistantCommand::SearchFiles(q) => assert!(q.contains("relazione")),
            other => panic!("expected SearchFiles, got {other:?}"),
        }
        match parse_command("file appunti") {
            AssistantCommand::SearchFiles(q) => assert!(q.contains("appunti")),
            other => panic!("expected SearchFiles, got {other:?}"),
        }
    }

    #[test]
    fn parse_open_commands() {
        match parse_command("apri spotify") {
            AssistantCommand::Open(t) => assert!(t.contains("spotify")),
            other => panic!("expected Open, got {other:?}"),
        }
        match parse_command("apri https://example.com") {
            AssistantCommand::Open(t) => assert_eq!(t, "https://example.com"),
            other => panic!("expected Open, got {other:?}"),
        }
        match parse_command("https://example.com") {
            AssistantCommand::Open(t) => assert_eq!(t, "https://example.com"),
            other => panic!("expected Open, got {other:?}"),
        }
    }

    #[test]
    fn unknown_text_becomes_chat() {
        match parse_command("che tempo fa oggi") {
            AssistantCommand::Chat(t) => assert_eq!(t, "che tempo fa oggi"),
            other => panic!("expected Chat, got {other:?}"),
        }
    }

    #[test]
    fn hearing_state_transitions() {
        assert_eq!(state_after_hearing(""), AssistantState::Listening);
        assert_eq!(state_after_hearing("apri spotify"), AssistantState::Thinking);
        assert_eq!(state_after_reply(), AssistantState::Speaking);
        assert_eq!(idle_state(), AssistantState::Idle);
    }

    #[test]
    fn voice_available_checks_url() {
        assert!(voice_available("http://127.0.0.1:8010/transcribe"));
        assert!(!voice_available("  "));
        assert!(!voice_available(""));
    }

    #[test]
    fn compact_reply_shortens() {
        let long = "parola ".repeat(60);
        let short = compact_reply(&long, 20);
        assert_eq!(short.chars().count(), 20);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn json_bool_defaults_false() {
        assert!(!json_bool(&serde_json::json!({}), "x"));
        assert!(json_bool(&serde_json::json!({ "x": true }), "x"));
    }
}
