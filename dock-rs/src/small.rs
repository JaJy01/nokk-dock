//! Finestra piccola: impostazioni e testi compatti.
//!
//! La sezione `small_window` di `dock.json` decide dove nasce la finestra
//! piccola (in basso), quanto è grande e cosa mostra. La finestra piccola
//! rilegge questa sezione mentre è aperta, così le modifiche valgono subito.

use serde_json::{Value, json};

/// Chiave della sezione in `dock.json`.
pub const SECTION: &str = "small_window";

/// Dove sta la finestra piccola, in basso sullo schermo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmallPosition {
    Left,
    Center,
    Right,
}

impl SmallPosition {
    pub fn key(self) -> &'static str {
        match self {
            SmallPosition::Left => "left",
            SmallPosition::Center => "center",
            SmallPosition::Right => "right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SmallPosition::Left => "Sinistra",
            SmallPosition::Center => "Centro",
            SmallPosition::Right => "Destra",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "left" => SmallPosition::Left,
            "center" => SmallPosition::Center,
            _ => SmallPosition::Right,
        }
    }
}

/// Dimensione della finestra piccola. Misure in punti (logici), non pixel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmallSize {
    Small,
    Medium,
    Large,
}

impl SmallSize {
    pub fn key(self) -> &'static str {
        match self {
            SmallSize::Small => "small",
            SmallSize::Medium => "medium",
            SmallSize::Large => "large",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SmallSize::Small => "Piccola",
            SmallSize::Medium => "Media",
            SmallSize::Large => "Grande",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "small" => SmallSize::Small,
            "large" => SmallSize::Large,
            _ => SmallSize::Medium,
        }
    }

    pub fn dimensions(self) -> eframe::egui::Vec2 {
        match self {
            SmallSize::Small => eframe::egui::Vec2::new(340.0, 130.0),
            SmallSize::Medium => eframe::egui::Vec2::new(420.0, 170.0),
            SmallSize::Large => eframe::egui::Vec2::new(520.0, 225.0),
        }
    }
}

/// Quanto testo mostra la finestra piccola.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmallDensity {
    Compact,
    Normal,
}

impl SmallDensity {
    pub fn key(self) -> &'static str {
        match self {
            SmallDensity::Compact => "compact",
            SmallDensity::Normal => "normal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SmallDensity::Compact => "Solo risposta",
            SmallDensity::Normal => "Domanda e risposta",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "normal" => SmallDensity::Normal,
            _ => SmallDensity::Compact,
        }
    }
}

/// Sezione `small_window` di `dock.json`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SmallWindowConfig {
    pub enabled: bool,
    pub position: SmallPosition,
    pub size: SmallSize,
    pub density: SmallDensity,
    pub audio: bool,
}

impl Default for SmallWindowConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: SmallPosition::Right,
            size: SmallSize::Medium,
            density: SmallDensity::Compact,
            audio: true,
        }
    }
}

impl SmallWindowConfig {
    /// Legge la sezione; valori mancanti o non validi tornano ai valori di base.
    pub fn from_root(root: &Value) -> Self {
        let section = root.get(SECTION);
        let enabled = section
            .and_then(|value| value.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let position = section
            .and_then(|value| value.get("position"))
            .and_then(Value::as_str)
            .map(SmallPosition::from_key)
            .unwrap_or(SmallPosition::Right);
        let size = section
            .and_then(|value| value.get("size"))
            .and_then(Value::as_str)
            .map(SmallSize::from_key)
            .unwrap_or(SmallSize::Medium);
        let density = section
            .and_then(|value| value.get("density"))
            .and_then(Value::as_str)
            .map(SmallDensity::from_key)
            .unwrap_or(SmallDensity::Compact);
        let audio = section
            .and_then(|value| value.get("audio"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Self {
            enabled,
            position,
            size,
            density,
            audio,
        }
    }

    /// Scrive la sezione in `root`, senza toccare le altre sezioni.
    pub fn write_to(&self, root: &mut Value) {
        if !root.is_object() {
            *root = json!({});
        }
        root[SECTION] = json!({
            "enabled": self.enabled,
            "position": self.position.key(),
            "size": self.size.key(),
            "density": self.density.key(),
            "audio": self.audio,
        });
    }

    /// Numero massimo di caratteri della risposta mostrata.
    pub fn answer_limit(&self) -> usize {
        match (self.size, self.density) {
            (SmallSize::Small, SmallDensity::Compact) => 90,
            (SmallSize::Small, SmallDensity::Normal) => 120,
            (SmallSize::Medium, SmallDensity::Compact) => 160,
            (SmallSize::Medium, SmallDensity::Normal) => 230,
            (SmallSize::Large, SmallDensity::Compact) => 240,
            (SmallSize::Large, SmallDensity::Normal) => 330,
        }
    }

    /// Numero massimo di caratteri della domanda (solo con testo normale).
    pub fn question_limit(&self) -> usize {
        match self.size {
            SmallSize::Small => 50,
            SmallSize::Medium => 70,
            SmallSize::Large => 90,
        }
    }
}

/// Vero se la risposta va letta ad alta voce.
pub fn should_speak(audio_enabled: bool, text: &str) -> bool {
    audio_enabled && !text.trim().is_empty()
}

/// Testo su una riga, accorciato con «…»: niente elenchi lunghi nella
/// finestra piccola.
pub fn compact_text(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let kept: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_small_window_defaults_to_bottom_right_and_a_medium_size() {
        let config = SmallWindowConfig::from_root(&json!({}));
        assert_eq!(config, SmallWindowConfig::default());
        assert!(config.enabled);
        assert_eq!(config.position, SmallPosition::Right);
        assert_eq!(config.size, SmallSize::Medium);
        assert_eq!(config.density, SmallDensity::Compact);
        assert_eq!(
            SmallSize::Medium.dimensions(),
            eframe::egui::Vec2::new(420.0, 170.0)
        );
    }

    #[test]
    fn the_position_reads_left_center_and_right() {
        let left = SmallWindowConfig::from_root(&json!({ "small_window": { "position": "left" } }));
        assert_eq!(left.position, SmallPosition::Left);
        let center = SmallWindowConfig::from_root(&json!({ "small_window": { "position": "center" } }));
        assert_eq!(center.position, SmallPosition::Center);
        let right = SmallWindowConfig::from_root(&json!({ "small_window": { "position": "right" } }));
        assert_eq!(right.position, SmallPosition::Right);
        // Valore strano: si torna alla destra.
        let odd = SmallWindowConfig::from_root(&json!({ "small_window": { "position": "alto" } }));
        assert_eq!(odd.position, SmallPosition::Right);
    }

    #[test]
    fn the_size_reads_small_medium_and_large_and_keeps_the_order() {
        let small = SmallWindowConfig::from_root(&json!({ "small_window": { "size": "small" } }));
        let medium = SmallWindowConfig::from_root(&json!({ "small_window": { "size": "medium" } }));
        let large = SmallWindowConfig::from_root(&json!({ "small_window": { "size": "large" } }));
        assert_eq!(small.size, SmallSize::Small);
        assert_eq!(medium.size, SmallSize::Medium);
        assert_eq!(large.size, SmallSize::Large);
        assert!(small.size.dimensions().x < medium.size.dimensions().x);
        assert!(medium.size.dimensions().x < large.size.dimensions().x);
        assert!(small.size.dimensions().y < medium.size.dimensions().y);
        assert!(medium.size.dimensions().y < large.size.dimensions().y);
        // Ogni misura resta piccola e leggibile.
        assert!(large.size.dimensions().x <= 520.0 && large.size.dimensions().y <= 225.0);
        // Valore strano: si torna alla misura media.
        let odd = SmallWindowConfig::from_root(&json!({ "small_window": { "size": "enorme" } }));
        assert_eq!(odd.size, SmallSize::Medium);
    }

    #[test]
    fn the_density_limits_the_answer_text() {
        let compact = SmallWindowConfig {
            density: SmallDensity::Compact,
            ..SmallWindowConfig::default()
        };
        let normal = SmallWindowConfig {
            density: SmallDensity::Normal,
            ..SmallWindowConfig::default()
        };
        assert!(compact.answer_limit() <= normal.answer_limit());
        for size in [SmallSize::Small, SmallSize::Medium, SmallSize::Large] {
            let c = SmallWindowConfig { size, ..compact };
            let n = SmallWindowConfig { size, ..normal };
            assert!(c.answer_limit() >= 80);
            assert!(n.answer_limit() <= 400);
            assert!(n.question_limit() <= 100);
        }
        assert_eq!(
            SmallWindowConfig::from_root(&json!({ "small_window": { "density": "normal" } })).density,
            SmallDensity::Normal
        );
        assert!(SmallWindowConfig::from_root(&json!({})).audio);
        assert!(!SmallWindowConfig::from_root(&json!({ "small_window": { "audio": false } })).audio);
    }

    #[test]
    fn should_speak_respects_audio_toggle() {
        assert!(should_speak(true, "ciao"));
        assert!(!should_speak(false, "ciao"));
        assert!(!should_speak(true, "   "));
    }

    #[test]
    fn compact_text_collapses_spaces_and_shortens_long_answers() {
        assert_eq!(compact_text("  ciao\n\nmondo  ", 40), "ciao mondo");
        let long = "parola ".repeat(60);
        let short = compact_text(&long, 30);
        assert_eq!(short.chars().count(), 30);
        assert!(short.ends_with('…'));
        assert!(!short.contains('\n'));
    }

    #[test]
    fn the_settings_write_and_read_the_small_window_section() {
        let mut root = json!({ "nokk": { "desktop": "on" }, "theme": { "preset": "mint" } });
        let config = SmallWindowConfig {
            enabled: false,
            position: SmallPosition::Right,
            size: SmallSize::Large,
            density: SmallDensity::Normal,
            audio: false,
        };
        config.write_to(&mut root);
        assert_eq!(root["small_window"]["enabled"], json!(false));
        assert_eq!(root["small_window"]["position"], json!("right"));
        assert_eq!(root["small_window"]["size"], json!("large"));
        assert_eq!(root["small_window"]["density"], json!("normal"));
        assert_eq!(root["small_window"]["audio"], json!(false));
        // Le altre sezioni non cambiano.
        assert_eq!(root["nokk"]["desktop"], json!("on"));
        assert_eq!(root["theme"]["preset"], json!("mint"));
        assert_eq!(SmallWindowConfig::from_root(&root), config);

        // Salvataggio su file, come fa il dock in `dock.json`.
        let path = std::env::temp_dir().join(format!(
            "nokk-small-window-test-{}.json",
            std::process::id()
        ));
        let text = serde_json::to_string_pretty(&root).unwrap();
        std::fs::write(&path, text).unwrap();
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(SmallWindowConfig::from_root(&saved), config);
        let _ = std::fs::remove_file(&path);
    }
}
