//! La barra: una pillola agganciata in alto che si apre in un pannello a schede.
//!
//! L'idea è quella delle notch di Nusa: da chiusa mostra solo l'essenziale
//! (brano o meteo, ora, batteria), al passaggio del mouse si allarga e mostra
//! le schede Musica, Meteo, Ora, Appunti e NOKK. Tutto disegnato con egui, senza
//! immagini: forme, testi e angoli arrotondati veri.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText, Stroke, Vec2};
use serde_json::Value;

use crate::data::{self, Snapshot, WeatherSettings};
use crate::small::{SmallDensity, SmallPosition, SmallSize, SmallWindowConfig};

const PANEL_RADIUS: u8 = 23;
/// Misure di partenza, poi sovrascritte da `layout` in `dock.json`.
const DEFAULT_COMPACT: Vec2 = Vec2::new(376.0, 46.0);
const DEFAULT_EXPANDED: Vec2 = Vec2::new(560.0, 306.0);
/// Margine trasparente attorno alla pillola: serve agli angoli arrotondati,
/// così il bordo della finestra non taglia il disegno.
const DEFAULT_MARGIN: f32 = 6.0;
/// Quanto si aspetta prima di richiudersi quando il mouse esce.
const COLLAPSE_AFTER: Duration = Duration::from_millis(450);
/// Durata dell'apertura e della chiusura.
const OPEN_TIME: f32 = 0.22;
/// Molla morbida per l'apertura e la chiusura: rigida ma smorzata, così il
/// notch si muove con naturalezza invece di avanzare a passi uguali.
const SPRING_STIFFNESS: f32 = 150.0;
/// Smorzamento della molla: sopra il critico evita oscillazioni vistose.
const SPRING_DAMPING: f32 = 20.0;
/// Soglia sotto la quale il valore si considera arrivato.
const SPRING_EPSILON: f32 = 0.0005;
/// Quanto cresce il pannello quando mostra le impostazioni.
const SETTINGS_EXTRA: f32 = 258.0;
/// Misura della finestrella che a schermo intero mostra solo il microfono attivo.
const INDICATOR_SIZE: f32 = 18.0;
/// Distanza dal bordo dello schermo per quella finestrella.
const INDICATOR_GAP: f32 = 6.0;
/// Versione e commit con cui è nato il binario (dal `build.rs`).
const VERSION: &str = env!("CARGO_PKG_VERSION");
const COMMIT: &str = match option_env!("NOKK_COMMIT") {
    Some(value) => value,
    None => "sconosciuto",
};
/// Da dove si guarda se il ramo è più avanti del binario.
const UPDATE_URL: &str =
    "https://api.github.com/repos/MrFranz2010/ai/commits?sha=nokk-dock-rs&per_page=1";

/// Dove sta la barra in cima allo schermo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Anchor {
    Left,
    Center,
    Right,
}

impl Anchor {
    fn key(self) -> &'static str {
        match self {
            Anchor::Left => "left",
            Anchor::Center => "center",
            Anchor::Right => "right",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Anchor::Left => "Sinistra",
            Anchor::Center => "Centro",
            Anchor::Right => "Destra",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "left" => Anchor::Left,
            "right" => Anchor::Right,
            _ => Anchor::Center,
        }
    }
}

/// Misure della barra e dove si aggancia, da `layout` in `dock.json`.
#[derive(Clone, Copy)]
struct Layout {
    compact: Vec2,
    expanded: Vec2,
    anchor: Anchor,
    /// Pixels of transparent air between the drawing and the window edge.
    margin: f32,
    /// Distanza dal bordo superiore dello schermo, in forma pillola: il notch
    /// nasce sempre attaccato.
    top_gap: f32,
    /// Si ritira quando un'altra finestra occupa tutto lo schermo.
    auto_hide: bool,
    /// Si riduce quando la finestra in primo piano è un browser.
    browser_hide: bool,
    /// Forma a notch: la barra nasce dal bordo dello schermo, con gli angoli
    /// in alto squadrati, invece di restare una pillola staccata.
    notch: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            compact: DEFAULT_COMPACT,
            expanded: DEFAULT_EXPANDED,
            anchor: Anchor::Center,
            margin: DEFAULT_MARGIN,
            top_gap: 0.0,
            auto_hide: false,
            browser_hide: true,
            notch: false,
        }
    }
}

impl Layout {
    /// Spazio trasparente attorno al disegno: `margin` a sinistra, a destra e
    /// in basso, più quello in alto tranne in forma notch, dove la barra nasce
    /// dal bordo dello schermo. Serve agli angoli arrotondati e alla cornice,
    /// non a rimpicciolire la barra.
    fn air(&self) -> Vec2 {
        let top = if self.notch { 0.0 } else { self.margin };
        Vec2::new(self.margin * 2.0, self.margin + top)
    }

    /// Dimensione della finestra che contiene la pillola chiusa: il disegno
    /// resta quello configurato (`compact`), il margine si aggiunge fuori.
    fn compact_window(&self) -> Vec2 {
        self.compact + self.air()
    }

    /// Come `compact_window`, per il pannello aperto.
    fn expanded_window(&self) -> Vec2 {
        self.expanded + self.air()
    }

    /// Coordinata superiore della finestra: la pillola può stare staccata dal
    /// bordo dello schermo (`top_gap`), il notch ci nasce attaccato.
    fn screen_y(&self) -> f32 {
        if self.notch {
            0.0
        } else {
            self.top_gap
        }
    }

    fn from_config(root: &Value) -> Self {
        let layout = root.get("layout");
        let read = |key: &str, fallback: f32, min: f32, max: f32| -> f32 {
            layout
                .and_then(|section| section.get(key))
                .and_then(Value::as_f64)
                .map(|value| (value as f32).clamp(min, max))
                .unwrap_or(fallback)
        };
        let read_bool = |key: &str, fallback: bool| -> bool {
            layout
                .and_then(|section| section.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(fallback)
        };
        let compact = Vec2::new(
            read("compact_width", DEFAULT_COMPACT.x, 280.0, 620.0),
            read("compact_height", DEFAULT_COMPACT.y, 34.0, 72.0),
        );
        let expanded = Vec2::new(
            read("panel_width", DEFAULT_EXPANDED.x, 420.0, 960.0).max(compact.x),
            read("panel_height", DEFAULT_EXPANDED.y, 240.0, 640.0).max(compact.y + 90.0),
        );
        let anchor = layout
            .and_then(|section| section.get("anchor"))
            .and_then(Value::as_str)
            .map(Anchor::from_key)
            .unwrap_or(Anchor::Center);
        Self {
            compact,
            expanded,
            anchor,
            margin: read("margin", DEFAULT_MARGIN, 0.0, 24.0),
            top_gap: read("top_gap", 0.0, 0.0, 64.0),
            auto_hide: read_bool("auto_hide", false),
            browser_hide: read_bool("browser_hide", true),
            notch: read_bool("notch", false),
        }
    }
}

// ---------------------------------------------------------------- schede

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Music,
    Weather,
    System,
    Clock,
    Clipboard,
    Nokk,
    Calendar,
    Tasks,
    News,
    Received,
    /// Non sta nell'elenco `widgets`: si apre dall'ingranaggio in fondo al rail.
    Settings,
}

impl Tab {
    /// Le schede che si possono accendere e spegnere dalle impostazioni.
    /// Novità e Ricevuti restano raggiungibili dal launcher, non come schede.
    const WIDGETS: [Tab; 8] = [
        Tab::Music,
        Tab::Weather,
        Tab::System,
        Tab::Clock,
        Tab::Clipboard,
        Tab::Nokk,
        Tab::Calendar,
        Tab::Tasks,
    ];

    fn key(self) -> &'static str {
        match self {
            Tab::Music => "music",
            Tab::Weather => "weather",
            Tab::System => "system",
            Tab::Clock => "clock",
            Tab::Clipboard => "clipboard",
            Tab::Nokk => "nokk",
            Tab::Calendar => "calendar",
            Tab::Tasks => "tasks",
            Tab::News => "news",
            Tab::Received => "received",
            Tab::Settings => "settings",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Music => "Musica",
            Tab::Weather => "Meteo",
            Tab::System => "Sistema",
            Tab::Clock => "Ora",
            Tab::Clipboard => "Appunti",
            Tab::Nokk => "NOKK",
            Tab::Calendar => "Calendario",
            Tab::Tasks => "Task",
            Tab::News => "Novità",
            Tab::Received => "Ricevuti",
            Tab::Settings => "Impostazioni",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::Music => "note",
            Tab::Weather => "sun",
            Tab::System => "cpu",
            Tab::Clock => "clock",
            Tab::Clipboard => "clipboard",
            Tab::Nokk => "spark",
            Tab::Calendar => "calendar",
            Tab::Tasks => "tasks",
            Tab::News => "news",
            Tab::Received => "inbox",
            Tab::Settings => "gear",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "music" => Some(Tab::Music),
            "weather" => Some(Tab::Weather),
            "system" => Some(Tab::System),
            "clock" => Some(Tab::Clock),
            "clipboard" => Some(Tab::Clipboard),
            "nokk" => Some(Tab::Nokk),
            "calendar" => Some(Tab::Calendar),
            "tasks" => Some(Tab::Tasks),
            _ => None,
        }
    }
}

/// Preset del tema, nell'ordine mostrato nelle impostazioni.
const THEMES: [(&str, &str); 5] = [
    ("nokk", "Nokk"),
    ("midnight", "Midnight"),
    ("graphite", "Graphite"),
    ("mint", "Mint"),
    ("sand", "Sand"),
];

/// Colori d'accento proposti; `None` lascia quello del preset.
const ACCENTS: [(Option<&str>, Color32, &str); 7] = [
    (None, Color32::from_rgb(0x8a, 0x8a, 0x90), "automatico"),
    (Some("#ffffff"), Color32::from_rgb(0xff, 0xff, 0xff), "bianco"),
    (Some("#4f9dff"), Color32::from_rgb(0x4f, 0x9d, 0xff), "blu"),
    (Some("#f0b429"), Color32::from_rgb(0xf0, 0xb4, 0x29), "ambra"),
    (Some("#4fd1a5"), Color32::from_rgb(0x4f, 0xd1, 0xa5), "menta"),
    (Some("#e8714a"), Color32::from_rgb(0xe8, 0x71, 0x4a), "arancio"),
    (Some("#e26a9a"), Color32::from_rgb(0xe2, 0x6a, 0x9a), "rosa"),
];

/// Scrive la configurazione su file, creando la cartella se manca.
fn write_config(path: &std::path::Path, root: &Value) -> bool {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(root) {
        Ok(mut text) => {
            text.push('\n');
            std::fs::write(path, text).is_ok()
        }
        Err(_) => false,
    }
}

/// Crea (o sistema) la sezione `key` di un oggetto JSON.
fn section<'a>(root: &'a mut Value, key: &str) -> &'a mut Value {
    if !root.is_object() {
        *root = Value::Object(serde_json::Map::new());
    }
    let object = root.as_object_mut().expect("config è un oggetto");
    let entry = object
        .entry(key.to_owned())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(serde_json::Map::new());
    }
    entry
}

/// Schede del pannello, nell'ordine dato da `widgets` (tutte se manca).
fn tabs_from(root: &Value) -> Vec<Tab> {
    let tabs: Vec<Tab> = root
        .get("widgets")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter_map(Tab::from_key)
                .collect()
        })
        .unwrap_or_default();
    if tabs.is_empty() {
        Tab::WIDGETS.to_vec()
    } else {
        tabs
    }
}

// ---------------------------------------------------------------- tema

#[derive(Clone)]
pub(crate) struct Palette {
    pub(crate) panel: Color32,
    pub(crate) soft: Color32,
    pub(crate) border: Color32,
    pub(crate) text: Color32,
    pub(crate) muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) on_accent: Color32,
}

fn hex(value: &str, fallback: Color32) -> Color32 {
    let text = value.trim().trim_start_matches('#');
    if text.len() != 6 {
        return fallback;
    }
    let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&text[range], 16).ok();
    match (parse(0..2), parse(2..4), parse(4..6)) {
        (Some(r), Some(g), Some(b)) => Color32::from_rgb(r, g, b),
        _ => fallback,
    }
}

/// Quanto un colore è chiaro, da 0 (nero) a 1 (bianco).
fn luminance(color: Color32) -> f32 {
    (0.2126 * color.r() as f32 + 0.7152 * color.g() as f32 + 0.0722 * color.b() as f32) / 255.0
}

/// Curva morbida in entrata e in uscita: 0..1 verso 0..1.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Avanza una molla smorzata di un passo `dt` (in secondi) verso `target`.
/// Aggiorna valore e velocità sul posto: morbida in entrata e in uscita,
/// senza scatti, e si ferma quando è abbastanza vicina.
pub(crate) fn spring_step(value: &mut f32, velocity: &mut f32, target: f32, dt: f32) {
    let dt = dt.clamp(0.001, 0.05);
    let acceleration = (target - *value) * SPRING_STIFFNESS - *velocity * SPRING_DAMPING;
    *velocity += acceleration * dt;
    // La velocità non deve crescere senza limite se il fotogramma è lento.
    *velocity = velocity.clamp(-8.0, 8.0);
    *value += *velocity * dt;
    if (*value - target).abs() < SPRING_EPSILON && velocity.abs() < SPRING_EPSILON {
        *value = target;
        *velocity = 0.0;
    }
}

fn prune(color: Color32, toward: Color32, amount: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    Color32::from_rgb(
        mix(color.r(), toward.r()),
        mix(color.g(), toward.g()),
        mix(color.b(), toward.b()),
    )
}

impl Palette {
    /// Preset del dock con le eventuali sovrascritture di `theme.*`.
    pub(crate) fn from_config(root: &Value) -> Self {
        let preset = root
            .get("theme")
            .and_then(|theme| theme.get("preset"))
            .and_then(Value::as_str)
            .unwrap_or("nokk");
        let base = match preset {
            "midnight" => ("#070a10", "#0f141d", "#1d2532", "#eef2f8", "#7d8798", "#4f9dff", false),
            "graphite" => ("#15161a", "#1e2026", "#2b2e36", "#eceef2", "#8b8f9a", "#f0b429", false),
            "mint" => ("#0b1512", "#14211c", "#21342c", "#e6f2ec", "#87a294", "#4fd1a5", false),
            "sand" => ("#efe9dd", "#fbf8f2", "#ddd5c6", "#221f1a", "#6d675c", "#b4643a", true),
            _ => ("#000000", "#08080a", "#1d1d20", "#f5f5f7", "#8a8a90", "#ffffff", false),
        };
        let theme = root.get("theme");
        let read = |key: &str, fallback: &str| -> String {
            theme
                .and_then(|value| value.get(key))
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(fallback)
                .to_owned()
        };
        let background = hex(&read("background", base.0), hex(base.0, Color32::BLACK));
        let panel = hex(&read("panel", base.1), hex(base.1, Color32::BLACK));
        let border = hex(&read("border", base.2), hex(base.2, Color32::BLACK));
        let text = hex(&read("text", base.3), hex(base.3, Color32::WHITE));
        let muted = hex(&read("muted", base.4), hex(base.4, Color32::GRAY));
        let mut accent = hex(&read("accent", base.5), hex(base.5, Color32::WHITE));
        let light = base.6;
        // Un accento quasi dello stesso colore del pannello (per esempio nero
        // su nero) farebbe sparire la scheda scelta e il pulsante play: viene
        // schiarito verso il colore del testo.
        if (luminance(accent) - luminance(panel)).abs() < 0.22 {
            accent = prune(accent, text, 0.7);
        }
        // Testo dell'accento: quello, fra testo e sfondo, che si legge meglio.
        let on_accent = if (luminance(accent) - luminance(background)).abs()
            >= (luminance(accent) - luminance(text)).abs()
        {
            background
        } else {
            text
        };
        Self {
            panel,
            soft: prune(panel, text, if light { 0.05 } else { 0.06 }),
            border,
            text,
            muted,
            accent,
            on_accent,
        }
    }

    fn hover(&self) -> Color32 {
        prune(self.soft, self.accent, 0.10)
    }

    /// Applica a uno [`egui::Style`] colori e angoli coerenti con questa
    /// palette: controlli con fondo scuro, testo leggibile, bordo visibile
    /// per slider e menu a tendina (anche aperti e al passaggio del mouse).
    pub(crate) fn apply_to_style(&self, style: &mut egui::Style) {
        let corner = CornerRadius::same(8);
        let hover = self.hover();
        style.visuals.dark_mode = luminance(self.panel) < 0.5;
        style.visuals.override_text_color = None;
        style.visuals.panel_fill = Color32::TRANSPARENT;
        style.visuals.window_fill = self.panel;
        style.visuals.window_stroke = Stroke::new(1.0, self.border);
        style.visuals.window_corner_radius = corner;
        style.visuals.menu_corner_radius = corner;
        style.visuals.extreme_bg_color = prune(self.panel, self.text, 0.04);
        style.visuals.faint_bg_color = self.soft;
        style.visuals.code_bg_color = self.soft;
        style.visuals.text_edit_bg_color = Some(prune(self.panel, self.text, 0.04));
        style.visuals.hyperlink_color = self.accent;
        style.visuals.selection.bg_fill = self.accent;
        style.visuals.selection.stroke = Stroke::new(1.0, self.on_accent);
        style.visuals.slider_trailing_fill = true;
        style.visuals.handle_shape = egui::style::HandleShape::Circle;
        let make = |bg: Color32, stroke: Color32, fg: Color32| {
            egui::style::WidgetVisuals {
                bg_fill: bg,
                weak_bg_fill: bg,
                bg_stroke: Stroke::new(1.0, stroke),
                fg_stroke: Stroke::new(1.0, fg),
                corner_radius: corner,
                expansion: 0.0,
            }
        };
        style.visuals.widgets.noninteractive = make(self.soft, self.border, self.text);
        style.visuals.widgets.inactive = make(self.soft, self.border, self.text);
        style.visuals.widgets.hovered = make(hover, self.accent, self.text);
        style.visuals.widgets.active = make(self.accent, self.accent, self.on_accent);
        style.visuals.widgets.open = make(self.soft, self.accent, self.text);
    }
}

// ---------------------------------------------------------------- voce

/// Fondo scala della barra del livello (RMS): 2000 = 100%, la soglia più bassa.
const VOICE_METER_FULL: f32 = 2000.0;

/// Prova dal vivo nella scheda Impostazioni.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceTestKind {
    Wake,
    Level,
}

/// Stato della prova dal vivo, letto dal thread grafico a ogni fotogramma.
struct VoiceTest {
    kind: VoiceTestKind,
    running: bool,
    level: f32,
    peak: f32,
    threshold: f32,
    status: String,
    ok: Option<bool>,
}

fn level_percent(level: f32) -> String {
    format!("{:.0}%", (level / VOICE_METER_FULL * 100.0).clamp(0.0, 100.0))
}

/// Barra del livello del microfono con la tacca della soglia della wake word.
fn voice_meter(ui: &mut egui::Ui, palette: &Palette, level: f32, threshold: f32) {
    let width = ui.available_width().min(420.0);
    let (area, _) = ui.allocate_exact_size(Vec2::new(width, 10.0), egui::Sense::hover());
    let bar = Rect::from_min_size(area.min + Vec2::new(0.0, 2.0), Vec2::new(area.width(), 6.0));
    let painter = ui.painter();
    painter.rect_filled(bar, CornerRadius::same(3), palette.soft);
    let fraction = (level / VOICE_METER_FULL).clamp(0.0, 1.0);
    if fraction > 0.0 {
        let filled = Rect::from_min_size(
            bar.min,
            Vec2::new((bar.width() * fraction).max(2.0), bar.height()),
        );
        painter.rect_filled(filled, CornerRadius::same(3), palette.accent);
    }
    let tick_x = area.left() + area.width() * (threshold / VOICE_METER_FULL).clamp(0.0, 1.0);
    painter.line_segment(
        [
            egui::pos2(tick_x, area.top()),
            egui::pos2(tick_x, area.bottom()),
        ],
        Stroke::new(1.2, palette.text),
    );
}

// ---------------------------------------------------------------- app

/// Avviso a comparsa per una cosa ricevuta: sparisce da solo dopo qualche secondo.
#[derive(Clone, Debug)]
struct ReceivedToast {
    message: String,
    until: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CalendarViewMode {
    Month,
    Week,
    Day,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PomodoroPhase {
    Work,
    Break,
}

pub struct Dock {
    palette: Palette,
    snapshot: Snapshot,
    inbox: std::sync::mpsc::Receiver<Snapshot>,
    tab: Tab,
    tabs: Vec<Tab>,
    /// 0 = pillola, 1 = pannello aperto: è il valore che si anima.
    open: f32,
    /// Velocità della molla dell'apertura.
    open_velocity: f32,
    /// Dove sta andando l'animazione.
    target_open: bool,
    /// 0 = altezza normale, 1 = altezza delle impostazioni.
    settings_open: f32,
    /// Velocità della molla dell'altezza delle impostazioni.
    settings_open_velocity: f32,
    /// Ultima dimensione chiesta alla finestra.
    size: Vec2,
    /// Ultima ordinata chiesta alla finestra (distanza dal bordo dello schermo).
    window_y: f32,
    /// La barra è fuori schermo perché c'è un'app a tutto schermo.
    hidden: bool,
    /// Punto scelto sulla barra della musica mentre la si trascina.
    seek_preview: Option<f32>,
    /// Avvio con Windows: `None` finché non si è guardato nel registro.
    autostart: Option<bool>,
    autostart_checked: bool,
    /// Esito del controllo aggiornamenti e canale da cui arriva.
    update: Option<String>,
    update_rx: Option<std::sync::mpsc::Receiver<String>>,
    /// Ultime release e commit di NOKK Dock letti da GitHub (cache o rete).
    news: crate::news::News,
    /// Secondi Unix dell'ultimo download riuscito; 0 se manca la cache.
    news_at: u64,
    news_cache: PathBuf,
    news_rx: Option<std::sync::mpsc::Receiver<Result<crate::news::News, String>>>,
    news_notice: Option<String>,
    /// Eventi del calendario dal server NOKK (vuoto se offline).
    calendar_events: Vec<crate::calendar::CalendarEvent>,
    /// Mese mostrato: (anno, mese 1..12).
    calendar_month: (i32, u32),
    /// Giorno scelto nella griglia.
    calendar_selected: chrono::NaiveDate,
    calendar_rx: Option<std::sync::mpsc::Receiver<Result<Vec<crate::calendar::CalendarEvent>, String>>>,
    /// Intervallo (primo, ultimo giorno) già chiesto al server.
    calendar_range: Option<(chrono::NaiveDate, chrono::NaiveDate)>,
    /// Ultima volta che si è chiesto qualcosa al server.
    calendar_checked_at: Option<Instant>,
    /// Avviso mostrato al posto degli eventi (server assente o errore).
    calendar_notice: Option<String>,
    /// Vista del calendario: mese, settimana o giorno.
    calendar_view_mode: CalendarViewMode,
    /// Eventi salvati in locale (creati dal dock o dal launcher).
    local_events: Vec<crate::calendar::CalendarEvent>,
    local_events_path: PathBuf,
    /// Link ICS pubblico (Google/Apple) configurato dall'utente.
    ics_url: String,
    /// Eventi letti dal file ICS (espansi).
    ics_events: Vec<crate::calendar::CalendarEvent>,
    ics_raw: Option<String>,
    ics_path: PathBuf,
    ics_last_fetch: Option<Instant>,
    ics_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Form di creazione evento aperto.
    event_form_open: bool,
    event_form_title: String,
    event_form_date: String,
    event_form_time: String,
    event_form_all_day: bool,
    event_form_status: Option<String>,
    /// Eventi per cui è già stata mostrata la notifica.
    notified_events: std::collections::HashSet<String>,
    /// Avviso a comparsa per un evento imminente.
    event_toast: Option<ReceivedToast>,
    /// Campo nuova task.
    new_task_title: String,
    new_task_time: String,
    /// Modifica di una task.
    editing_task: Option<String>,
    edit_task_title: String,
    edit_task_due: String,
    edit_task_priority: u8,
    /// Task locali.
    tasks: Vec<crate::tasks::Task>,
    tasks_path: PathBuf,
    tasks_rx: Option<std::sync::mpsc::Receiver<Result<Vec<crate::tasks::Task>, String>>>,
    tasks_last_sync: Option<Instant>,
    /// Ultimo errore di sincronizzazione delle task (mostrato nella scheda).
    tasks_notice: Option<String>,
    /// Card della bacheca di gruppo scelta.
    board_cards: Vec<crate::boards::BoardCard>,
    board_cards_rx: Option<std::sync::mpsc::Receiver<Result<Vec<crate::boards::BoardCard>, String>>>,
    board_cards_last: Option<Instant>,
    board_cards_notice: Option<String>,
    /// Prova di connessione bacheca.
    board_test_rx: Option<std::sync::mpsc::Receiver<Result<Vec<crate::boards::BoardSummary>, String>>>,
    board_test_msg: Option<String>,
    /// Campi di input per la bacheca.
    board_id_input: String,
    board_token_input: String,
    /// Pomodoro.
    pomodoro_task: Option<String>,
    pomodoro_phase: PomodoroPhase,
    pomodoro_deadline: Option<Instant>,
    pomodoro_running: bool,
    pomodoro_work_min: u32,
    pomodoro_break_min: u32,
    /// Note, link e file mandati da altri utenti NOKK (`ricevuti.json`).
    received: Vec<crate::received::ReceivedItem>,
    received_path: PathBuf,
    received_seen_path: PathBuf,
    received_rx: Option<std::sync::mpsc::Receiver<crate::received::ReceivedEvent>>,
    /// Chiavi delle voci arrivate dopo l'apertura (pallino sulla scheda).
    received_unread: Vec<String>,
    /// Avviso a comparsa dentro la dock, con clic che apre «Ricevuti».
    received_toast: Option<ReceivedToast>,
    received_notice: Option<String>,
    /// Ultimo messaggio delle impostazioni (avvio automatico, ricarica).
    notice: Option<String>,
    left_at: Option<Instant>,
    popup_grace_until: Option<Instant>,
    config_path: PathBuf,
    api_ready: bool,
    placed: bool,
    /// Quando la finestra è stata ridimensionata l'ultima volta.
    last_size: Instant,
    /// Ultima stampa delle misure di diagnostica (`NOKK_DOCK_DEBUG=1`).
    debug_at: Instant,
    /// Raggio degli angoli da `theme.radius`.
    radius: u8,
    /// Copertina: indirizzo e texture già caricata.
    art: Option<(String, egui::TextureHandle)>,
    /// Misure della barra e aggancio, da `layout` in `dock.json`.
    layout: Layout,
    /// Configurazione così com'è su disco: le impostazioni la modificano.
    root: Value,
    /// Per dire al thread del meteo che la città è cambiata.
    weather_tx: std::sync::mpsc::Sender<WeatherSettings>,
    /// Testo in modifica nel campo della città.
    city: String,
    /// Quando è stato scritto `dock.json` l'ultima volta.
    saved: Option<Instant>,
    /// Microfoni del PC: si leggono quando si apre la scheda Impostazioni.
    mics: Vec<String>,
    mics_loaded: bool,
    /// Stato dell'assistente nel notch (ascolto/pensiero/parola).
    assistant_state: crate::assistant::AssistantState,
    /// Animazione (molla) dell'indicatore dell'assistente nel notch.
    assistant_pulse: f32,
    assistant_pulse_velocity: f32,
    /// Rilevamento browser: stato stabile (con debounce) e candidato.
    browser_mode: bool,
    browser_candidate: bool,
    browser_candidate_since: Instant,
    /// Prova dal vivo in corso o appena finita (wake word / livello).
    voice_test: Option<Arc<Mutex<VoiceTest>>>,
    /// Download del modello TinyASR in corso.
    tinyasr_download_rx: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    tinyasr_download_progress: Option<Arc<Mutex<(u64, u64)>>>,
    phonlet_download_rx: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    phonlet_download_progress: Option<Arc<Mutex<(u64, u64)>>>,
    /// In attesa dei tasti per la scorciatoia del launcher.
    hotkey_capture: bool,
    /// Estensioni lette nella scheda Impostazioni.
    extensions: Vec<crate::extensions::Extension>,
    extensions_loaded: bool,
    ext_remove_pending: Option<String>,
    /// Cartelle per la ricerca file, come testo nel campo delle impostazioni.
    files_text: String,
    /// Chiave API del server principale (nokk.main_api_key).
    main_key: String,
    /// Campi di «NOKK di riserva» nelle impostazioni.
    fallback_key: String,
    fallback_url: String,
    fallback_model: String,
    /// Esito di «Prova chiave» in arrivo dal thread.
    fallback_test_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    fallback_test_msg: Option<String>,
}

impl Dock {
    fn new(cc: &eframe::CreationContext<'_>, config_path: PathBuf) -> Self {
        let mut root: Value = std::fs::read_to_string(&config_path)
            .ok()
            .and_then(|text| {
                serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
            })
            .unwrap_or(Value::Null);
        if !root.is_object() {
            root = serde_json::json!({});
        }
        let palette = Palette::from_config(&root);
        let weather = WeatherSettings::from_value(&root);
        let city = weather.city.clone();
        let tabs = tabs_from(&root);
        let files_text = crate::tools::FilesConfig::raw_text(&root);
        let fallback = crate::fallback::FallbackConfig::from_value(&root);
        let (inbox, weather_tx) = data::spawn(weather);
        let api = crate::api::ApiConfig::from_value(&root);
        let api_ready = api.configured();
        let main_key = api.main_api_key;
        let news_cache = crate::news::cache_path(&config_path);
        let cached_news = crate::news::load_cache(&news_cache);
        let news = cached_news
            .as_ref()
            .map(|cache| cache.news.clone())
            .unwrap_or_default();
        let news_at = cached_news
            .as_ref()
            .map(|cache| cache.fetched_at)
            .unwrap_or(0);
        let received_path = crate::received::ReceivedConfig::from_root(&root, &config_path).path;
        let received_seen_path = crate::received::seen_path(&config_path);
        let received = crate::received::load_items(&received_path);
        let (received_tx, received_rx) = std::sync::mpsc::channel();
        crate::received::spawn_watch(
            received_path.clone(),
            received_seen_path.clone(),
            received_tx,
        );
        let layout = Layout::from_config(&root);
        let radius = root
            .get("theme")
            .and_then(|theme| theme.get("radius"))
            .and_then(Value::as_u64)
            .map(|value| value.clamp(8, 34) as u8)
            .unwrap_or(PANEL_RADIUS);

        cc.egui_ctx.all_styles_mut(|style| {
            palette.apply_to_style(style);
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        });
        // Disegna alla risoluzione fisica del monitor su cui sta la finestra,
        // così il bordo e gli angoli arrotondati non vengono stirati.
        cc.egui_ctx
            .set_pixels_per_point(crate::native::scale_factor());
        cc.egui_ctx.tessellation_options_mut(|options| {
            options.feathering = true;
            options.feathering_size_in_pixels = 1.0;
        });
        // Su Windows l'icona vicino all'orologio: il dock non sta nella barra
        // delle applicazioni, ma nella tray.
        crate::native::start_tray(&cc.egui_ctx);

        Self {
            palette,
            snapshot: Snapshot::default(),
            inbox,
            tab: tabs[0],
            tabs,
            open: 0.0,
            open_velocity: 0.0,
            target_open: false,
            settings_open: 0.0,
            settings_open_velocity: 0.0,
            size: layout.compact_window(),
            window_y: 0.0,
            hidden: false,
            seek_preview: None,
            autostart: None,
            autostart_checked: false,
            update: None,
            update_rx: None,
            news,
            news_at,
            news_cache,
            news_rx: None,
            news_notice: None,
            calendar_events: Vec::new(),
            calendar_month: {
                let today = chrono::Local::now().date_naive();
                use chrono::Datelike;
                (today.year(), today.month())
            },
            calendar_selected: chrono::Local::now().date_naive(),
            calendar_rx: None,
            calendar_range: None,
            calendar_checked_at: None,
            calendar_notice: None,
            calendar_view_mode: CalendarViewMode::Month,
            local_events: crate::calendar::load_local_events(
                &config_path.with_file_name("calendar-local.json"),
            ),
            local_events_path: config_path.with_file_name("calendar-local.json"),
            ics_url: root
                .get("calendar")
                .and_then(|c| c.get("ics_url"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            ics_events: Vec::new(),
            ics_raw: None,
            ics_path: config_path.with_file_name("calendar-ics.ics"),
            ics_last_fetch: None,
            ics_rx: None,
            event_form_open: false,
            event_form_title: String::new(),
            event_form_date: String::new(),
            event_form_time: String::new(),
            event_form_all_day: false,
            event_form_status: None,
            notified_events: std::collections::HashSet::new(),
            event_toast: None,
            new_task_title: String::new(),
            new_task_time: String::new(),
            editing_task: None,
            edit_task_title: String::new(),
            edit_task_due: String::new(),
            edit_task_priority: 1,
            tasks: crate::tasks::load_local(&config_path.with_file_name("tasks.json")),
            tasks_path: config_path.with_file_name("tasks.json"),
            tasks_rx: None,
            tasks_last_sync: None,
            tasks_notice: None,
            board_cards: Vec::new(),
            board_cards_rx: None,
            board_cards_last: None,
            board_cards_notice: None,
            board_test_rx: None,
            board_test_msg: None,
            board_id_input: root.get("nokk").and_then(|n| n.get("board_id")).and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            board_token_input: root.get("nokk").and_then(|n| n.get("board_token")).and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            pomodoro_task: None,
            pomodoro_phase: PomodoroPhase::Work,
            pomodoro_deadline: None,
            pomodoro_running: false,
            pomodoro_work_min: root
                .get("pomodoro")
                .and_then(|p| p.get("work_minutes"))
                .and_then(Value::as_u64)
                .unwrap_or(25) as u32,
            pomodoro_break_min: root
                .get("pomodoro")
                .and_then(|p| p.get("break_minutes"))
                .and_then(Value::as_u64)
                .unwrap_or(5) as u32,
            received,
            received_path,
            received_seen_path,
            received_rx: Some(received_rx),
            received_unread: Vec::new(),
            received_toast: None,
            received_notice: None,
            notice: None,
            left_at: None,
            popup_grace_until: None,
            config_path,
            api_ready,
            placed: false,
            last_size: Instant::now(),
            debug_at: Instant::now(),
            radius,
            art: None,
            layout,
            root,
            weather_tx,
            city,
            saved: None,
            mics: Vec::new(),
            mics_loaded: false,
            voice_test: None,
            tinyasr_download_rx: None,
            tinyasr_download_progress: None,
            phonlet_download_rx: None,
            phonlet_download_progress: None,
            assistant_state: crate::assistant::AssistantState::Idle,
            assistant_pulse: 0.0,
            assistant_pulse_velocity: 0.0,
            browser_mode: false,
            browser_candidate: false,
            browser_candidate_since: Instant::now(),
            hotkey_capture: false,
            extensions: Vec::new(),
            extensions_loaded: false,
            ext_remove_pending: None,
            files_text,
            main_key,
            fallback_key: fallback.api_key.clone(),
            fallback_url: fallback.provider_url.clone(),
            fallback_model: fallback.model.clone(),
            fallback_test_rx: None,
            fallback_test_msg: None,
        }
    }

    /// L'ascolto della wake word è acceso (`voice.enabled`, vero se manca).
    fn listening_enabled(&self) -> bool {
        crate::voice::wake_enabled_from(&self.root)
    }

    /// Cambia la destinazione dell'animazione: la finestra ci arriva da sola,
    /// un fotogramma alla volta, senza scatti.
    fn set_target(&mut self, open: bool) {
        self.target_open = open;
        if !open {
            self.left_at = None;
            // La pillola riassume una scheda vera, non le impostazioni.
            if self.tab == Tab::Settings {
                self.tab = self.tabs[0];
            }
        }
    }

    /// Regione di hover che include la dock e, se aperto, il popup del menu.
    /// Il margine copre il percorso cursore → menu.
    pub fn hover_region(panel: Rect, popup: Option<Rect>) -> Rect {
        let mut region = panel.expand(6.0);
        if let Some(popup) = popup {
            region = region.union(popup.expand(12.0));
        }
        region
    }

    /// Vero se la dock deve restare aperta: popup aperto o cursore nella regione.
    pub fn should_keep_open(popup_open: bool, pointer_in_region: bool) -> bool {
        popup_open || pointer_in_region
    }

    /// Vero se l'auto-hide deve nascondere la dock. L'ascolto della wake word
    /// attivo la tiene visibile, come un popup aperto.
    pub fn auto_hide_hidden(
        auto_hide: bool,
        target_open: bool,
        listening_active: bool,
        fullscreen: bool,
    ) -> bool {
        auto_hide && !target_open && !listening_active && fullscreen
    }

    /// Dimensione del pannello aperto: le impostazioni hanno una riga in più.
    fn open_size(&self) -> Vec2 {
        let window = self.layout.expanded_window();
        Vec2::new(
            window.x,
            window.y + SETTINGS_EXTRA * smooth(self.settings_open),
        )
    }

    /// Dimensione piena della scheda aperta, senza animazione.
    fn open_size_target(&self) -> Vec2 {
        let window = self.layout.expanded_window();
        Vec2::new(
            window.x,
            window.y
                + if self.tab == Tab::Settings {
                    SETTINGS_EXTRA
                } else {
                    0.0
                },
        )
    }

    /// Coordinata sinistra della finestra secondo l'aggancio scelto.
    fn origin_x(&self, screen: f32, width: f32) -> f32 {
        let free = (screen - width).max(0.0);
        match self.layout.anchor {
            Anchor::Left => 0.0,
            Anchor::Right => free,
            Anchor::Center => free * 0.5,
        }
    }

    /// Dimensione della finestra per il punto in cui sta l'animazione.
    fn frame_size(&self) -> Vec2 {
        let t = smooth(self.open);
        let opened = self.open_size();
        let compact = self.layout.compact_window();
        Vec2::new(
            compact.x + (opened.x - compact.x) * t,
            compact.y + (opened.y - compact.y) * t,
        )
    }

    /// Raggio degli angoli del disegno: in forma notch i due in alto restano
    /// squadrati, perché la barra nasce dal bordo dello schermo.
    fn shape_radius(&self) -> CornerRadius {
        let r = self.radius;
        if self.layout.notch {
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: r,
                se: r,
            }
        } else {
            CornerRadius::same(r)
        }
    }

    /// Rettangolo della pillola (o del pannello) dentro la finestra: sta dalla
    /// parte dell'aggancio, così anche se la finestra non ha ancora la misura
    /// chiesta la pillola resta attaccata al bordo giusto invece di spostarsi.
    fn panel_rect(&self, viewport: Rect) -> Rect {
        place_panel(self.frame_size(), &self.layout, viewport)
    }

    /// Fa avanzare l'animazione e ridimensiona la finestra solo quando cambia
    /// davvero: un resize a ogni fotogramma sarebbe un lampo.
    fn animate(&mut self, ctx: &egui::Context) {
        // Passo costante nel tempo, poi la curva morbida la dà `smooth`: così
        // l'animazione dura sempre gli stessi millisecondi.
        let dt = ctx.input(|input| input.stable_dt).clamp(0.001, 0.05);
        let open_goal = if self.target_open { 1.0 } else { 0.0 };
        let height_goal = if self.tab == Tab::Settings { 1.0 } else { 0.0 };
        let mut moving = false;
        let open_before = self.open;
        spring_step(&mut self.open, &mut self.open_velocity, open_goal, dt);
        if (self.open - open_before).abs() > SPRING_EPSILON
            || self.open_velocity.abs() > SPRING_EPSILON
            || (self.open - open_goal).abs() > SPRING_EPSILON
        {
            moving = true;
        }
        let settings_before = self.settings_open;
        spring_step(
            &mut self.settings_open,
            &mut self.settings_open_velocity,
            height_goal,
            dt,
        );
        if (self.settings_open - settings_before).abs() > SPRING_EPSILON
            || self.settings_open_velocity.abs() > SPRING_EPSILON
            || (self.settings_open - height_goal).abs() > SPRING_EPSILON
        {
            moving = true;
        }
        // Molla dell'indicatore dell'assistente: si accende quando è attivo.
        let assistant_goal = if self.assistant_state.is_active() { 1.0 } else { 0.0 };
        let pulse_before = self.assistant_pulse;
        spring_step(
            &mut self.assistant_pulse,
            &mut self.assistant_pulse_velocity,
            assistant_goal,
            dt,
        );
        if (self.assistant_pulse - pulse_before).abs() > SPRING_EPSILON
            || self.assistant_pulse_velocity.abs() > SPRING_EPSILON
            || (self.assistant_pulse - assistant_goal).abs() > SPRING_EPSILON
        {
            moving = true;
        }
        if moving {
            // Animazione a 60 fps o più: si chiede il fotogramma successivo
            // subito, senza aspettare eventi.
            ctx.request_repaint();
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        // La finestra passa subito alla misura piena e ci resta finché
        // l'animazione non è finita: ridimensionarla a ogni fotogramma è quello
        // che faceva scattare tutto su Windows. Il disegno cresce dentro la
        // finestra, che nei 220 ms in più è solo trasparente.
        // A schermo intero con l'ascolto acceso la finestra diventa un segno
        // minimo in alto a destra, senza barra né pannello.
        let indicator_only = self.hidden && self.listening_enabled();
        let target = if indicator_only {
            Vec2::splat(INDICATOR_SIZE)
        } else if self.target_open {
            self.open_size_target()
        } else if self.open > 0.0 {
            self.size
        } else {
            self.layout.compact_window()
        };
        // Se il sistema non ha davvero applicato la misura chiesta (su Windows
        // succede al primo fotogramma e dopo un cambio dalle impostazioni) la
        // pillola verrebbe tagliata: si richiede, con calma, finché combacia.
        let actual = ctx.input(|input| input.viewport().inner_rect).map(|r| r.size());
        let stale = actual.is_some_and(|actual| (actual - target).length() > 2.0);
        let asked_early = self.last_size.elapsed() < Duration::from_millis(400);
        // La spaziatura dal bordo si cambia dalle impostazioni: la finestra si
        // sposta subito, senza aspettare un'apertura. Quando c'è un'app a tutto
        // schermo la si porta fuori dallo schermo (non la si nasconde: una
        // finestra invisibile non riceve più fotogrammi e non tornerebbe).
        let y = if self.hidden {
            if indicator_only {
                INDICATOR_GAP
            } else {
                -self.size.y - 40.0
            }
        } else {
            self.layout.screen_y()
        };
        let moved = (y - self.window_y).abs() > 0.5;
        if (target - self.size).length() > 0.5 || (stale && !asked_early) || moved {
            self.size = target;
            self.last_size = Instant::now();
            self.window_y = y;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
            // La finestra resta agganciata dove dicono `layout.anchor` e la
            // spaziatura dal bordo.
            if let Some(monitor) = ctx.input(|input| input.viewport().monitor_size) {
                let x = if indicator_only {
                    monitor.x - target.x - INDICATOR_GAP
                } else {
                    self.origin_x(monitor.x, target.x)
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
            }
        }
    }

    /// Con `NOKK_DOCK_DEBUG=1` scrive una volta al secondo che misura ha chiesto
    /// alla finestra, che misura ha davvero e quanto è grande lo schermo: è il
    /// modo più veloce per capire chi non sta rispettando cosa.
    fn debug_sizes(&mut self, ctx: &egui::Context) {
        if std::env::var_os("NOKK_DOCK_DEBUG").is_none()
            || self.debug_at.elapsed() < Duration::from_millis(1000)
        {
            return;
        }
        self.debug_at = Instant::now();
        let show = |size: Option<Vec2>| match size {
            Some(size) => format!("{:.0}x{:.0}", size.x, size.y),
            None => "?".to_owned(),
        };
        let (actual, monitor) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.inner_rect.map(|rect| rect.size()),
                viewport.monitor_size,
            )
        });
        let art_note = if self.snapshot.music.art_error.is_empty() {
            String::new()
        } else {
            format!(" (errore: {})", self.snapshot.music.art_error)
        };
        eprintln!(
            "dock: chiesto {:.0}x{:.0}, reale {}, schermo {}, forma {}, margine {:.0}, musica {}, copertina {}{art_note}",
            self.size.x,
            self.size.y,
            show(actual),
            show(monitor),
            if self.layout.notch { "notch" } else { "pillola" },
            self.layout.margin,
            self.snapshot.music.status,
            if self.art.is_some() { "sì" } else { "no" },
        );
    }

    fn drain(&mut self) {
        while let Ok(snapshot) = self.inbox.try_recv() {
            self.snapshot = snapshot;
        }
    }

    /// Carica la copertina una volta sola: la texture resta finché cambia il brano.
    fn sync_art(&mut self, ctx: &egui::Context) {
        let Some(art) = self.snapshot.art.clone() else {
            self.art = None;
            return;
        };
        if self
            .art
            .as_ref()
            .map(|(key, _)| key == &art.key)
            .unwrap_or(false)
        {
            return;
        }
        let image =
            egui::ColorImage::from_rgba_unmultiplied([art.width as usize, art.height as usize], &art.rgba);
        let texture = ctx.load_texture("copertina", image, egui::TextureOptions::LINEAR);
        self.art = Some((art.key.clone(), texture));
    }

    /// Riga che riassume la scheda scelta, per la pillola chiusa.
    fn compact_line(&self) -> String {
        if self.pomodoro_running {
            if let Some(deadline) = self.pomodoro_deadline {
                let secs = deadline.saturating_duration_since(Instant::now()).as_secs();
                let m = secs / 60;
                let s = secs % 60;
                let name = self
                    .pomodoro_task
                    .as_ref()
                    .and_then(|id| self.tasks.iter().find(|t| t.id == *id))
                    .map(|t| t.title.clone())
                    .unwrap_or_else(|| "Pomodoro".to_owned());
                let phase = if self.pomodoro_phase == PomodoroPhase::Work {
                    "lavoro"
                } else {
                    "pausa"
                };
                return format!("{} {:02}:{:02} · {}", phase, m, s, name);
            }
        }
        // Prossimo evento imminente: ha la precedenza nella pillola.
        if let Some((dt, event)) = self.next_upcoming_event() {
            let now = chrono::Local::now().naive_local();
            let minutes = (dt - now).num_minutes();
            if (0..=120).contains(&minutes) {
                if minutes <= 1 {
                    return format!("Ora: {}", event.title);
                }
                return format!("Tra {} min: {}", minutes, event.title);
            }
        }
        if let Some(toast) = &self.received_toast {
            if Instant::now() < toast.until {
                return toast.message.clone();
            }
        }
        match self.tab {
            Tab::Music => {
                let music = &self.snapshot.music;
                if music.active {
                    music.line()
                } else if music.message.is_empty() {
                    "Nessuna musica".to_owned()
                } else {
                    music.message.clone()
                }
            }
            Tab::System => self.snapshot.system.line(),
            Tab::Weather => {
                let weather = &self.snapshot.weather;
                if !weather.error.is_empty() {
                    weather.error.clone()
                } else {
                    format!("{} · {}", weather.temperature_text(), weather.label)
                }
            }
            Tab::Clock => format!("{}\u{2009}·\u{2009}{}", self.snapshot.time, self.snapshot.date),
            Tab::Clipboard => self
                .snapshot
                .clipboard
                .first()
                .cloned()
                .unwrap_or_else(|| "Appunti vuoti".to_owned()),
            Tab::Nokk => "Chiedi a NOKK".to_owned(),
            Tab::Calendar => "Calendario".to_owned(),
            Tab::Tasks => "Task".to_owned(),
            Tab::News => {
                if self.news.is_empty() {
                    "Novità da GitHub".to_owned()
                } else {
                    crate::news::update_status(&self.news, crate::news::CURRENT_VERSION).message()
                }
            }
            Tab::Received => {
                if self.received.is_empty() {
                    "Nessuna cosa ricevuta".to_owned()
                } else {
                    format!("Ricevuti · {}", self.received.len())
                }
            }
            Tab::Settings => "Impostazioni del dock".to_owned(),
        }
    }

    fn battery_text(&self) -> String {
        match self.snapshot.battery {
            Some(level) => {
                if self.snapshot.charging {
                    format!("{level}% ⚡")
                } else {
                    format!("{level}%")
                }
            }
            None => "rete".to_owned(),
        }
    }

    fn open_ask_window(&self, capture: bool) {
        if let Ok(exe) = std::env::current_exe() {
            let mut command = Command::new(exe);
            command.arg("--ask-window");
            if capture {
                // La finestra si apre già con lo scatto allegato.
                command.arg("--capture");
            }
            // Niente finestra di console che lampeggia.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            let _ = command.spawn();
        }
    }

    // ------------------------------------------------------------ disegno
    fn draw_compact(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let palette = self.palette.clone();
        let radius = CornerRadius::same(self.radius);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, palette.panel);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );

        let center_y = rect.center().y;
        let toast = self
            .received_toast
            .as_ref()
            .filter(|toast| Instant::now() < toast.until)
            .map(|toast| toast.message.clone());
        match self.art.clone() {
            Some((_, texture)) if self.tab == Tab::Music && toast.is_none() => {
                let cover =
                    Rect::from_center_size(egui::pos2(rect.left() + 26.0, center_y), Vec2::splat(26.0));
                // Rettangolo con la texture dentro: è quello che dà gli angoli
                // arrotondati all'immagine (`painter.image` la lascerebbe quadra).
                painter.add(
                    egui::epaint::RectShape::filled(cover, CornerRadius::same(8), Color32::WHITE)
                        .with_texture(
                            texture.id(),
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        ),
                );
            }
            _ => draw_icon(
                painter,
                egui::pos2(rect.left() + 24.0, center_y),
                15.0,
                if toast.is_some() { "inbox" } else { self.tab.icon() },
                if toast.is_some() { palette.accent } else { palette.muted },
                palette.panel,
            ),
        }
        // Il testo centrale si accorcia da solo: batteria, ora e microfono
        // restano leggibili.
        let font = FontId::proportional(13.0);
        let listening = self.listening_enabled();
        let room = rect.right() - if listening { 124.0 } else { 74.0 } - 8.0
            - (rect.left() + 42.0);
        let text = toast.unwrap_or_else(|| self.compact_line());
        let line = fit_text(painter, &text, &font, room);
        painter.text(
            egui::pos2(rect.left() + 42.0, center_y),
            Align2::LEFT_CENTER,
            line,
            font,
            if self.received_toast.is_some() {
                palette.accent
            } else {
                palette.text
            },
        );
        // Clic sull'avviso nella pillola: apre «Ricevuti».
        if self.received_toast.is_some() {
            let clicked = ui
                .interact(
                    rect,
                    ui.scope_id().with("received-toast-pill"),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            if clicked {
                self.tab = Tab::Received;
                self.received_toast = None;
                self.received_unread.clear();
                self.set_target(true);
            }
        }
        painter.text(
            egui::pos2(rect.right() - 74.0, center_y),
            Align2::RIGHT_CENTER,
            self.battery_text(),
            FontId::proportional(11.5),
            palette.muted,
        );
        // Segno discreto che il microfono è in ascolto.
        if listening {
            draw_mic(
                painter,
                egui::pos2(rect.right() - 114.0, center_y),
                11.0,
                palette.muted,
            );
        }
        painter.text(
            egui::pos2(rect.right() - 16.0, center_y),
            Align2::RIGHT_CENTER,
            &self.snapshot.time,
            FontId::proportional(13.0),
            palette.text,
        );
    }

    fn draw_open(&mut self, ui: &mut egui::Ui, rect: Rect, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let radius = CornerRadius::same(self.radius);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, palette.panel);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );

        // Intestazione: scheda corrente a sinistra, ora e batteria a destra.
        let header = Rect::from_min_size(rect.min + Vec2::new(18.0, 12.0), Vec2::new(rect.width() - 36.0, 24.0));
        draw_icon(
            painter,
            egui::pos2(header.left() + 8.0, header.center().y),
            15.0,
            self.tab.icon(),
            palette.text,
            palette.panel,
        );
        painter.text(
            egui::pos2(header.left() + 26.0, header.center().y),
            Align2::LEFT_CENTER,
            self.tab.label(),
            FontId::proportional(13.5),
            palette.text,
        );
        if self.listening_enabled() {
            draw_mic(
                painter,
                egui::pos2(header.left() + 136.0, header.center().y),
                12.0,
                palette.muted,
            );
        }
        painter.text(
            egui::pos2(header.right(), header.center().y),
            Align2::RIGHT_CENTER,
            format!("{}  ·  {}", self.snapshot.time, self.battery_text()),
            FontId::proportional(11.5),
            palette.muted,
        );

        // Rail delle schede.
        let rail = Rect::from_min_size(
            egui::pos2(rect.left() + 14.0, rect.top() + 46.0),
            Vec2::new(rect.width() - 28.0, 34.0),
        );
        let count = self.tabs.len().max(1) as f32;
        let gap = 6.0;
        // L'ingranaggio delle impostazioni sta in fondo al rail, sempre uguale.
        let gear = 34.0;
        let chip_width = (rail.width() - gear - gap - gap * (count - 1.0)) / count;
        let news_update = self.has_news_update();
        let received_unread = !self.received_unread.is_empty();
        // Con molte schede il rail si stringe: icona e testo più piccoli.
        let tight = count > 6.0;
        let icon_at = if tight { 10.0 } else { 14.0 };
        let icon_size = if tight { 10.0 } else { 12.0 };
        let text_at = if tight { 20.0 } else { 26.0 };
        let label_size = if tight { 10.0 } else { 11.5 };
        for (index, tab) in self.tabs.clone().iter().enumerate() {
            let chip = Rect::from_min_size(
                egui::pos2(rail.left() + index as f32 * (chip_width + gap), rail.top()),
                Vec2::new(chip_width, rail.height()),
            );
            let response = ui.interact(
                chip,
                ui.scope_id().with(("tab", tab.key())),
                egui::Sense::click(),
            );
            let selected = *tab == self.tab;
            // Il passaggio del mouse si accende in un decimo di secondo.
            let hover = ui.ctx().animate_bool_with_time(
                ui.scope_id().with(("tab-hover", tab.key())),
                response.hovered() && !selected,
                0.12,
            );
            let background = if selected {
                palette.accent
            } else {
                prune(palette.soft, palette.hover(), hover)
            };
            let foreground = if selected { palette.on_accent } else { palette.muted };
            painter.rect_filled(chip, CornerRadius::same(10), background);
            draw_icon(
                painter,
                egui::pos2(chip.left() + icon_at, chip.center().y),
                icon_size,
                tab.icon(),
                foreground,
                background,
            );
            painter.text(
                egui::pos2(chip.left() + text_at, chip.center().y),
                Align2::LEFT_CENTER,
                tab.label(),
                FontId::proportional(label_size),
                foreground,
            );
            // Pallino sulle schede con qualcosa di nuovo da vedere.
            if (*tab == Tab::News && news_update) || (*tab == Tab::Received && received_unread) {
                painter.circle_filled(
                    egui::pos2(chip.right() - 9.0, chip.top() + 9.0),
                    3.0,
                    if selected {
                        palette.on_accent
                    } else {
                        palette.accent
                    },
                );
            }
            if response.clicked() {
                self.tab = *tab;
            }
        }

        let gear_rect = Rect::from_min_size(
            egui::pos2(rail.right() - gear, rail.top()),
            Vec2::new(gear, rail.height()),
        );
        let gear_response = ui.interact(
            gear_rect,
            ui.scope_id().with(("tab", "settings")),
            egui::Sense::click(),
        );
        let selected = self.tab == Tab::Settings;
        let hover = ui.ctx().animate_bool_with_time(
            ui.scope_id().with(("tab-hover", "settings")),
            gear_response.hovered() && !selected,
            0.12,
        );
        let background = if selected {
            palette.accent
        } else {
            prune(palette.soft, palette.hover(), hover)
        };
        let foreground = if selected {
            palette.on_accent
        } else {
            palette.muted
        };
        painter.rect_filled(gear_rect, CornerRadius::same(10), background);
        draw_icon(
            painter,
            gear_rect.center(),
            14.0,
            "gear",
            foreground,
            background,
        );
        if gear_response.clicked() {
            self.tab = Tab::Settings;
        }

        // Contenuto della scheda scelta.
        let body = Rect::from_min_max(
            egui::pos2(rect.left() + 18.0, rail.bottom() + 12.0),
            egui::pos2(rect.right() - 18.0, rect.bottom() - 14.0),
        );
        let mut area = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        match self.tab {
            Tab::Music => self.page_music(&mut area),
            Tab::Weather => self.page_weather(&mut area),
            Tab::System => self.page_system(&mut area),
            Tab::Clock => self.page_clock(&mut area),
            Tab::Clipboard => self.page_clipboard(&mut area),
            Tab::Nokk => self.page_nokk(&mut area, ctx),
            Tab::News => self.page_news(&mut area, ctx),
            Tab::Calendar => self.page_calendar(&mut area, ctx),
            Tab::Tasks => self.page_tasks(&mut area, ctx),
            Tab::Received => self.page_received(&mut area),
            Tab::Settings => self.page_settings(&mut area, ctx),
        }

        // Avviso a comparsa sopra il pannello: un clic apre «Ricevuti».
        if let Some(toast) = self.received_toast.clone() {
            let width = (rect.width() - 36.0).clamp(180.0, 420.0);
            let pos = egui::pos2(rect.left() + 18.0, rect.bottom() - 54.0);
            let clicked = egui::Area::new(egui::Id::new("nokk-received-toast"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    let (toast_rect, response) =
                        ui.allocate_exact_size(Vec2::new(width, 40.0), egui::Sense::click());
                    let painter = ui.painter();
                    painter.rect_filled(toast_rect, CornerRadius::same(12), palette.accent);
                    let line = fit_text(
                        painter,
                        &toast.message,
                        &FontId::proportional(11.5),
                        width - 24.0,
                    );
                    painter.text(
                        egui::pos2(toast_rect.left() + 12.0, toast_rect.top() + 12.0),
                        Align2::LEFT_CENTER,
                        line,
                        FontId::proportional(11.5),
                        palette.on_accent,
                    );
                    painter.text(
                        egui::pos2(toast_rect.left() + 12.0, toast_rect.top() + 28.0),
                        Align2::LEFT_CENTER,
                        "Clic per aprire Ricevuti",
                        FontId::proportional(9.0),
                        palette.on_accent,
                    );
                    response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                })
                .inner;
            if clicked {
                self.tab = Tab::Received;
                self.received_toast = None;
                self.received_unread.clear();
                self.set_target(true);
                ctx.request_repaint();
            }
        }
        // Avviso evento imminente.
        if let Some(toast) = self.event_toast.clone() {
            let width = (rect.width() - 36.0).clamp(180.0, 420.0);
            let pos = egui::pos2(rect.left() + 18.0, rect.bottom() - 54.0);
            let clicked = egui::Area::new(egui::Id::new("nokk-event-toast"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    let (toast_rect, response) =
                        ui.allocate_exact_size(Vec2::new(width, 40.0), egui::Sense::click());
                    let painter = ui.painter();
                    painter.rect_filled(toast_rect, CornerRadius::same(12), palette.accent);
                    let line = fit_text(
                        painter,
                        &toast.message,
                        &FontId::proportional(11.5),
                        width - 24.0,
                    );
                    painter.text(
                        egui::pos2(toast_rect.left() + 12.0, toast_rect.center().y),
                        Align2::LEFT_CENTER,
                        line,
                        FontId::proportional(11.5),
                        palette.on_accent,
                    );
                    response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                })
                .inner;
            if clicked {
                self.tab = Tab::Calendar;
                self.event_toast = None;
                self.set_target(true);
                ctx.request_repaint();
            }
        }
    }

    fn page_music(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let music = self.snapshot.music.clone();
        let cover = self.art.clone();
        ui.horizontal(|ui| {
            // Copertina del brano; finché non arriva, il riquadro con la nota.
            match cover.clone() {
                Some((_, texture)) => {
                    ui.add(
                        egui::Image::new(egui::load::SizedTexture::new(
                            texture.id(),
                            Vec2::new(72.0, 72.0),
                        ))
                        .corner_radius(CornerRadius::same(14)),
                    );
                }
                None => {
                    let (art, _) = ui.allocate_exact_size(Vec2::new(72.0, 72.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(art, CornerRadius::same(14), palette.soft);
                    draw_icon(
                        ui.painter(),
                        art.center(),
                        26.0,
                        "note",
                        if music.active { palette.text } else { palette.muted },
                        palette.soft,
                    );
                }
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if music.title.is_empty() {
                        "Nessuna traccia".to_owned()
                    } else {
                        music.title.clone()
                    })
                    .size(16.0)
                    .color(palette.text)
                    .strong(),
                );
                ui.label(
                    RichText::new(if music.artist.is_empty() {
                        music.message.clone()
                    } else {
                        music.artist.clone()
                    })
                    .size(12.5)
                    .color(palette.muted),
                );
                if !music.album.is_empty() {
                    ui.label(RichText::new(music.album.clone()).size(11.0).color(palette.muted));
                }
                // Senza copertina il motivo sta qui, invece di restare nascosto
                // in un log che su Windows non si vede.
                if cover.is_none() && !music.art_error.is_empty() {
                    ui.label(RichText::new(music.art_error.clone()).size(9.5).color(palette.muted));
                }
            });
        });
        // Avanzamento della traccia, quando il player lo sa dire.
        if let Some(progress) = music.progress() {
            ui.add_space(14.0);
            // La barra si può cliccare e trascinare: il brano salta al punto
            // scelto invece di restare solo un disegno.
            let (area, response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 10.0),
                egui::Sense::click_and_drag(),
            );
            let width = area.width().max(1.0);
            let fraction_at = |x: f32| ((x - area.left()) / width).clamp(0.0, 1.0);
            if response.dragged() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    self.seek_preview = Some(fraction_at(pointer.x));
                }
            } else if response.drag_stopped() {
                if let Some(fraction) = self.seek_preview.take() {
                    data::music_seek(fraction as f64 * music.duration);
                }
            } else if response.clicked() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    data::music_seek(fraction_at(pointer.x) as f64 * music.duration);
                }
            }
            // Mentre si trascina si vede il punto scelto, non quello del player.
            let shown = self.seek_preview.unwrap_or(progress);
            let bar = Rect::from_center_size(area.center(), Vec2::new(area.width(), 6.0));
            let painter = ui.painter();
            painter.rect_filled(bar, CornerRadius::same(3), palette.soft);
            let filled = Rect::from_min_size(
                bar.min,
                Vec2::new((bar.width() * shown).max(2.0), bar.height()),
            );
            painter.rect_filled(filled, CornerRadius::same(3), palette.text);
            let times = music.time_text();
            if !times.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(times).size(10.5).color(palette.muted));
            }
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if control(ui, "prev", false, &palette) {
                data::music_command("previous");
            }
            if control(ui, if music.playing() { "pause" } else { "play" }, true, &palette) {
                data::music_command("play-pause");
            }
            if control(ui, "next", false, &palette) {
                data::music_command("next");
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(if music.active {
                    if music.playing() { "In riproduzione" } else { "In pausa" }
                } else {
                    data::controls_hint()
                })
                .size(11.0)
                .color(palette.muted),
            );
        });
    }

    fn page_weather(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let weather = self.snapshot.weather.clone();
        if !weather.error.is_empty() {
            ui.label(RichText::new(&weather.error).size(13.0).color(palette.muted));
            return;
        }
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::new(46.0, 46.0), egui::Sense::hover());
            draw_icon(ui.painter(), icon_rect.center(), 34.0, &weather.icon, palette.text, palette.panel);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(weather.temperature_text())
                        .size(30.0)
                        .color(palette.text)
                        .strong(),
                );
                ui.label(RichText::new(&weather.label).size(12.5).color(palette.muted));
            });
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(if weather.city.is_empty() {
                "Città non impostata".to_owned()
            } else {
                weather.city.clone()
            })
            .size(12.0)
            .color(palette.text),
        );
        let range = weather.range_text();
        if !range.is_empty() {
            ui.label(RichText::new(range).size(11.5).color(palette.muted));
        }
        if !weather.updated.is_empty() {
            ui.label(
                RichText::new(format!("aggiornato alle {}", weather.updated))
                    .size(10.5)
                    .color(palette.muted),
            );
        }
    }

    fn page_system(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let system = self.snapshot.system.clone();
        ui.add_space(6.0);
        metric(
            ui,
            "CPU",
            &format!("{:.0}%", system.cpu),
            (system.cpu / 100.0).clamp(0.0, 1.0),
            &palette,
        );
        metric(
            ui,
            "Memoria",
            &system.ram_used_text(),
            system.ram_fraction(),
            &palette,
        );
        metric(
            ui,
            "Disco",
            &format!("{} liberi", system.disk_free_text()),
            system.disk_fraction(),
            &palette,
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Rete  {}", system.network_text()))
                .size(11.5)
                .color(palette.muted),
        );
        ui.label(
            RichText::new(format!("Temperatura  {}", system.temperature_text()))
                .size(11.5)
                .color(palette.muted),
        );
        if !system.updated.is_empty() {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("Letto alle {}", system.updated))
                    .size(9.5)
                    .color(palette.muted),
            );
        }
    }

    fn page_clock(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        ui.label(
            RichText::new(&self.snapshot.time)
                .size(40.0)
                .color(palette.text)
                .strong(),
        );
        ui.label(RichText::new(&self.snapshot.date).size(13.0).color(palette.muted));
        ui.add_space(10.0);
        let level = self.snapshot.battery;
        ui.horizontal(|ui| {
            let (bar, _) = ui.allocate_exact_size(Vec2::new(150.0, 8.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(bar, CornerRadius::same(4), palette.soft);
            if let Some(level) = level {
                let width = bar.width() * (level as f32 / 100.0);
                let filled = Rect::from_min_size(bar.min, Vec2::new(width.max(4.0), bar.height()));
                ui.painter()
                    .rect_filled(filled, CornerRadius::same(4), palette.accent);
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(match level {
                    Some(level) => {
                        if self.snapshot.charging {
                            format!("{level}% · in carica")
                        } else {
                            format!("{level}%")
                        }
                    }
                    None => "rete elettrica".to_owned(),
                })
                .size(11.5)
                .color(palette.muted),
            );
        });
    }

    fn page_clipboard(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        if self.snapshot.clipboard.is_empty() {
            ui.label(
                RichText::new("Gli appunti sono vuoti (serve xclip o wl-paste).")
                    .size(12.5)
                    .color(palette.muted),
            );
            return;
        }
        for entry in self.snapshot.clipboard.iter().take(4) {
            let text: String = entry.chars().take(110).collect();
            egui::Frame::NONE
                .fill(palette.soft)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(&text).size(12.0).color(palette.text));
                    if chip(ui, "→ Task", false, &palette) {
                        let task = crate::tasks::note_to_task(entry);
                        let config = crate::api::ApiConfig::from_value(&self.root);
                        if config.configured() {
                            if let Ok(created) = crate::tasks::create_task(&config, &task) {
                                self.tasks.push(created);
                            } else {
                                self.tasks.push(task);
                            }
                        } else {
                            self.tasks.push(task);
                        }
                        crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    }
                });
        }
    }

    fn page_nokk(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.palette.clone();
        ui.label(
            RichText::new("Chiedi a NOKK")
                .size(16.0)
                .color(palette.text)
                .strong(),
        );
        ui.label(
            RichText::new(
                "Domanda, screenshot allegato e risposta. Il launcher (Ctrl+Alt+Spazio di base) la apre come primo comando.",
            )
            .size(11.5)
            .color(palette.muted),
        );
        ui.add_space(10.0);
        let mut open = false;
        let mut shoot = false;
        ui.horizontal(|ui| {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(164.0, 34.0), egui::Sense::click());
            let hover = ui
                .ctx()
                .animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.12);
            let background = prune(palette.accent, palette.panel, 0.10 * hover);
            ui.painter()
                .rect_filled(rect, CornerRadius::same(10), background);
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Apri la finestra",
                FontId::proportional(12.5),
                palette.on_accent,
            );
            open = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();

            let (shot_rect, shot_response) =
                ui.allocate_exact_size(Vec2::new(160.0, 34.0), egui::Sense::click());
            let hover = ui
                .ctx()
                .animate_bool_with_time(shot_response.id.with("hover"), shot_response.hovered(), 0.12);
            // Un filo più chiaro del pannello, così si vede che è un pulsante.
            let background = prune(palette.soft, palette.text, 0.07 + 0.09 * hover);
            ui.painter()
                .rect_filled(shot_rect, CornerRadius::same(10), background);
            ui.painter().text(
                shot_rect.center(),
                Align2::CENTER_CENTER,
                "Cattura schermo",
                FontId::proportional(12.5),
                palette.text,
            );
            shoot = shot_response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
        });
        if open || shoot {
            self.open_ask_window(shoot);
            self.set_target(false);
            if shoot {
                // Lo scatto non deve contenere la barra: si nasconde per un
                // attimo e torna da sola, così non resta invisibile se la
                // cattura fallisce.
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                let back = ctx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1600));
                    back.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    back.send_viewport_cmd(egui::ViewportCommand::Focus);
                    back.request_repaint();
                });
            }
        }
        ui.add_space(10.0);
        ui.label(
            RichText::new(if self.api_ready {
                "API configurata in dock.json"
            } else {
                "Manca nokk.api_key in dock.json"
            })
            .size(10.5)
            .color(palette.muted),
        );
        ui.label(
            RichText::new(format!("config: {}", self.config_path.display()))
                .size(10.0)
                .color(palette.muted),
        );
    }

    // ------------------------------------------------------- impostazioni

    /// Preset scelto in `theme.preset`.
    fn preset(&self) -> String {
        self.root
            .get("theme")
            .and_then(|theme| theme.get("preset"))
            .and_then(Value::as_str)
            .unwrap_or("nokk")
            .to_owned()
    }

    /// Colore forzato in `theme.accent`, se c'è.
    fn accent_setting(&self) -> Option<String> {
        self.root
            .get("theme")
            .and_then(|theme| theme.get("accent"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_lowercase())
    }

    /// Rilegge i colori e il raggio dopo una modifica del tema.
    fn apply_palette(&mut self, ctx: &egui::Context) {
        self.palette = Palette::from_config(&self.root);
        self.radius = self
            .root
            .get("theme")
            .and_then(|theme| theme.get("radius"))
            .and_then(Value::as_u64)
            .map(|value| value.clamp(8, 34) as u8)
            .unwrap_or(PANEL_RADIUS);
        ctx.all_styles_mut(|style| self.palette.apply_to_style(style));
    }

    /// Scrive `dock.json` com'è adesso nel pannello.
    fn save(&mut self) {
        if write_config(&self.config_path, &self.root) {
            self.saved = Some(Instant::now());
        }
    }

    /// Cambia una chiave di `theme`; `None` la toglie (torna al preset).
    fn set_theme(&mut self, ctx: &egui::Context, key: &str, value: Option<String>) {
        let theme = section(&mut self.root, "theme");
        match value {
            Some(value) => theme[key] = Value::String(value),
            None => {
                if let Value::Object(map) = theme {
                    map.remove(key);
                }
            }
        }
        self.apply_palette(ctx);
        self.save();
    }

    /// Accende o spegne una scheda, riscrivendo `widgets`.
    fn set_widget(&mut self, tab: Tab, on: bool) {
        let mut keys: Vec<String> = tabs_from(&self.root)
            .iter()
            .map(|tab| tab.key().to_owned())
            .collect();
        if on {
            if !keys.iter().any(|key| key == tab.key()) {
                keys.push(tab.key().to_owned());
            }
        } else if keys.len() > 1 {
            keys.retain(|key| key != tab.key());
        }
        self.root["widgets"] = serde_json::json!(keys);
        self.tabs = tabs_from(&self.root);
        // Se si spegne la scheda che si sta guardando si passa alla prima;
        // dalle impostazioni invece si resta lì.
        if self.tab != Tab::Settings && !self.tabs.contains(&self.tab) {
            self.tab = self.tabs[0];
        }
        self.save();
    }

    /// Cursore di una misura: scrive nel file e applica subito.
    fn size_slider(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        section_key: &str,
        key: &str,
        value: f32,
        range: std::ops::RangeInclusive<f32>,
    ) {
        let mut current = value;
        let slider = ui.add(
            egui::Slider::new(&mut current, range)
                .text(label)
                .show_value(true)
                .fixed_decimals(0),
        );
        if slider.changed() {
            section(&mut self.root, section_key)[key] = serde_json::json!(current.round() as u64);
            if section_key == "theme" {
                self.apply_palette(ui.ctx());
            } else {
                self.layout = Layout::from_config(&self.root);
            }
        }
        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
            self.save();
        }
    }

    /// Rilegge `dock.json` da disco e si rimette in ordine: tema, misure,
    /// aggancio e schede, senza chiudere e riaprire il dock.
    fn reload(&mut self, ctx: &egui::Context) {
        let mut root: Value = std::fs::read_to_string(&self.config_path)
            .ok()
            .and_then(|text| {
                serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
            })
            .unwrap_or(Value::Null);
        if !root.is_object() {
            root = serde_json::json!({});
        }
        self.root = root;
        self.mics_loaded = false;
        self.voice_test = None;
        crate::voice::notify_settings_changed();
        self.apply_palette(ctx);
        self.layout = Layout::from_config(&self.root);
        self.tabs = tabs_from(&self.root);
        self.tab = self.tabs[0];
        self.calendar_range = None;
        self.calendar_checked_at = None;
        self.calendar_notice = None;
        self.ics_url = self
            .root
            .get("calendar")
            .and_then(|c| c.get("ics_url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.local_events = crate::calendar::load_local_events(&self.local_events_path);
        self.tasks = crate::tasks::load_local(&self.tasks_path);
        self.board_cards.clear();
        self.board_cards_rx = None;
        self.board_cards_last = None;
        self.board_cards_notice = None;
        self.board_id_input = self.root.get("nokk").and_then(|n| n.get("board_id")).and_then(Value::as_str).unwrap_or("").trim().to_owned();
        self.board_token_input = self.root.get("nokk").and_then(|n| n.get("board_token")).and_then(Value::as_str).unwrap_or("").trim().to_owned();
        self.pomodoro_work_min = self
            .root
            .get("pomodoro")
            .and_then(|p| p.get("work_minutes"))
            .and_then(Value::as_u64)
            .unwrap_or(25) as u32;
        self.pomodoro_break_min = self
            .root
            .get("pomodoro")
            .and_then(|p| p.get("break_minutes"))
            .and_then(Value::as_u64)
            .unwrap_or(5) as u32;
        self.city = WeatherSettings::from_value(&self.root).city.clone();
        self.files_text = crate::tools::FilesConfig::raw_text(&self.root);
        let fallback = crate::fallback::FallbackConfig::from_value(&self.root);
        let api = crate::api::ApiConfig::from_value(&self.root);
        self.api_ready = api.configured();
        self.main_key = api.main_api_key;
        self.fallback_key = fallback.api_key.clone();
        self.fallback_url = fallback.provider_url.clone();
        self.fallback_model = fallback.model.clone();
        self.fallback_test_rx = None;
        self.fallback_test_msg = None;
        let _ = self.weather_tx.send(WeatherSettings::from_value(&self.root));
        self.set_target(false);
        self.settings_open = 0.0;
        crate::native::reload_hotkey();
        self.notice = Some("dock.json ricaricato".to_owned());
    }

    /// Vero se l'ultima release di GitHub è più recente del binario.
    fn has_news_update(&self) -> bool {
        crate::news::update_status(&self.news, crate::news::CURRENT_VERSION).has_update()
    }

    /// Rilegge release e commit da GitHub su un thread; la cache vale 30 minuti
    /// e `force` serve a «Aggiorna».
    fn refresh_news(&mut self, ctx: &egui::Context, force: bool) {
        if self.news_rx.is_some() {
            return;
        }
        if !force && crate::news::cache_is_fresh(self.news_at, crate::news::now_secs()) {
            return;
        }
        let token = crate::news::token_from(&self.root);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::news::fetch(token.as_deref());
            let _ = tx.send(result);
        });
        self.news_rx = Some(rx);
        if self.news.is_empty() && self.news_notice.is_none() {
            self.news_notice = Some("Controllo GitHub…".to_owned());
        }
        ctx.request_repaint();
    }

    /// Scheda «Novità»: stato della versione, release e ultimi commit di main.
    fn page_news(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.refresh_news(ctx, false);
        let palette = self.palette.clone();
        let status = crate::news::update_status(&self.news, crate::news::CURRENT_VERSION);
        let mut refresh = false;
        let mut open: Option<String> = None;
        ui.horizontal(|ui| {
            let color = if status.has_update() {
                palette.accent
            } else {
                palette.text
            };
            ui.label(
                RichText::new(status.message())
                    .size(14.0)
                    .color(color)
                    .strong(),
            );
            if chip(ui, "Aggiorna", false, &palette) {
                refresh = true;
            }
        });
        ui.label(
            RichText::new(format!(
                "Versione attuale: v{} · release e commit di {} da GitHub (cache di 30 minuti).",
                crate::news::clean_version(crate::news::CURRENT_VERSION),
                crate::news::REPO
            ))
            .size(9.5)
            .color(palette.muted),
        );
        if let Some(notice) = &self.news_notice {
            ui.label(RichText::new(notice).size(10.0).color(palette.muted));
        }
        ui.add_space(6.0);
        let rows = crate::news::list_items(&self.news, crate::news::CURRENT_VERSION);
        egui::ScrollArea::vertical()
            .id_salt("dock-news")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in &rows {
                    let card = egui::Frame::NONE
                        .fill(palette.soft)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(&row.category)
                                        .size(9.0)
                                        .color(palette.muted),
                                );
                                ui.label(
                                    RichText::new(crate::small::compact_text(&row.title, 90))
                                        .size(12.0)
                                        .color(palette.text)
                                        .strong(),
                                );
                            });
                            ui.label(
                                RichText::new(crate::small::compact_text(&row.subtitle, 120))
                                    .size(9.5)
                                    .color(palette.muted),
                            );
                        });
                    let response = ui
                        .interact(
                            card.response.rect,
                            card.response.id.with("news-row"),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        match &row.url {
                            Some(url) => open = Some(url.clone()),
                            None => refresh = true,
                        }
                    }
                    ui.add_space(4.0);
                }
            });
        if refresh {
            self.news_notice = Some("Aggiorno da GitHub…".to_owned());
            self.refresh_news(ctx, true);
        }
        if let Some(url) = open {
            let _ = crate::launcher::open_target(&url);
        }
    }

    /// Scheda «Ricevuti»: note, link e file mandati con il bot Telegram.
    fn page_received(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let items = self.received.clone();
        let mut refresh = false;
        let mut mark = false;
        let mut open: Option<crate::received::ReceivedAction> = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Ricevuti · {}", items.len()))
                    .size(14.0)
                    .color(palette.text)
                    .strong(),
            );
            if chip(ui, "Segna come letti", !self.received_unread.is_empty(), &palette) {
                mark = true;
            }
            if chip(ui, "Aggiorna", false, &palette) {
                refresh = true;
            }
        });
        ui.label(
            RichText::new(format!(
                "Da Telegram ({}) · clic per aprire file, link o copiare il testo.",
                self.received_path.display()
            ))
            .size(9.0)
            .color(palette.muted),
        );
        if let Some(notice) = &self.received_notice {
            ui.label(RichText::new(notice).size(10.0).color(palette.muted));
        }
        ui.add_space(6.0);
        if items.is_empty() {
            ui.label(
                RichText::new(
                    "Nessuna cosa ricevuta. Le note, i link e i file mandati al bot Telegram compaiono qui.",
                )
                .size(11.5)
                .color(palette.muted),
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("dock-received")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for item in items.iter().rev() {
                        let card = egui::Frame::NONE
                            .fill(palette.soft)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(item.meta_line())
                                            .size(9.0)
                                            .color(palette.muted),
                                    );
                                });
                                ui.label(
                                    RichText::new(crate::small::compact_text(
                                        &item.headline(),
                                        90,
                                    ))
                                    .size(12.0)
                                    .color(palette.text)
                                    .strong(),
                                );
                                let summary = item.summary(110);
                                if !summary.is_empty() && summary != item.headline() {
                                    ui.label(
                                        RichText::new(crate::small::compact_text(&summary, 110))
                                            .size(9.5)
                                            .color(palette.muted),
                                    );
                                }
                            });
                        let response = ui
                            .interact(
                                card.response.rect,
                                card.response.id.with("received-row"),
                                egui::Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if response.clicked() {
                            open = Some(crate::received::action_for(item, &self.received_path));
                        }
                        ui.add_space(4.0);
                    }
                });
        }
        if refresh {
            self.received = crate::received::load_items(&self.received_path);
            self.received_notice = Some(format!("Letto: {}", self.received_path.display()));
        }
        if mark {
            let saved = crate::received::mark_all_read(&self.received_seen_path, &self.received);
            self.received_unread.clear();
            self.received_toast = None;
            self.received_notice = Some(if saved {
                format!("{} voci segnate come lette.", self.received.len())
            } else {
                "Non riesco a scrivere ricevuti-visti.json.".to_owned()
            });
        }
        if let Some(action) = open {
            self.received_notice = Some(match action {
                crate::received::ReceivedAction::OpenPath(path) => {
                    match crate::launcher::open_target(&path) {
                        Ok(()) => format!("Apro {}", crate::small::compact_text(&path, 60)),
                        Err(error) => error,
                    }
                }
                crate::received::ReceivedAction::OpenUrl(url) => {
                    match crate::launcher::open_target(&url) {
                        Ok(()) => format!("Apro {}", crate::small::compact_text(&url, 60)),
                        Err(error) => error,
                    }
                }
                crate::received::ReceivedAction::CopyText(text) => {
                    if crate::launcher::copy_to_clipboard(&text) {
                        format!("Copiato: {}", crate::small::compact_text(&text, 60))
                    } else {
                        "Non riesco a copiare negli appunti.".to_owned()
                    }
                }
            });
        }
    }

    /// Guarda se il ramo remoto è più avanti del binario: la rete sta su un
    /// thread, l'esito arriva al fotogramma dopo.
    fn check_update(&mut self) {
        if self.update_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.update_rx = Some(rx);
        self.update = Some("Controllo…".to_owned());
        std::thread::spawn(move || {
            let message = match crate::api::http_json(UPDATE_URL, Duration::from_secs(10)) {
                Ok(payload) => {
                    let remote = payload
                        .get(0)
                        .and_then(|commit| commit.get("sha"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if remote.is_empty() {
                        "Risposta senza commit".to_owned()
                    } else if remote.starts_with(COMMIT) {
                        "Già aggiornato".to_owned()
                    } else {
                        format!("Nuova versione: {}", &remote[..remote.len().min(7)])
                    }
                }
                Err(error) => format!("Controllo non riuscito: {error}"),
            };
            let _ = tx.send(message);
        });
    }

    /// Città del meteo: si riscrive in config e il thread riparte da lì.
    fn apply_city(&mut self) {
        let city = self.city.trim().to_owned();
        self.city = city.clone();
        let weather = section(&mut self.root, "weather");
        weather["city"] = Value::String(city);
        // Latitudine e longitudine vecchie non valgono più: si rigenerano.
        weather["latitude"] = Value::Null;
        weather["longitude"] = Value::Null;
        self.save();
        let _ = self.weather_tx.send(WeatherSettings::from_value(&self.root));
    }

    /// Cartelle per la ricerca file: si riscrivono in `files.folders` di dock.json.
    fn apply_files(&mut self) {
        let folders = self.files_text.trim().to_owned();
        crate::tools::FilesConfig::set_text(&mut self.root, &folders);
        self.files_text = crate::tools::FilesConfig::raw_text(&self.root);
        self.save();
        let count = crate::tools::FilesConfig::from_root(&self.root).folders.len();
        self.notice = Some(format!("Cartelle per i file: {count}"));
    }

    fn start_tinyasr_download(&mut self) {
        let progress = std::sync::Arc::new(std::sync::Mutex::new((0u64, 0u64)));
        let progress_clone = progress.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::speech::download_tinyasr(&crate::speech::tinyasr_dir(), &|done, total| {
                if let Ok(mut guard) = progress_clone.lock() {
                    *guard = (done, total);
                }
            });
            let _ = tx.send(result);
        });
        self.tinyasr_download_rx = Some(rx);
        self.tinyasr_download_progress = Some(progress);
    }

    fn poll_tinyasr_download(&mut self) {
        let finished = if let Some(rx) = &self.tinyasr_download_rx {
            match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err("Download interrotto.".to_owned())),
            }
        } else {
            None
        };
        if let Some(result) = finished {
            self.tinyasr_download_rx = None;
            self.tinyasr_download_progress = None;
            match result {
                Ok(()) => self.notice = Some("Modello TinyASR scaricato.".to_owned()),
                Err(message) => self.notice = Some(message),
            }
            crate::voice::notify_settings_changed();
        }
    }

    fn start_phonlet_download(&mut self) {
        let progress = std::sync::Arc::new(std::sync::Mutex::new((0u64, 0u64)));
        let progress_clone = progress.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let dir = crate::phonlet::phonlet_dir();
            let result = crate::phonlet::download_phonlet_engine(&dir, &|done, total| {
                if let Ok(mut guard) = progress_clone.lock() {
                    *guard = (done, total);
                }
            });
            let _ = tx.send(result);
        });
        self.phonlet_download_rx = Some(rx);
        self.phonlet_download_progress = Some(progress);
    }

    fn poll_phonlet_download(&mut self) {
        let finished = if let Some(rx) = &self.phonlet_download_rx {
            match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err("Download interrotto.".to_owned())),
            }
        } else {
            None
        };
        if let Some(result) = finished {
            self.phonlet_download_rx = None;
            self.phonlet_download_progress = None;
            match result {
                Ok(()) => {
                    let dir = crate::phonlet::phonlet_dir();
                    section(&mut self.root, "voice")["phonlet_model_path"] =
                        Value::String(dir.join("phonlet-wake-en-1.pwake").to_string_lossy().to_string());
                    section(&mut self.root, "voice")["phonlet_keywords_path"] =
                        Value::String(dir.join("phonlet-wake-en-1-keywords.json").to_string_lossy().to_string());
                    self.save();
                    self.notice = Some("Motore Phonlet scaricato.".to_owned());
                }
                Err(message) => self.notice = Some(message),
            }
            crate::voice::notify_settings_changed();
        }
    }

    /// Vero se una prova dal vivo sta usando il microfono.
    fn voice_test_running(&self) -> bool {
        self.voice_test
            .as_ref()
            .and_then(|state| state.lock().ok().map(|guard| guard.running))
            .unwrap_or(false)
    }

    /// Avvia la prova dal vivo: registra con microfono e sensibilità scelti,
    /// aggiorna livello ed esito mentre scorre. La wake word resta in pausa.
    fn start_voice_test(&mut self, ctx: &egui::Context, kind: VoiceTestKind) {
        if self.voice_test_running() {
            return;
        }
        let api = crate::api::ApiConfig::from_value(&self.root);
        let voice = crate::voice::VoiceConfig::from_value(&self.root);
        let phrase = crate::voice::wake_phrase_from(&self.root);
        let threshold = crate::voice::wake_level(voice.sensitivity);
        let status = match kind {
            VoiceTestKind::Wake => {
                format!("Ti ascolto… di' «{}»", crate::voice::DISPLAY_WAKE_PHRASE)
            }
            VoiceTestKind::Level => "Parla pure: misuro il livello del microfono…".to_owned(),
        };
        let state = Arc::new(Mutex::new(VoiceTest {
            kind,
            running: true,
            level: 0.0,
            peak: 0.0,
            threshold,
            status,
            ok: None,
        }));
        self.voice_test = Some(state.clone());
        let pause = crate::voice::ListenPause::start();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _pause = pause;
            let state_level = state.clone();
            let repaint_level = repaint.clone();
            let on_level = move |level: f32| {
                if let Ok(mut guard) = state_level.lock() {
                    guard.level = level;
                    if level > guard.peak {
                        guard.peak = level;
                    }
                }
                repaint_level.request_repaint();
            };
            let finish = |status: String, ok: Option<bool>| {
                if let Ok(mut guard) = state.lock() {
                    guard.running = false;
                    guard.level = guard.peak;
                    guard.status = status;
                    guard.ok = ok;
                }
                repaint.request_repaint();
            };
            match kind {
                VoiceTestKind::Level => {
                    match crate::voice::probe_level(&voice.mic, 4.0, &on_level) {
                        Ok((peak, floor)) => {
                            let heard = peak >= 80.0 && (peak >= floor * 2.0 || peak - floor >= 60.0);
                            if !heard {
                                finish(
                                    format!(
                                        "Nessun suono chiaro: il microfono riceve solo rumore di fondo (livello massimo {}, fondo {}). Scegli un altro microfono o avvicinati",
                                        level_percent(peak),
                                        level_percent(floor)
                                    ),
                                    Some(false),
                                );
                            } else if peak < threshold {
                                finish(
                                    format!(
                                        "Il microfono riceve suono (livello massimo {}, fondo {}), ma sotto la soglia della wake word ({}): alza la sensibilità",
                                        level_percent(peak),
                                        level_percent(floor),
                                        level_percent(threshold)
                                    ),
                                    Some(true),
                                );
                            } else {
                                finish(
                                    format!(
                                        "Il microfono riceve suono (livello massimo {}, fondo {})",
                                        level_percent(peak),
                                        level_percent(floor)
                                    ),
                                    Some(true),
                                );
                            }
                        }
                        Err(error) => finish(format!("Controllo non riuscito: {error}"), None),
                    }
                }
                VoiceTestKind::Wake => {
                    match crate::voice::test_wake(&voice.mic, threshold, 8.0, 8.0, &on_level) {
                        Ok((wav, peak)) => {
                            if wav.is_empty() {
                                finish(
                                    format!(
                                        "Non ho sentito la tua voce: livello massimo {}, sotto la soglia {}. Avvicinati al microfono o alza la sensibilità",
                                        level_percent(peak),
                                        level_percent(threshold)
                                    ),
                                    Some(false),
                                );
                            } else {
                                if let Ok(mut guard) = state.lock() {
                                    guard.status = "Ti ho sentito: controllo la frase…".to_owned();
                                }
                                repaint.request_repaint();
                                match crate::voice::transcribe_with_mode(&api, &voice, &wav, false) {
                                    Ok(text) => {
                                        if crate::voice::wake_match(&text, &phrase).is_some() {
                                            finish(
                                                format!(
                                                    "Sentito! La wake word «{}» funziona",
                                                    crate::voice::DISPLAY_WAKE_PHRASE
                                                ),
                                                Some(true),
                                            );
                                        } else if text.trim().is_empty() {
                                            finish(
                                                "Ho sentito la voce, ma non ho riconosciuto la wake word. Riprova"
                                                    .to_owned(),
                                                Some(false),
                                            );
                                        } else {
                                            finish(
                                                format!(
                                                    "Non riconosciuta: ho sentito «{}». Riprova dicendo «{}»",
                                                    text.trim(),
                                                    crate::voice::DISPLAY_WAKE_PHRASE
                                                ),
                                                Some(false),
                                            );
                                        }
                                    }
                                    Err(error) => finish(
                                        format!("Voce sentita, ma la trascrizione non riesce: {error}"),
                                        None,
                                    ),
                                }
                            }
                        }
                        Err(error) => finish(format!("Prova non riuscita: {error}"), None),
                    }
                }
            }
        });
    }

    /// Barra del livello e esito della prova dal vivo per il tipo richiesto.
    fn voice_test_feedback(&self, ui: &mut egui::Ui, palette: &Palette, kind: VoiceTestKind) {
        let Some(state) = &self.voice_test else {
            return;
        };
        let Ok(test) = state.lock() else {
            return;
        };
        if test.kind != kind {
            return;
        }
        voice_meter(ui, palette, test.level, test.threshold);
        let text = if test.running {
            format!(
                "{} · livello {} · massimo {}.",
                test.status,
                level_percent(test.level),
                level_percent(test.peak)
            )
        } else {
            format!(
                "{} · livello massimo {} · soglia {}.",
                test.status,
                level_percent(test.peak),
                level_percent(test.threshold)
            )
        };
        let color = if test.ok == Some(true) && !test.running {
            palette.text
        } else {
            palette.muted
        };
        ui.label(RichText::new(text).size(9.5).color(color));
    }

    /// Scrive i campi di «NOKK di riserva» in `fallback` di dock.json. La
    /// chiave, su Windows, va protetta con DPAPI (`api_key_protected`).
    fn save_fallback(&mut self) {
        let key = self.fallback_key.trim().to_owned();
        let url = self.fallback_url.trim().to_owned();
        let model = self.fallback_model.trim().to_owned();
        let section = section(&mut self.root, "fallback");
        if let Some(map) = section.as_object_mut() {
            if url.is_empty() {
                map.remove("provider_url");
            }
            if model.is_empty() {
                map.remove("model");
            }
        }
        crate::fallback::save_key(section, &key);
        if !url.is_empty() {
            section["provider_url"] = Value::String(url);
        }
        if !model.is_empty() {
            section["model"] = Value::String(model);
        }
        self.save();
    }

    /// Avvia «Prova chiave» su un thread: salva i campi e controlla la chiave.
    fn start_fallback_test(&mut self, ctx: &egui::Context) {
        if self.fallback_test_rx.is_some() {
            return;
        }
        self.save_fallback();
        let config = crate::fallback::FallbackConfig::from_value(&self.root);
        self.fallback_test_msg = Some("Provo la chiave di riserva…".to_owned());
        let (tx, rx) = std::sync::mpsc::channel();
        self.fallback_test_rx = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::fallback::test_key(&config));
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// Mese precedente nella griglia.
    fn calendar_prev_month(&mut self) {
        let (y, m) = self.calendar_month;
        if m == 1 {
            self.calendar_month = (y - 1, 12);
        } else {
            self.calendar_month = (y, m - 1);
        }
        self.calendar_range = None;
        self.calendar_checked_at = None;
    }

    /// Mese successivo nella griglia.
    fn calendar_next_month(&mut self) {
        let (y, m) = self.calendar_month;
        if m == 12 {
            self.calendar_month = (y + 1, 1);
        } else {
            self.calendar_month = (y, m + 1);
        }
        self.calendar_range = None;
        self.calendar_checked_at = None;
    }

    /// Primo e ultimo giorno della griglia a sei righe per il mese mostrato.
    fn calendar_grid_bounds(&self) -> (chrono::NaiveDate, chrono::NaiveDate) {
        use chrono::Datelike;
        let (year, month) = self.calendar_month;
        let first = chrono::NaiveDate::from_ymd_opt(year, month, 1).unwrap();
        let leading = first.weekday().num_days_from_monday() as i64;
        let start = first - chrono::Duration::days(leading);
        let end = start + chrono::Duration::days(41);
        (start, end)
    }

    /// Chiede al server gli eventi del mese mostrato (se configurato).
    fn refresh_calendar(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        // Raccoglie la risposta del thread, se è arrivata.
        let mut got: Option<Result<Vec<crate::calendar::CalendarEvent>, String>> = None;
        let mut drop = false;
        if let Some(rx) = &self.calendar_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.calendar_rx = None;
        }
        if let Some(result) = got {
            self.calendar_rx = None;
            match result {
                Ok(events) => {
                    self.calendar_events = events;
                    self.calendar_notice = None;
                }
                Err(error) => {
                    self.calendar_events = Vec::new();
                    self.calendar_notice = Some(format!(
                        "{error} Calendario in locale."
                    ));
                }
            }
            self.calendar_checked_at = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.calendar_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !config.configured() {
            if self.calendar_notice.is_none() {
                self.calendar_notice = Some(
                    "Calendario in locale: configura il server NOKK in dock.json.".to_owned(),
                );
            }
            return;
        }
        let (from, to) = self.calendar_grid_bounds();
        // Non ripetere la stessa richiesta troppo spesso.
        if !force
            && self.calendar_range == Some((from, to))
            && self
                .calendar_checked_at
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        // In caso di errore recente, attendi prima di riprovare.
        if self.calendar_notice.is_some()
            && self
                .calendar_checked_at
                .map(|at| at.elapsed() < Duration::from_secs(30))
                .unwrap_or(false)
        {
            return;
        }
        self.calendar_range = Some((from, to));
        let (tx, rx) = std::sync::mpsc::channel();
        self.calendar_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::calendar::fetch_events(&config, from, to);
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    /// Tutti gli eventi disponibili (server del mese corrente + locali + ICS).
    fn all_calendar_events(&self) -> Vec<crate::calendar::CalendarEvent> {
        let mut all = self.calendar_events.clone();
        all.extend(self.local_events.clone());
        all.extend(self.ics_events.clone());
        let label = self.board_id_input.clone();
        let board_events = crate::boards::board_cards_to_events(&self.board_cards, &label);
        all.extend(board_events);
        all
    }

    /// Prossimo evento imminente (entro 7 giorni), se c'è.
    fn next_upcoming_event(&self) -> Option<(chrono::NaiveDateTime, crate::calendar::CalendarEvent)> {
        let now = chrono::Local::now().naive_local();
        let horizon = now + chrono::Duration::days(7);
        let mut best: Option<(chrono::NaiveDateTime, crate::calendar::CalendarEvent)> = None;
        for event in self.all_calendar_events() {
            let Some(dt) = event_datetime(&event) else { continue; };
            if dt < now || dt > horizon {
                continue;
            }
            match &best {
                Some((best_dt, _)) if dt < *best_dt => {
                    best = Some((dt, event));
                }
                None => {
                    best = Some((dt, event));
                }
                _ => {}
            }
        }
        best
    }

    /// Scarica (o rilegge la cache di) un calendario ICS pubblico.
    fn refresh_ics(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got: Option<Result<String, String>> = None;
        let mut drop = false;
        if let Some(rx) = &self.ics_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.ics_rx = None;
        }
        if let Some(result) = got {
            self.ics_rx = None;
            match result {
                Ok(text) => {
                    crate::ics::save_cache(&self.ics_path, &text);
                    self.ics_raw = Some(text.clone());
                    let today = chrono::Local::now().date_naive();
                    let end = today + chrono::Duration::days(365);
                    self.ics_events = crate::ics::parse_ics(&text, today, end);
                    self.ics_last_fetch = Some(Instant::now());
                }
                Err(error) => {
                    // Prova la cache locale.
                    if let Some(cached) = crate::ics::load_cache(&self.ics_path) {
                        self.ics_raw = Some(cached.clone());
                        let today = chrono::Local::now().date_naive();
                        let end = today + chrono::Duration::days(365);
                        self.ics_events = crate::ics::parse_ics(&cached, today, end);
                        self.ics_last_fetch = Some(Instant::now());
                    } else {
                        // Avviso discreto solo se c'è un URL configurato.
                        if !self.ics_url.trim().is_empty() {
                            let _ = error;
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
        if self.ics_rx.is_some() {
            return;
        }
        let url = self.ics_url.trim().to_owned();
        if url.is_empty() {
            return;
        }
        if !force
            && self
                .ics_last_fetch
                .map(|at| at.elapsed() < Duration::from_secs(1800))
                .unwrap_or(false)
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.ics_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::ics::fetch_ics(&url);
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn refresh_tasks(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.tasks_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.tasks_rx = None;
        }
        if let Some(result) = got {
            self.tasks_rx = None;
            match result {
                Ok(tasks) => {
                    self.tasks = tasks;
                    self.tasks_notice = None;
                    crate::tasks::save_local(&self.tasks_path, &self.tasks);
                }
                Err(error) => {
                    // offline: tiene le locali e lo dice.
                    self.tasks_notice = Some(format!("{error} Task in locale."));
                }
            }
            self.tasks_last_sync = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.tasks_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !config.configured() {
            return;
        }
        if !force
            && self
                .tasks_last_sync
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        let local = self.tasks.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.tasks_rx = Some(rx);
        std::thread::spawn(move || {
            // Prova sync; se fallisce, restituisce le locali.
            let result = match crate::tasks::sync(&config, &local) {
                Ok(merged) => Ok(merged),
                Err(_) => Err("offline".to_owned()),
            };
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn page_calendar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.refresh_calendar(ctx, false);
        let palette = self.palette.clone();
        let today = chrono::Local::now().date_naive();
        use chrono::Datelike;

        // Intestazione: mese/anno e frecce.
        ui.horizontal(|ui| {
            if chip(ui, "‹", false, &palette) {
                self.calendar_prev_month();
            }
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    month_name(self.calendar_month.1),
                    self.calendar_month.0
                ))
                .size(14.0)
                .color(palette.text)
                .strong(),
            );
            if chip(ui, "›", false, &palette) {
                self.calendar_next_month();
            }
            if chip(ui, "Oggi", false, &palette) {
                self.calendar_month = (today.year(), today.month());
                self.calendar_selected = today;
                self.calendar_range = None;
                self.calendar_checked_at = None;
            }
            if self.calendar_rx.is_some() {
                ui.label(RichText::new("Carico…").size(9.5).color(palette.muted));
            }
        });
        if let Some(notice) = &self.calendar_notice {
            ui.label(RichText::new(notice).size(9.0).color(palette.muted));
        }
        ui.add_space(4.0);

        // Selettore della vista e creazione evento.
        ui.horizontal(|ui| {
            for (mode, label) in [
                (CalendarViewMode::Month, "Mese"),
                (CalendarViewMode::Week, "Settimana"),
                (CalendarViewMode::Day, "Giorno"),
            ] {
                if chip(ui, label, self.calendar_view_mode == mode, &palette) {
                    self.calendar_view_mode = mode;
                }
            }
            if chip(ui, "Nuovo evento", false, &palette) {
                self.event_form_open = true;
                self.event_form_title.clear();
                self.event_form_date = self.calendar_selected.format("%Y-%m-%d").to_string();
                self.event_form_time.clear();
                self.event_form_all_day = false;
                self.event_form_status = None;
            }
        });
        ui.add_space(4.0);

        let all_events = self.all_calendar_events();
        match self.calendar_view_mode {
            CalendarViewMode::Month => {
                let total_width = ui.available_width();
                let left_width = (total_width * 0.40).max(150.0);
                let right_width = (total_width - left_width - 8.0).max(180.0);
                let body_height = ui.available_height().max(120.0);

                use std::collections::HashMap;
                let all_events = self.all_calendar_events();
                let mut by_day: HashMap<chrono::NaiveDate, usize> = HashMap::new();
                for event in &all_events {
                    if let Some(date) = event.date() {
                        *by_day.entry(date).or_insert(0) += 1;
                    }
                }
                let (year, month) = self.calendar_month;
                let first = chrono::NaiveDate::from_ymd_opt(year, month, 1).unwrap();
                let leading = first.weekday().num_days_from_monday() as usize;
                let mut days_in_month = 28u32;
                while chrono::NaiveDate::from_ymd_opt(year, month, days_in_month + 1).is_some() {
                    days_in_month += 1;
                }
                let total_cells = ((leading + days_in_month as usize + 6) / 7) * 7;
                let rows = total_cells / 7;
                let cell = (right_width / 7.0).floor().max(20.0);
                let available_for_grid = (body_height - 32.0).max(60.0);
                let row_height = (available_for_grid / rows as f32).max(24.0);

                ui.horizontal(|ui| {
                    // --- Colonna sinistra: giorno scelto + eventi ---
                    ui.vertical(|ui| {
                        ui.set_width(left_width);
                        let selected = self.calendar_selected;
                        let weekday = weekday_name(selected.weekday()).to_uppercase();
                        ui.label(
                            RichText::new(weekday)
                                .size(12.0)
                                .color(palette.accent)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(selected.day().to_string())
                                .size(46.0)
                                .color(palette.text)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        let day_events: Vec<&crate::calendar::CalendarEvent> = all_events
                            .iter()
                            .filter(|event| event.date() == Some(selected))
                            .collect();
                        if day_events.is_empty() {
                            ui.label(
                                RichText::new("Nessun evento oggi")
                                    .size(10.5)
                                    .color(palette.muted),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("dock-calendar-events")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for event in &day_events {
                                        let frame = egui::Frame::NONE
                                            .fill(palette.soft)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(egui::Margin::symmetric(10, 6))
                                            .show(ui, |ui| {
                                                ui.set_min_width(ui.available_width());
                                                ui.label(
                                                    RichText::new(&event.title)
                                                        .size(11.5)
                                                        .color(palette.text)
                                                        .strong(),
                                                );
                                                let time = time_part(&event.start);
                                                if !time.is_empty() {
                                                    ui.label(
                                                        RichText::new(time)
                                                            .size(9.5)
                                                            .color(palette.muted),
                                                    );
                                                }
                                                if let Some(location) = &event.location {
                                                    ui.label(
                                                        RichText::new(location)
                                                            .size(9.5)
                                                            .color(palette.muted),
                                                    );
                                                }
                                            });
                                        let _ = frame;
                                        ui.add_space(4.0);
                                    }
                                });
                        }
                        // Task del giorno scelto (compatto).
                        ui.add_space(8.0);
                        ui.label(RichText::new("Task").size(10.0).color(palette.muted));
                        let mut tasks_today: Vec<crate::tasks::Task> =
                            crate::tasks::tasks_for_day(&self.tasks, selected);
                        let mut to_toggle: Option<String> = None;
                        let mut to_delete: Option<String> = None;
                        for task in &tasks_today {
                            ui.horizontal(|ui| {
                                let mut done = task.done;
                                if ui.checkbox(&mut done, "").changed() {
                                    to_toggle = Some(task.id.clone());
                                }
                                let title = if task.done {
                                    RichText::new(&task.title).size(10.0).color(palette.muted).strikethrough()
                                } else {
                                    RichText::new(&task.title).size(10.0).color(palette.text)
                                };
                                ui.label(title);
                                if ui.small_button("×").clicked() {
                                    to_delete = Some(task.id.clone());
                                }
                            });
                        }
                        if let Some(id) = to_toggle {
                            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                                t.done = !t.done;
                                t.updated_at = crate::tasks::now_ts();
                                let t = t.clone();
                                let config = crate::api::ApiConfig::from_value(&self.root);
                                if config.configured() {
                                    let _ = crate::tasks::update_task(&config, &t);
                                }
                                crate::tasks::save_local(&self.tasks_path, &self.tasks);
                            }
                        }
                        if let Some(id) = to_delete {
                            self.tasks.retain(|t| t.id != id);
                            let config = crate::api::ApiConfig::from_value(&self.root);
                            if config.configured() {
                                let _ = crate::tasks::delete_task(&config, &id);
                            }
                            crate::tasks::save_local(&self.tasks_path, &self.tasks);
                        }
                    });
                    ui.add_space(8.0);
                    // --- Colonna destra: mese + griglia ---
                    ui.vertical(|ui| {
                        ui.set_width(right_width);
                        ui.label(
                            RichText::new(month_name(month).to_uppercase())
                                .size(12.0)
                                .color(palette.accent)
                                .strong(),
                        );
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            for name in ["L", "M", "M", "G", "V", "S", "D"] {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(cell, 14.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    name,
                                    FontId::proportional(9.0),
                                    palette.muted,
                                );
                            }
                        });
                        for row in 0..rows {
                            ui.horizontal(|ui| {
                                for col in 0..7 {
                                    let idx = row * 7 + col;
                                    let offset = idx as i64 - leading as i64;
                                    let date = first + chrono::Duration::days(offset);
                                    let in_month =
                                        date.month() == month && date.year() == year;
                                    let is_today = date == chrono::Local::now().date_naive();
                                    let is_selected = date == self.calendar_selected;
                                    let has_event = by_day.contains_key(&date);
                                    let (rect, response) = ui.allocate_exact_size(
                                        Vec2::new(cell, row_height),
                                        egui::Sense::click(),
                                    );
                                    let painter = ui.painter();
                                    let center = egui::pos2(rect.center().x, rect.center().y - 2.0);
                                    if is_today {
                                        painter.circle_filled(
                                            center,
                                            cell.min(row_height) * 0.34,
                                            palette.accent,
                                        );
                                    } else if is_selected {
                                        painter.circle_stroke(
                                            center,
                                            cell.min(row_height) * 0.34,
                                            Stroke::new(1.2, palette.accent),
                                        );
                                    }
                                    let text_color = if is_today {
                                        palette.on_accent
                                    } else if !in_month {
                                        prune(palette.muted, palette.panel, 0.55)
                                    } else {
                                        palette.text
                                    };
                                    painter.text(
                                        center,
                                        Align2::CENTER_CENTER,
                                        date.day().to_string(),
                                        FontId::proportional(11.0),
                                        text_color,
                                    );
                                    if has_event && !is_today {
                                        painter.circle_filled(
                                            egui::pos2(rect.center().x, rect.bottom() - 4.0),
                                            2.0,
                                            palette.accent,
                                        );
                                    }
                                    if response.clicked() {
                                        self.calendar_selected = date;
                                    }
                                    let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                                }
                            });
                        }
                    });
                });
            }

            CalendarViewMode::Week => {
                // Settimana contenente il giorno scelto.
                use chrono::Datelike;
                let selected = self.calendar_selected;
                let start = selected - chrono::Duration::days(selected.weekday().num_days_from_monday() as i64);
                ui.horizontal(|ui| {
                    for i in 0..7i64 {
                        let date = start + chrono::Duration::days(i);
                        let width = (ui.available_width() / 7.0).max(60.0);
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            let header_color = if date == chrono::Local::now().date_naive() {
                                palette.accent
                            } else {
                                palette.muted
                            };
                            ui.label(
                                RichText::new(format!("{} {}", date.day(), month_name(date.month())))
                                    .size(9.5)
                                    .color(header_color)
                                    .strong(),
                            );
                            let day_events: Vec<&crate::calendar::CalendarEvent> = all_events
                                .iter()
                                .filter(|e| e.date() == Some(date))
                                .collect();
                            for event in day_events {
                                let frame = egui::Frame::NONE
                                    .fill(palette.soft)
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(6, 3))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(
                                            RichText::new(&event.title)
                                                .size(9.5)
                                                .color(palette.text),
                                        );
                                        let time = time_part(&event.start);
                                        if !time.is_empty() {
                                            ui.label(RichText::new(time).size(8.5).color(palette.muted));
                                        }
                                    });
                                let _ = frame;
                            }
                            if ui.small_button("+").clicked() {
                                self.calendar_selected = date;
                            }
                        });
                    }
                });
            }
            CalendarViewMode::Day => {
                let selected = self.calendar_selected;
                ui.label(
                    RichText::new(format_date_long(selected))
                        .size(12.0)
                        .color(palette.text)
                        .strong(),
                );
                ui.add_space(4.0);
                let mut day_events: Vec<&crate::calendar::CalendarEvent> = all_events
                    .iter()
                    .filter(|e| e.date() == Some(selected))
                    .collect();
                day_events.sort_by_key(|e| time_part(&e.start));
                egui::ScrollArea::vertical()
                    .id_salt("dock-calendar-day")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if day_events.is_empty() {
                            ui.label(RichText::new("Nessun evento").size(10.5).color(palette.muted));
                        } else {
                            for event in &day_events {
                                let frame = egui::Frame::NONE
                                    .fill(palette.soft)
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(
                                            RichText::new(&event.title)
                                                .size(11.5)
                                                .color(palette.text)
                                                .strong(),
                                        );
                                        let time = time_part(&event.start);
                                        if !time.is_empty() {
                                            ui.label(RichText::new(time).size(9.5).color(palette.muted));
                                        }
                                        if let Some(location) = &event.location {
                                            ui.label(RichText::new(location).size(9.5).color(palette.muted));
                                        }
                                    });
                                let _ = frame;
                                ui.add_space(4.0);
                            }
                        }
                    });
            }
        }

        // Form di creazione evento.
        if self.event_form_open {
            ui.add_space(6.0);
            let frame = egui::Frame::NONE
                .fill(palette.soft)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new("Nuovo evento").size(12.0).color(palette.text).strong());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Titolo").size(9.5).color(palette.muted));
                        ui.text_edit_singleline(&mut self.event_form_title);
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Data").size(9.5).color(palette.muted));
                        ui.text_edit_singleline(&mut self.event_form_date);
                        ui.label(RichText::new("Ora").size(9.5).color(palette.muted));
                        ui.text_edit_singleline(&mut self.event_form_time);
                    });
                    ui.horizontal(|ui| {
                        if chip(ui, if self.event_form_all_day { "Tutto il giorno: sì" } else { "Tutto il giorno: no" }, self.event_form_all_day, &palette) {
                            self.event_form_all_day = !self.event_form_all_day;
                        }
                        if chip(ui, "Salva", false, &palette) {
                            self.save_event_form(ctx);
                        }
                        if chip(ui, "Annulla", false, &palette) {
                            self.event_form_open = false;
                            self.event_form_status = None;
                        }
                    });
                    if let Some(status) = &self.event_form_status {
                        ui.label(RichText::new(status).size(9.0).color(palette.muted));
                    }
                });
            let _ = frame;
        }
    }

    fn refresh_board_cards(&mut self, ctx: &egui::Context, force: bool) {
        use std::sync::mpsc::TryRecvError;
        let mut got = None;
        let mut drop = false;
        if let Some(rx) = &self.board_cards_rx {
            match rx.try_recv() {
                Ok(result) => got = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => drop = true,
            }
        }
        if drop {
            self.board_cards_rx = None;
        }
        if let Some(result) = got {
            self.board_cards_rx = None;
            match result {
                Ok(cards) => {
                    self.board_cards = cards;
                    self.board_cards_notice = None;
                }
                Err(error) => {
                    self.board_cards_notice = Some(format!("{error} Bacheche non collegate."));
                }
            }
            self.board_cards_last = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.board_cards_rx.is_some() {
            return;
        }
        let config = crate::api::ApiConfig::from_value(&self.root);
        if !crate::boards::board_configured(&config) {
            self.board_cards_notice = Some("Bacheche non collegate.".to_owned());
            return;
        }
        if !force
            && self
                .board_cards_last
                .map(|at| at.elapsed() < Duration::from_secs(300))
                .unwrap_or(false)
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.board_cards_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::boards::fetch_cards(&config);
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    fn page_tasks(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.refresh_board_cards(ctx, false);
        let palette = self.palette.clone();
        ui.label(RichText::new("Task manager").size(14.0).color(palette.text).strong());
        ui.add_space(6.0);
        // Lista di tutte le task.
        let mut to_toggle: Option<String> = None;
        let mut to_delete: Option<String> = None;
        let mut to_pomodoro: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("dock-tasks")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.tasks.is_empty() {
                    ui.label(RichText::new("Nessuna task.").size(10.5).color(palette.muted));
                } else {
                    for task in &self.tasks {
                        ui.horizontal(|ui| {
                            let mut done = task.done;
                            if ui.checkbox(&mut done, "").changed() {
                                to_toggle = Some(task.id.clone());
                            }
                            let color = match task.priority {
                                2 => palette.accent,
                                0 => palette.muted,
                                _ => palette.text,
                            };
                            let title = if task.done {
                                RichText::new(&task.title).size(11.0).color(palette.muted).strikethrough()
                            } else {
                                RichText::new(&task.title).size(11.0).color(color)
                            };
                            ui.label(title);
                            if let Some(due) = &task.due {
                                ui.label(RichText::new(due).size(9.0).color(palette.muted));
                            }
                            if ui.small_button("⏱").clicked() {
                                to_pomodoro = Some(task.id.clone());
                            }
                            if ui.small_button("×").clicked() {
                                to_delete = Some(task.id.clone());
                            }
                            if ui.small_button("✎").clicked() {
                                self.editing_task = Some(task.id.clone());
                                self.edit_task_title = task.title.clone();
                                self.edit_task_due = task.due.clone().unwrap_or_default();
                                self.edit_task_priority = task.priority as u8;
                            }
                        });
                    }
                }
            });
        // Modifica task selezionata.
        if let Some(id) = self.editing_task.clone() {
            ui.add_space(6.0);
            ui.label(RichText::new("Modifica task").size(11.0).color(palette.text).strong());
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.edit_task_title);
                ui.text_edit_singleline(&mut self.edit_task_due);
            });
            ui.horizontal(|ui| {
                for (prio, label) in [(0u8, "Bassa"), (1, "Normale"), (2, "Alta")] {
                    if chip(ui, label, self.edit_task_priority == prio, &palette) {
                        self.edit_task_priority = prio;
                    }
                }
                if chip(ui, "Salva", false, &palette) {
                    if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                        t.title = if self.edit_task_title.trim().is_empty() {
                            t.title.clone()
                        } else {
                            self.edit_task_title.trim().to_owned()
                        };
                        t.due = if self.edit_task_due.trim().is_empty() {
                            None
                        } else {
                            Some(self.edit_task_due.trim().to_owned())
                        };
                        t.priority = self.edit_task_priority as u8;
                        t.updated_at = crate::tasks::now_ts();
                        let t = t.clone();
                        let config = crate::api::ApiConfig::from_value(&self.root);
                        if config.configured() {
                            let _ = crate::tasks::update_task(&config, &t);
                        }
                        crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    }
                    self.editing_task = None;
                }
                if chip(ui, "Annulla", false, &palette) {
                    self.editing_task = None;
                }
            });
        }
        // Applica azioni.
        if let Some(id) = to_toggle {
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.done = !t.done;
                t.updated_at = crate::tasks::now_ts();
                let t = t.clone();
                let config = crate::api::ApiConfig::from_value(&self.root);
                if config.configured() {
                    let _ = crate::tasks::update_task(&config, &t);
                }
                crate::tasks::save_local(&self.tasks_path, &self.tasks);
            }
        }
        if let Some(id) = to_delete {
            self.tasks.retain(|t| t.id != id);
            let config = crate::api::ApiConfig::from_value(&self.root);
            if config.configured() {
                let _ = crate::tasks::delete_task(&config, &id);
            }
            crate::tasks::save_local(&self.tasks_path, &self.tasks);
        }
        if let Some(id) = to_pomodoro {
            self.pomodoro_task = Some(id);
            self.pomodoro_phase = PomodoroPhase::Work;
            self.pomodoro_running = true;
            self.pomodoro_deadline =
                Some(Instant::now() + Duration::from_secs(self.pomodoro_work_min as u64 * 60));
        }
        ui.add_space(8.0);
        // Aggiunta nuova task.
        ui.horizontal(|ui| {
            let field = ui.add_sized(
                [ui.available_width().min(200.0), 22.0],
                egui::TextEdit::singleline(&mut self.new_task_title).hint_text("Nuova task"),
            );
            let time_field = ui.add_sized(
                [80.0, 22.0],
                egui::TextEdit::singleline(&mut self.new_task_time).hint_text("scadenza"),
            );
            let enter = (field.lost_focus() || time_field.lost_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if chip(ui, "Aggiungi", false, &palette) || enter {
                if !self.new_task_title.trim().is_empty() {
                    let due = if self.new_task_time.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_task_time.trim().to_owned())
                    };
                    let task = crate::tasks::Task {
                        id: format!("local:{}", crate::tasks::now_ts()),
                        title: self.new_task_title.trim().to_owned(),
                        done: false,
                        due,
                        priority: 1,
                        updated_at: crate::tasks::now_ts(),
                        deleted: false,
                    };
                    let config = crate::api::ApiConfig::from_value(&self.root);
                    if config.configured() {
                        if let Ok(created) = crate::tasks::create_task(&config, &task) {
                            self.tasks.push(created);
                        } else {
                            self.tasks.push(task);
                        }
                    } else {
                        self.tasks.push(task);
                    }
                    crate::tasks::save_local(&self.tasks_path, &self.tasks);
                    self.new_task_title.clear();
                    self.new_task_time.clear();
                }
            }
        });
        if let Some(notice) = &self.tasks_notice {
            ui.label(RichText::new(notice).size(9.0).color(palette.muted));
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Bacheche").size(12.0).color(palette.text).strong());
        if let Some(notice) = &self.board_cards_notice {
            ui.label(RichText::new(notice).size(9.0).color(palette.muted));
        }
        if self.board_cards.is_empty() && self.board_cards_notice.is_none() {
            ui.label(RichText::new("Nessuna card.").size(10.5).color(palette.muted));
        }
        let mut to_toggle: Option<String> = None;
        let groups = crate::boards::group_cards_by_list(&self.board_cards);
        for (list_name, cards) in groups {
            ui.label(RichText::new(list_name).size(10.5).color(palette.muted).strong());
            for card in &cards {
                ui.horizontal(|ui| {
                    let mut done = card.done;
                    if ui.checkbox(&mut done, "").changed() {
                        to_toggle = Some(card.id.clone());
                    }
                    let title = if card.done {
                        RichText::new(&card.title).size(11.0).color(palette.muted).strikethrough()
                    } else {
                        RichText::new(&card.title).size(11.0).color(palette.text)
                    };
                    ui.label(title);
                    if let Some(label) = &card.label {
                        ui.label(RichText::new(label).size(9.0).color(palette.muted));
                    }
                    if let Some(due) = &card.due {
                        ui.label(RichText::new(due).size(9.0).color(palette.muted));
                    }
                    if let Some(assignee) = &card.assignee {
                        ui.label(RichText::new(assignee).size(9.0).color(palette.muted));
                    }
                    if !card.checklist.is_empty() {
                        let done = card.checklist.iter().filter(|i| i.done).count();
                        ui.label(RichText::new(format!("{}/{}", done, card.checklist.len())).size(9.0).color(palette.muted));
                    }
                    if ui.small_button("…").clicked() {
                        self.board_cards_notice = Some(card.description.clone());
                    }
                });
            }
        }
        if let Some(id) = to_toggle {
            if let Some(card) = self.board_cards.iter_mut().find(|c| c.id == id) {
                card.done = !card.done;
                let done = card.done;
                let id = card.id.clone();
                if done {
                    let config = crate::api::ApiConfig::from_value(&self.root);
                    std::thread::spawn(move || {
                        let _ = crate::boards::close_card(&config, &id);
                    });
                }
            }
        }
    }

    fn save_event_form(&mut self, _ctx: &egui::Context) {
        let title = if self.event_form_title.trim().is_empty() {
            "Nuovo evento".to_owned()
        } else {
            self.event_form_title.trim().to_owned()
        };
        let date_str = self.event_form_date.trim().to_owned();
        let Ok(date) = chrono::NaiveDate::parse_from_str(&date_str, "%Y-%m-%d") else {
            self.event_form_status = Some("Data non valida (YYYY-MM-DD).".to_owned());
            return;
        };
        let (start, all_day) = if self.event_form_all_day {
            (date.format("%Y-%m-%d").to_string(), true)
        } else {
            let time = self.event_form_time.trim();
            if time.is_empty() {
                (date.format("%Y-%m-%d").to_string(), true)
            } else {
                (format!("{}T{}", date_str, time), false)
            }
        };
        let event = crate::calendar::CalendarEvent {
            id: format!("local:{}", chrono::Local::now().timestamp()),
            title: title.clone(),
            start,
            end: None,
            location: None,
            all_day,
        };
        let config = crate::api::ApiConfig::from_value(&self.root);
        match crate::calendar::create_event(&config, &event) {
            Ok(message) => {
                self.calendar_events.push(event.clone());
                self.event_form_status = Some(message);
            }
            Err(error) => {
                self.local_events.push(event.clone());
                crate::calendar::save_local_events(&self.local_events_path, &self.local_events);
                self.event_form_status = Some(format!("{error} Evento salvato in locale."));
            }
        }
        // Se il server ha accettato, salva comunque una copia locale per coerenza offline.
        // (Evita duplicati: salva solo se non già presente.)
        if !self.local_events.iter().any(|e| e.id == event.id) {
            // solo in caso di errore già salvato sopra; qui non duplicare
        }
        use chrono::Datelike;
        self.calendar_selected = date;
        self.calendar_month = (date.year() as i32, date.month());
        self.calendar_range = None;
        self.calendar_checked_at = None;
        self.event_form_open = false;
    }

    fn page_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.palette.clone();
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
        if let Some(rx) = &self.fallback_test_rx {
            match rx.try_recv() {
                Ok(Ok(message)) | Ok(Err(message)) => {
                    self.fallback_test_msg = Some(message);
                    self.fallback_test_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.fallback_test_msg = Some("Prova interrotta.".to_owned());
                    self.fallback_test_rx = None;
                }
            }
        }
        if let Some(rx) = &self.board_test_rx {
            match rx.try_recv() {
                Ok(Ok(boards)) => {
                    if boards.is_empty() {
                        self.board_test_msg = Some("Connessione riuscita: nessuna bacheca elencata.".to_owned());
                    } else {
                        let names: Vec<String> = boards.iter().map(|b| {
                            if b.name.is_empty() { b.id.clone() } else { format!("{} ({})", b.name, b.id) }
                        }).collect();
                        self.board_test_msg = Some(format!("Connessione riuscita: {}", names.join(", ")));
                    }
                    self.board_test_rx = None;
                }
                Ok(Err(error)) => {
                    self.board_test_msg = Some(format!("Prova non riuscita: {error}"));
                    self.board_test_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.board_test_msg = Some("Prova interrotta.".to_owned());
                    self.board_test_rx = None;
                }
            }
        }
        // Lo stato dell'avvio automatico si legge una volta sola: è un processo
        // PowerShell, non una lettura da ripetere a ogni fotogramma.
        if !self.autostart_checked {
            self.autostart_checked = true;
            self.autostart = crate::native::autostart_enabled();
        }
        if !self.mics_loaded {
            self.mics = crate::voice::microphones();
            self.mics_loaded = true;
        }
        egui::ScrollArea::vertical()
            .id_salt("impostazioni")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Tema").size(10.5).color(palette.muted));
                let preset = self.preset();
                ui.horizontal(|ui| {
                    for (key, label) in THEMES {
                        if chip(ui, label, preset == key, &palette) {
                            self.set_theme(ctx, "preset", Some(key.to_owned()));
                            // L'accento scelto a mano non vale più.
                            if self.accent_setting().is_some() {
                                self.set_theme(ctx, "accent", None);
                            }
                        }
                    }
                });

                ui.label(RichText::new("Accento").size(10.5).color(palette.muted));
                let accent = self.accent_setting();
                ui.horizontal(|ui| {
                    for (value, color, name) in ACCENTS {
                        let active = match value {
                            None => accent.is_none(),
                            Some(hex) => accent.as_deref() == Some(hex),
                        };
                                        if swatch(ui, color, active, &palette)
                            .on_hover_text(name)
                            .clicked()
                        {
                            self.set_theme(ctx, "accent", value.map(str::to_owned));
                        }
                    }
                });

                // Voce: sensibilità della wake word, prova dal vivo e microfono.
                ui.label(RichText::new("Voce").size(10.5).color(palette.muted));
                let voice_cfg = crate::voice::VoiceConfig::from_value(&self.root);
                let test_running = self.voice_test_running();
                self.poll_tinyasr_download();
                self.poll_phonlet_download();

                // Motore del parlato (opzionale): TinyASR on-device, predefinito
                // resta il servizio Python.
                ui.label(RichText::new("Motore del parlato").size(10.0).color(palette.muted));
                let mut speech_choice = voice_cfg.speech_engine.clone();
                egui::ComboBox::from_id_salt("motore-parlato")
                    .selected_text(if speech_choice == "tinyasr" {
                        "TinyASR (Rust)"
                    } else {
                        "Predefinito (servizio Python)"
                    })
                    .show_ui(ui, |ui| {
                        if ui.selectable_value(&mut speech_choice, "default".to_owned(), "Predefinito (servizio Python)").clicked() {}
                        if ui.selectable_value(&mut speech_choice, "tinyasr".to_owned(), "TinyASR (Rust)").clicked() {}
                    });
                if speech_choice != voice_cfg.speech_engine {
                    section(&mut self.root, "voice")["speech_engine"] = Value::String(speech_choice.clone());
                    self.save();
                    crate::voice::notify_settings_changed();
                }
                ui.label(
                    RichText::new("TinyASR è GPL-3.0: attivandolo valgono i termini del progetto (https://github.com/dkaraush/tinyasr).")
                        .size(8.5)
                        .color(palette.muted),
                );
                if speech_choice == "tinyasr" {
                    let dir = crate::speech::tinyasr_dir();
                    let ready = crate::speech::tinyasr_ready(&dir);
                    let status_text = if ready {
                        "Modello TinyASR scaricato e pronto."
                    } else {
                        "Modello TinyASR non scaricato: uso il predefinito."
                    };
                    ui.label(RichText::new(status_text).size(9.0).color(palette.muted));
                    if let Some(progress) = &self.tinyasr_download_progress {
                        if let Ok(guard) = progress.lock() {
                            let (done, total) = *guard;
                            if total > 0 {
                                ui.label(RichText::new(format!("Download: {} / {} MB", done / 1_000_000, total / 1_000_000)).size(9.0).color(palette.muted));
                            } else if done > 0 {
                                ui.label(RichText::new(format!("Download: {} MB", done / 1_000_000)).size(9.0).color(palette.muted));
                            }
                        }
                    }
                    if self.tinyasr_download_rx.is_none() {
                        if chip(ui, "Scarica modello (~35 MB)", false, &palette) {
                            self.start_tinyasr_download();
                        }
                    } else {
                        ui.label(RichText::new("Download in corso…").size(9.0).color(palette.muted));
                    }
                    if !ready && self.tinyasr_download_rx.is_none() {
                        ui.label(RichText::new("Modello mancante o non valido: uso il predefinito.").size(9.0).color(palette.muted));
                    }
                    if let Some(error) = crate::speech::last_tinyasr_error() {
                        ui.label(RichText::new(format!("Errore TinyASR: {error}")).size(9.0).color(palette.muted));
                    }
                    if let Some(info) = crate::speech::last_tinyasr_download_info() {
                        ui.label(RichText::new(format!("Download: {info}")).size(8.5).color(palette.muted));
                    }
                    if let Some(error) = crate::speech::last_tinyasr_download_error() {
                        ui.label(RichText::new(format!("Errore download: {error}")).size(8.5).color(palette.muted));
                    }
                }

                // Motore della wake word (opzionale): Phonlet Wake.
                ui.label(RichText::new("Motore della wake word").size(10.0).color(palette.muted));
                let mut wake_choice = voice_cfg.wake_engine.clone();
                egui::ComboBox::from_id_salt("motore-wake")
                    .selected_text(if wake_choice == "phonlet" {
                        "Phonlet Wake"
                    } else {
                        "Predefinito"
                    })
                    .show_ui(ui, |ui| {
                        if ui.selectable_value(&mut wake_choice, "default".to_owned(), "Predefinito").clicked() {}
                        if ui.selectable_value(&mut wake_choice, "phonlet".to_owned(), "Phonlet Wake").clicked() {}
                    });
                if wake_choice != voice_cfg.wake_engine {
                    section(&mut self.root, "voice")["wake_engine"] = Value::String(wake_choice.clone());
                    self.save();
                    crate::voice::notify_settings_changed();
                }
                if wake_choice == "phonlet" {
                    ui.label(
                        RichText::new("Phonlet Wake: rilevamento wake word per una frase a scelta. Serve kws_engine.dll (Windows), un modello .pwake e un keywords.json generato per la frase.")
                            .size(8.5)
                            .color(palette.muted),
                    );
                    // Frase da riconoscere.
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Frase wake").size(9.0).color(palette.muted));
                        let mut phrase = voice_cfg.phonlet_phrase.clone();
                        let field = ui.add(egui::TextEdit::singleline(&mut phrase).desired_width(160.0));
                        if field.lost_focus() && phrase != voice_cfg.phonlet_phrase {
                            section(&mut self.root, "voice")["phonlet_phrase"] = Value::String(phrase.clone());
                            self.save();
                        }
                    });
                    ui.label(
                        RichText::new("Genera keywords.json per questa frase su https://phonletai.com/generator (o con wake-threshold) e poi selezionalo qui.")
                            .size(8.5)
                            .color(palette.muted),
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Modello Phonlet").size(9.0).color(palette.muted));
                        if chip(ui, "Scegli file", false, &palette) {
                            if let Some(path) = crate::native::pick_file() {
                                section(&mut self.root, "voice")["phonlet_model_path"] = Value::String(path);
                                self.save();
                            }
                        }
                    });
                    let model_path = voice_cfg.phonlet_model_path.clone();
                    if !model_path.is_empty() {
                        ui.label(RichText::new(crate::phonlet::file_name(&model_path)).size(9.0).color(palette.muted));
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("keywords.json").size(9.0).color(palette.muted));
                        if chip(ui, "Scegli file", false, &palette) {
                            if let Some(path) = crate::native::pick_file() {
                                section(&mut self.root, "voice")["phonlet_keywords_path"] = Value::String(path);
                                self.save();
                            }
                        }
                    });
                    let keywords_path = voice_cfg.phonlet_keywords_path.clone();
                    if !keywords_path.is_empty() {
                        ui.label(RichText::new(crate::phonlet::file_name(&keywords_path)).size(9.0).color(palette.muted));
                    }
                    let engine_present = crate::phonlet::phonlet_engine_present(&model_path);
                    let ready = crate::phonlet::phonlet_ready(&model_path, &keywords_path);
                    ui.label(
                        RichText::new(if engine_present {
                            "Motore kws_engine.dll: presente."
                        } else {
                            "Motore kws_engine.dll: mancante."
                        })
                        .size(9.0)
                        .color(palette.muted),
                    );
                    if !ready {
                        ui.label(RichText::new("File mancanti o non validi: uso il predefinito.").size(9.0).color(palette.muted));
                    } else {
                        ui.label(RichText::new("Phonlet Wake pronto.").size(9.0).color(palette.muted));
                    }
                    if let Some(progress) = &self.phonlet_download_progress {
                        if let Ok(guard) = progress.lock() {
                            let (done, total) = *guard;
                            if total > 0 {
                                ui.label(RichText::new(format!("Download: {} / {} MB", done / 1_000_000, total / 1_000_000)).size(9.0).color(palette.muted));
                            }
                        }
                    }
                    if self.phonlet_download_rx.is_none() {
                        if chip(ui, "Scarica motore Phonlet", false, &palette) {
                            self.start_phonlet_download();
                        }
                    } else {
                        ui.label(RichText::new("Download in corso…").size(9.0).color(palette.muted));
                    }
                    ui.label(
                        RichText::new("Se il download non basta: scarica wake-native-0.1.0-windows-x64.zip da GitHub (phonlet-ai/wake), estrai kws_engine.dll accanto al modello o al dock, e scarica il modello .pwake. Nessun account richiesto.")
                            .size(8.5)
                            .color(palette.muted),
                    );
                }

                ui.label(
                    RichText::new(format!(
                        "Frase di attivazione: «{}» (riconosce anche il suono «nock»).",
                        crate::voice::DISPLAY_WAKE_PHRASE
                    ))
                    .size(9.5)
                    .color(palette.muted),
                );
                let mut sensitivity = voice_cfg.sensitivity as f32;
                let slider = ui.add_enabled(
                    !test_running,
                    egui::Slider::new(
                        &mut sensitivity,
                        crate::voice::MIN_SENSITIVITY as f32..=crate::voice::MAX_SENSITIVITY as f32,
                    )
                    .text("Sensibilità wake word")
                    .show_value(true)
                    .fixed_decimals(0),
                );
                if slider.changed() {
                    let value = sensitivity.round().clamp(1.0, 10.0) as u64;
                    section(&mut self.root, "voice")["sensitivity"] = serde_json::json!(value);
                }
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    self.save();
                    crate::voice::notify_settings_changed();
                    self.voice_test = None;
                }
                ui.label(
                    RichText::new(
                        "5 = normale · più alta = sente voci più basse, ma anche più rumore.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                if chip(ui, "Prova wake word", false, &palette) && !test_running {
                    self.start_voice_test(ctx, VoiceTestKind::Wake);
                }
                self.voice_test_feedback(ui, &palette, VoiceTestKind::Wake);

                // Microfono: elenco del PC, salvataggio immediato, ritorno al
                // predefinito se quello scelto non c'è più.
                let mics = self.mics.clone();
                let stored_mic = voice_cfg.mic.trim().to_owned();
                let mic_missing =
                    !stored_mic.is_empty() && !crate::voice::mic_in_list(&mics, &stored_mic);
                let default_selected = stored_mic.is_empty() || mic_missing;
                let selected_text = if default_selected {
                    "Predefinito del sistema".to_owned()
                } else {
                    stored_mic.clone()
                };
                let mut chosen: Option<String> = None;
                let mut refresh = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Microfono").size(10.0).color(palette.muted));
                    ui.add_enabled_ui(!test_running, |ui| {
                        egui::ComboBox::from_id_salt("voce-microfono")
                            .selected_text(selected_text)
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(default_selected, "Predefinito del sistema")
                                    .clicked()
                                    && !stored_mic.is_empty()
                                {
                                    chosen = Some(String::new());
                                }
                                for name in &mics {
                                    let selected = !default_selected
                                        && name.eq_ignore_ascii_case(&stored_mic);
                                    if ui.selectable_label(selected, name).clicked() {
                                        chosen = Some(name.clone());
                                    }
                                }
                            });
                    });
                    if chip(ui, "Aggiorna", false, &palette) {
                        refresh = true;
                    }
                });
                if refresh {
                    self.mics = crate::voice::microphones();
                    self.mics_loaded = true;
                }
                if let Some(pick) = chosen {
                    section(&mut self.root, "voice")["mic"] = Value::String(pick);
                    self.save();
                    crate::voice::notify_settings_changed();
                    self.voice_test = None;
                }
                if mic_missing {
                    ui.label(
                        RichText::new(format!(
                            "«{stored_mic}» non c'è più: uso il predefinito del sistema."
                        ))
                        .size(9.0)
                        .color(palette.muted),
                    );
                }
                if chip(ui, "Controlla livello", false, &palette) && !test_running {
                    self.start_voice_test(ctx, VoiceTestKind::Level);
                }
                self.voice_test_feedback(ui, &palette, VoiceTestKind::Level);
                ui.add_space(2.0);

                // Ascolto: interruttore della wake word (voice.enabled).
                ui.label(RichText::new("Ascolto").size(10.5).color(palette.muted));
                let listening = self.listening_enabled();
                let listening_label = if listening {
                    "Ascolto: acceso"
                } else {
                    "Ascolto: spento"
                };
                if chip(ui, listening_label, listening, &palette) {
                    section(&mut self.root, "voice")["enabled"] =
                        serde_json::json!(!listening);
                    self.save();
                    crate::voice::notify_settings_changed();
                }
                ui.label(
                    RichText::new(
                        "Se spento, «hey nokk» non apre il pannello e il microfono si libera; riaccendendolo riparte subito. Il segno del microfono nella barra indica che l'ascolto è attivo.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );

                // Finestra piccola: la wake word apre il riquadro in basso.
                ui.add_space(2.0);
                ui.label(RichText::new("Finestra piccola").size(10.5).color(palette.muted));
                let mut small = SmallWindowConfig::from_root(&self.root);
                let small_label = if small.enabled {
                    "Finestra piccola: accesa"
                } else {
                    "Finestra piccola: spenta"
                };
                if chip(ui, small_label, small.enabled, &palette) {
                    small.enabled = !small.enabled;
                    small.write_to(&mut self.root);
                    self.save();
                }
                ui.label(
                    RichText::new(
                        "Se accesa, «hey nock» apre la finestra piccola in basso, sopra le altre e senza rubare il clic. La scorciatoia del launcher apre il launcher in stile Raycast.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                ui.label(RichText::new("Posizione").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for position in [SmallPosition::Left, SmallPosition::Center, SmallPosition::Right] {
                        if chip(ui, position.label(), small.position == position, &palette) {
                            small.position = position;
                            small.write_to(&mut self.root);
                            self.save();
                        }
                    }
                });
                ui.label(RichText::new("Dimensione").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for size in [SmallSize::Small, SmallSize::Medium, SmallSize::Large] {
                        if chip(ui, size.label(), small.size == size, &palette) {
                            small.size = size;
                            small.write_to(&mut self.root);
                            self.save();
                        }
                    }
                });
                ui.label(RichText::new("Testo").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for density in [SmallDensity::Compact, SmallDensity::Normal] {
                        if chip(ui, density.label(), small.density == density, &palette) {
                            small.density = density;
                            small.write_to(&mut self.root);
                            self.save();
                        }
                    }
                });
                ui.label(
                    RichText::new("Salvato in small_window di dock.json; la finestra piccola aperta si aggiorna subito.")
                        .size(9.0)
                        .color(palette.muted),
                );

                // Controllo del desktop: vive nella dock, tre modalità in nokk.desktop.
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Controllo del desktop")
                        .size(10.5)
                        .color(palette.muted),
                );
                let desktop = crate::desktop::DesktopMode::from_root(&self.root);
                ui.horizontal(|ui| {
                    for mode in crate::desktop::DesktopMode::ALL {
                        if chip(ui, mode.label(), desktop == mode, &palette) {
                            mode.write_to(&mut self.root);
                            self.save();
                        }
                    }
                });
                ui.label(
                    RichText::new(desktop.description())
                        .size(9.0)
                        .color(palette.muted),
                );
                ui.label(
                    RichText::new(
                        "Funziona nella dock senza server NOKK: puoi chiedere «cattura lo schermo», «leggi lo schermo», «muovi il mouse a 800 400», «clicca a 800 400», «scrivi: ciao», «apri blocco note».",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                ui.horizontal(|ui| {
                    if chip(ui, "Ferma", false, &palette) {
                        crate::desktop::request_stop(&self.config_path);
                        self.notice = Some(
                            "Arresto richiesto: l'azione sul desktop in corso si ferma subito."
                                .to_owned(),
                        );
                    }
                    ui.label(
                        RichText::new("Interrompe subito un'azione in corso.")
                            .size(9.0)
                            .color(palette.muted),
                    );
                });
                let entries = crate::desktop::recent_log(&self.config_path, 8);
                ui.label(
                    RichText::new("Ultime azioni sul desktop")
                        .size(10.0)
                        .color(palette.muted),
                );
                if entries.is_empty() {
                    ui.label(
                        RichText::new("Nessuna azione registrata.")
                            .size(9.0)
                            .color(palette.muted),
                    );
                } else {
                    for entry in entries {
                        let line = format!(
                            "{} · {} · {}",
                            entry.time,
                            if entry.ok { "eseguita" } else { "bloccata" },
                            crate::small::compact_text(&entry.summary, 80)
                        );
                        ui.label(RichText::new(line).size(9.0).color(palette.muted))
                            .on_hover_text(entry.detail);
                    }
                }
                ui.add_space(2.0);

                // Launcher: scorciatoia, misura, animazione e trasparenza.
                ui.label(RichText::new("Launcher").size(10.5).color(palette.muted));
                let launcher_cfg = crate::launcher::LauncherConfig::from_root(&self.root);
                ui.horizontal(|ui| {
                    let label = if self.hotkey_capture {
                        "Premi i tasti… (Esc annulla)"
                    } else {
                        "Rileva scorciatoia"
                    };
                    if chip(ui, label, self.hotkey_capture, &palette) {
                        self.hotkey_capture = !self.hotkey_capture;
                    }
                    ui.label(
                        RichText::new(format!("Scorciatoia: {}", launcher_cfg.hotkey))
                            .size(9.5)
                            .color(palette.muted),
                    );
                });
                if self.hotkey_capture {
                    let pressed = ctx.input(|input| {
                        for event in &input.events {
                            if let egui::Event::Key {
                                key,
                                pressed: true,
                                modifiers,
                                ..
                            } = event
                            {
                                if let Some(combo) =
                                    crate::launcher::hotkey_from_keys(*key, modifiers)
                                {
                                    return Some(combo);
                                }
                            }
                        }
                        None
                    });
                    if let Some(combo) = pressed {
                        if crate::launcher::is_reserved_hotkey(&combo) {
                            self.hotkey_capture = false;
                            self.notice = Some(format!(
                                "Combinazione «{combo}» già in uso dal sistema o da un'altra app: scegline un'altra."
                            ));
                        } else {
                            section(&mut self.root, "launcher")["hotkey"] =
                                Value::String(combo.clone());
                            self.hotkey_capture = false;
                            self.save();
                            crate::native::reload_hotkey();
                            self.notice = Some(format!("Scorciatoia del launcher: {combo}"));
                        }
                    }
                }
                // Stato vero della scorciatoia globale: attiva oppure spenta,
                // con il motivo (già in uso, combinazione non valida, ecc.).
                let hotkey_status = crate::native::hotkey_status();
                ui.horizontal(|ui| {
                    let color = if hotkey_status.is_active() {
                        palette.accent
                    } else {
                        palette.text
                    };
                    ui.label(
                        RichText::new(hotkey_status.message())
                            .size(9.5)
                            .color(color),
                    );
                    if chip(ui, "Prova scorciatoia", false, &palette) {
                        crate::native::reload_hotkey();
                        self.notice = Some(if crate::native::launch_launcher_toggle() {
                            "Prova la scorciatoia: il launcher dovrebbe aprirsi (o chiudersi se è già aperto).".to_owned()
                        } else {
                            "Non riesco ad avviare il launcher.".to_owned()
                        });
                    }
                    if chip(ui, "Riattiva scorciatoia", false, &palette) {
                        crate::native::reactivate_hotkey();
                        self.notice = Some(
                            "Riattivazione della scorciatoia richiesta: controlla lo stato qui sotto."
                                .to_owned(),
                        );
                    }
                });
                self.size_slider(
                    ui,
                    "larghezza finestra",
                    "launcher",
                    "width",
                    launcher_cfg.width,
                    520.0..=980.0,
                );
                ui.horizontal(|ui| {
                    let animate = launcher_cfg.animate;
                    let label = if animate {
                        "Animazione: sì"
                    } else {
                        "Animazione: no"
                    };
                    if chip(ui, label, animate, &palette) {
                        section(&mut self.root, "launcher")["animate"] =
                            serde_json::json!(!animate);
                        self.save();
                    }
                    let transparent = launcher_cfg.transparent;
                    let label = if transparent {
                        "Trasparenza: sì"
                    } else {
                        "Trasparenza: no"
                    };
                    if chip(ui, label, transparent, &palette) {
                        section(&mut self.root, "launcher")["transparent"] =
                            serde_json::json!(!transparent);
                        self.save();
                    }
                });
                ui.label(
                    RichText::new(
                        "Il launcher si apre e si chiude con la scorciatoia: un secondo tocco lo chiude. Frecce su/giù scelgono, Invio esegue, Tab (o Ctrl+Invio) apre le azioni del comando scelto, Esc chiude: prima le azioni, poi il launcher. Clic fuori chiude; si può trascinare.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Cartelle per i file (separate da ;)")
                        .size(10.5)
                        .color(palette.muted),
                );
                ui.horizontal(|ui| {
                    let field = ui.add_sized(
                        [280.0, 24.0],
                        egui::TextEdit::singleline(&mut self.files_text)
                            .hint_text("vuoto = Documenti, Download, Scrivania"),
                    );
                    let enter = field.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if chip(ui, "Applica", false, &palette) || enter {
                        self.apply_files();
                    }
                });
                ui.label(
                    RichText::new(
                        "Il launcher cerca qui i file recenti e per nome («file recenti», «file <nome>»). Le stesse cartelle stanno in dock.json → files.folders.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                // Estensioni del launcher: cartella, elenco, abilita/disabilita,
                // ricarica, rimozione e README.
                ui.add_space(2.0);
                ui.label(RichText::new("Estensioni").size(10.5).color(palette.muted));
                let ext_dir = crate::extensions::extensions_dir(&self.config_path);
                let ext_cfg = crate::extensions::ExtensionsConfig::from_root(&self.root);
                if !self.extensions_loaded {
                    self.extensions = crate::extensions::discover_extensions(&ext_dir, &ext_cfg.disabled);
                    self.extensions_loaded = true;
                }
                ui.horizontal(|ui| {
                    if chip(ui, "Apri cartella", false, &palette) {
                        crate::extensions::ensure_readme(&ext_dir);
                        match crate::extensions::open_path(&ext_dir) {
                            Ok(()) => {
                                self.notice = Some(format!("Estensioni: {}", ext_dir.display()))
                            }
                            Err(error) => self.notice = Some(format!("Estensioni: {error}")),
                        }
                    }
                    if chip(ui, "Ricarica", false, &palette) {
                        let cfg = crate::extensions::ExtensionsConfig::from_root(&self.root);
                        let found = crate::extensions::discover_extensions(&ext_dir, &cfg.disabled);
                        crate::extensions::save_cache(
                            &crate::extensions::cache_path(&self.config_path),
                            &found,
                        );
                        let errors = found.iter().filter(|ext| ext.error.is_some()).count();
                        let total = found.len();
                        self.extensions = found;
                        self.extensions_loaded = true;
                        self.ext_remove_pending = None;
                        self.notice = Some(if errors == 0 {
                            format!("Estensioni ricaricate: {total}")
                        } else {
                            format!("Estensioni ricaricate: {total} ({errors} con errori)")
                        });
                    }
                    if chip(ui, "Apri README", false, &palette) {
                        crate::extensions::ensure_readme(&ext_dir);
                        if let Err(error) =
                            crate::extensions::open_path(&ext_dir.join("README.md"))
                        {
                            self.notice = Some(format!("README: {error}"));
                        }
                    }
                });
                self.size_slider(
                    ui,
                    "timeout estensioni (secondi)",
                    "extensions",
                    "timeout",
                    ext_cfg.timeout as f32,
                    3.0..=120.0,
                );
                ui.label(
                    RichText::new(
                        "Estensioni in una cartella accanto a dock.json (su Windows %APPDATA%\\NOKK\\extensions): manifest extension.json e uno script .ps1, .bat, .cmd, .exe o .py. Una cartella rotta compare come errore nel launcher senza fermarlo; il launcher si aggiorna da solo quando la cartella cambia.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                if self.extensions.is_empty() {
                    ui.label(
                        RichText::new(
                            "Nessuna estensione installata: copia gli esempi da dock-rs/extensions nella cartella e premi Ricarica.",
                        )
                        .size(9.0)
                        .color(palette.muted),
                    );
                }
                let extensions = self.extensions.clone();
                for ext in &extensions {
                    let title = format!("{} · v{}", ext.manifest.title, ext.manifest.version);
                    ui.label(RichText::new(title).size(10.0).color(palette.text).strong());
                    if let Some(error) = &ext.error {
                        ui.label(
                            RichText::new(format!("Errore: {error}"))
                                .size(9.0)
                                .color(palette.accent),
                        );
                    }
                    ui.horizontal(|ui| {
                        let enabled = ext.enabled;
                        let label = if enabled { "Abilitata" } else { "Disabilitata" };
                        if chip(ui, label, enabled, &palette) {
                            crate::extensions::set_disabled(&mut self.root, &ext.id, !enabled);
                            let cfg = crate::extensions::ExtensionsConfig::from_root(&self.root);
                            self.extensions =
                                crate::extensions::discover_extensions(&ext_dir, &cfg.disabled);
                            self.save();
                            self.ext_remove_pending = None;
                        }
                        let readme = ext.dir.join("README.md");
                        if readme.is_file() && chip(ui, "README", false, &palette) {
                            if let Err(error) = crate::extensions::open_path(&readme) {
                                self.notice = Some(format!("README: {error}"));
                            }
                        }
                        let pending = self.ext_remove_pending.as_deref() == Some(ext.id.as_str());
                        let label = if pending {
                            "Conferma rimozione"
                        } else {
                            "Rimuovi"
                        };
                        if chip(ui, label, pending, &palette) {
                            if pending {
                                match std::fs::remove_dir_all(&ext.dir) {
                                    Ok(()) => {
                                        self.notice =
                                            Some(format!("Estensione rimossa: {}", ext.id))
                                    }
                                    Err(error) => {
                                        self.notice = Some(format!(
                                            "Rimozione non riuscita ({error})."
                                        ))
                                    }
                                }
                                self.ext_remove_pending = None;
                                let cfg = crate::extensions::ExtensionsConfig::from_root(&self.root);
                                self.extensions = crate::extensions::discover_extensions(
                                    &ext_dir,
                                    &cfg.disabled,
                                );
                            } else {
                                self.ext_remove_pending = Some(ext.id.clone());
                            }
                        }
                    });
                }
                ui.add_space(2.0);

                // Forma e posizione stanno in alto: sono le prime cose da
                // scegliere, e più in basso finirebbero fuori dal pannello.
                ui.label(RichText::new("Forma").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for (notch, name) in [(false, "Pillola"), (true, "Notch")] {
                        let active = self.layout.notch == notch;
                        if chip(ui, name, active, &palette) {
                            section(&mut self.root, "layout")["notch"] = serde_json::json!(notch);
                            self.layout = Layout::from_config(&self.root);
                            self.save();
                        }
                    }
                });
                // Il notch nasce attaccato al bordo: la distanza vale solo per
                // la pillola, quindi si mostra solo lì.
                if !self.layout.notch {
                    self.size_slider(
                        ui,
                        "spaziatura dallo schermo",
                        "layout",
                        "top_gap",
                        self.layout.top_gap,
                        0.0..=64.0,
                    );
                }

                ui.label(RichText::new("Posizione").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for anchor in [Anchor::Left, Anchor::Center, Anchor::Right] {
                        let active = self.layout.anchor == anchor;
                        if chip(ui, anchor.label(), active, &palette) {
                            section(&mut self.root, "layout")["anchor"] =
                                Value::String(anchor.key().to_owned());
                            self.layout = Layout::from_config(&self.root);
                            self.save();
                        }
                    }
                });

                ui.label(RichText::new("Dimensioni").size(10.5).color(palette.muted));
                self.size_slider(ui, "angoli", "theme", "radius", self.radius as f32, 8.0..=34.0);
                let compact = self.layout.compact;
                self.size_slider(
                    ui,
                    "larghezza pillola",
                    "layout",
                    "compact_width",
                    compact.x,
                    280.0..=620.0,
                );
                self.size_slider(
                    ui,
                    "altezza pillola",
                    "layout",
                    "compact_height",
                    compact.y,
                    34.0..=72.0,
                );
                let expanded = self.layout.expanded;
                self.size_slider(
                    ui,
                    "larghezza pannello",
                    "layout",
                    "panel_width",
                    expanded.x,
                    420.0..=960.0,
                );
                self.size_slider(
                    ui,
                    "altezza pannello",
                    "layout",
                    "panel_height",
                    expanded.y,
                    240.0..=640.0,
                );
                self.size_slider(
                    ui,
                    "margine",
                    "layout",
                    "margin",
                    self.layout.margin,
                    0.0..=24.0,
                );

                ui.label(RichText::new("Schede").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for tab in Tab::WIDGETS {
                        let on = self.tabs.contains(&tab);
                        if chip(ui, tab.label(), on, &palette) {
                            self.set_widget(tab, !on);
                        }
                    }
                });

                ui.label(RichText::new("Comportamento").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    for (auto, name) in [(false, "Sempre visibile"), (true, "Si nasconde")] {
                        let active = self.layout.auto_hide == auto;
                        if chip(ui, name, active, &palette) {
                            section(&mut self.root, "layout")["auto_hide"] =
                                serde_json::json!(auto);
                            self.layout = Layout::from_config(&self.root);
                            self.save();
                        }
                    }
                });
                // Su Windows: con un browser in primo piano la dock si fa piccola.
                if cfg!(windows) {
                    let on = self.layout.browser_hide;
                    let label = if on {
                        "Nascondi con il browser: sì"
                    } else {
                        "Nascondi con il browser: no"
                    };
                    if chip(ui, label, on, &palette) {
                        section(&mut self.root, "layout")["browser_hide"] =
                            serde_json::json!(!on);
                        self.layout = Layout::from_config(&self.root);
                        self.save();
                    }
                }
                if cfg!(windows) {
                    let on = self.autostart == Some(true);
                    let label = if on {
                        "Avvio con Windows: sì"
                    } else {
                        "Avvio con Windows: no"
                    };
                    if chip(ui, label, on, &palette) {
                        match crate::native::set_autostart(!on) {
                            Ok(()) => {
                                self.autostart = crate::native::autostart_enabled();
                                self.notice = Some(
                                    if on {
                                        "Avvio automatico tolto"
                                    } else {
                                        "Avvio automatico attivato"
                                    }
                                    .to_owned(),
                                );
                            }
                            Err(error) => {
                                self.notice = Some(format!("Avvio automatico: {error}"))
                            }
                        }
                    }
                }

                ui.label(RichText::new("Città del meteo").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    let field = ui.add_sized(
                        [150.0, 24.0],
                        egui::TextEdit::singleline(&mut self.city).hint_text("Roma"),
                    );
                    let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if chip(ui, "Applica", false, &palette) || enter {
                        self.apply_city();
                    }
                });

                // Calendario ICS: link pubblico Google/Apple.
                ui.label(RichText::new("Calendario ICS").size(10.5).color(palette.muted));
                ui.label(
                    RichText::new(
                        "Incolla il link pubblico in formato iCal (Google: indirizzo segreto iCal; Apple: condividi calendario). Solo HTTPS, nessun account."
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                let mut ics_url = self.ics_url.clone();
                let field = ui.add_sized(
                    [ui.available_width().min(360.0), 24.0],
                    egui::TextEdit::singleline(&mut ics_url).hint_text("https://…/calendar.ics"),
                );
                let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if chip(ui, "Salva link", false, &palette) || enter {
                    self.ics_url = ics_url.trim().to_owned();
                    section(&mut self.root, "calendar")["ics_url"] =
                        serde_json::json!(self.ics_url.clone());
                    self.save();
                    self.ics_last_fetch = None;
                    self.refresh_ics(ctx, true);
                }
                if !self.ics_url.trim().is_empty() && chip(ui, "Rimuovi link", false, &palette) {
                    self.ics_url.clear();
                    section(&mut self.root, "calendar")["ics_url"] = serde_json::json!("");
                    self.ics_events.clear();
                    self.ics_raw = None;
                    let _ = std::fs::remove_file(&self.ics_path);
                    self.save();
                }
                if self.ics_rx.is_some() {
                    ui.label(RichText::new("Scarico il calendario ICS…").size(9.0).color(palette.muted));
                }

                ui.label(RichText::new("Bacheche di gruppo").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bacheca (board_id)").size(9.5).color(palette.muted));
                    let field = ui.add_sized(
                        [220.0, 22.0],
                        egui::TextEdit::singleline(&mut self.board_id_input),
                    );
                    let _ = field;
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Gettone (board_token)").size(9.5).color(palette.muted));
                    let field = ui.add_sized(
                        [220.0, 22.0],
                        egui::TextEdit::singleline(&mut self.board_token_input),
                    );
                    let _ = field;
                });
                ui.horizontal(|ui| {
                    if chip(ui, "Salva", false, &palette) {
                        section(&mut self.root, "nokk")["board_id"] =
                            serde_json::json!(self.board_id_input.trim());
                        section(&mut self.root, "nokk")["board_token"] =
                            serde_json::json!(self.board_token_input.trim());
                        self.save();
                        self.board_cards.clear();
                        self.board_cards_last = None;
                        self.board_cards_notice = None;
                    }
                    let testing = self.board_test_rx.is_some();
                    if chip(ui, "Prova connessione", false, &palette) && !testing {
                        // Salva prima i campi, così la prova usa i valori nuovi.
                        section(&mut self.root, "nokk")["board_id"] =
                            serde_json::json!(self.board_id_input.trim());
                        section(&mut self.root, "nokk")["board_token"] =
                            serde_json::json!(self.board_token_input.trim());
                        self.save();
                        let config = crate::api::ApiConfig::from_value(&self.root);
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.board_test_rx = Some(rx);
                        std::thread::spawn(move || {
                            let _ = tx.send(crate::boards::fetch_boards(&config));
                        });
                    }
                });
                if let Some(msg) = &self.board_test_msg {
                    ui.label(RichText::new(msg).size(9.0).color(palette.muted));
                }
                ui.label(
                    RichText::new("Il gettone resta in dock.json e non compare nei log.")
                        .size(9.0)
                        .color(palette.muted),
                );

                ui.label(RichText::new("Pomodoro").size(10.5).color(palette.muted));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Lavoro (min)").size(9.5).color(palette.muted));
                    let mut work = self.pomodoro_work_min as i32;
                    if ui.add(egui::Slider::new(&mut work, 5..=60)).changed() {
                        self.pomodoro_work_min = work as u32;
                        section(&mut self.root, "pomodoro")["work_minutes"] =
                            serde_json::json!(self.pomodoro_work_min);
                        self.save();
                    }
                    ui.label(RichText::new("Pausa (min)").size(9.5).color(palette.muted));
                    let mut brk = self.pomodoro_break_min as i32;
                    if ui.add(egui::Slider::new(&mut brk, 1..=30)).changed() {
                        self.pomodoro_break_min = brk as u32;
                        section(&mut self.root, "pomodoro")["break_minutes"] =
                            serde_json::json!(self.pomodoro_break_min);
                        self.save();
                    }
                });

                // Chiave separata per il server principale di Franz.
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Server principale NOKK")
                        .size(10.5)
                        .color(palette.muted),
                );
                ui.label(
                    RichText::new(
                        "Chiave API separata per https://nokk.dpdns.org (creala sul sito in NOKK → Impostazioni → API). La chiave nokk.api_key resta solo per il server locale (base_url). Senza questa chiave il server principale viene saltato.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Chiave API principale")
                            .size(10.0)
                            .color(palette.muted),
                    );
                    let field = api_key_field(ui, &mut self.main_key, "nokk_…");
                    let enter = field.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if chip(ui, "Salva", false, &palette) || enter {
                        let key = self.main_key.trim().to_owned();
                        self.main_key = key.clone();
                        section(&mut self.root, "nokk")["main_api_key"] =
                            serde_json::json!(key);
                        self.api_ready = crate::api::ApiConfig::from_value(&self.root).configured();
                        self.save();
                        self.notice = Some(
                            "Chiave del server principale salvata in dock.json.".to_owned(),
                        );
                    }
                });

                // NOKK di riserva: chiave OpenRouter, provider e modello.
                ui.add_space(2.0);
                ui.label(
                    RichText::new("NOKK di riserva")
                        .size(10.5)
                        .color(palette.muted),
                );
                ui.label(
                    RichText::new(
                        "Se il server NOKK è spento o non risponde in 8 secondi, la finestra «Chiedi a NOKK» risponde con la chiave di riserva. Solo testo: niente screenshot né comandi sul desktop.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Chiave OpenRouter")
                            .size(10.0)
                            .color(palette.muted),
                    );
                    let field = fallback_key_field(ui, &mut self.fallback_key);
                    let enter = field.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if chip(ui, "Salva", false, &palette) || enter {
                        self.save_fallback();
                        self.notice = Some("NOKK di riserva salvato in dock.json.".to_owned());
                    }
                    let testing = self.fallback_test_rx.is_some();
                    if chip(ui, "Prova chiave", false, &palette) && !testing {
                        self.start_fallback_test(ctx);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Indirizzo provider")
                            .size(10.0)
                            .color(palette.muted),
                    );
                    ui.add_sized(
                        [360.0, 24.0],
                        egui::TextEdit::singleline(&mut self.fallback_url)
                            .hint_text(crate::fallback::DEFAULT_PROVIDER_URL),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Modello (solo gratuiti: :free o openrouter/free)")
                            .size(10.0)
                            .color(palette.muted),
                    );
                    ui.add_sized(
                        [240.0, 24.0],
                        egui::TextEdit::singleline(&mut self.fallback_model)
                            .hint_text(crate::fallback::DEFAULT_MODEL),
                    );
                });
                ui.label(
                    RichText::new(
                        "Predefiniti: OpenRouter e openrouter/free. Sono ammessi solo modelli gratuiti (id che finisce con :free o openrouter/free): un modello a pagamento non viene chiamato e mostra un errore. Limiti: 800 token di risposta, 4.000 caratteri in ingresso, 30 richieste all'ora; l'errore 429 di OpenRouter è spiegato in italiano. Su Windows la chiave è protetta con DPAPI in dock.json (api_key_protected), resta nel campo mascherato e non compare nei log né negli errori.",
                    )
                    .size(9.0)
                    .color(palette.muted),
                );
                if let Some(message) = &self.fallback_test_msg {
                    ui.label(
                        RichText::new(message.clone())
                            .size(9.5)
                            .color(palette.muted),
                    );
                }
                ui.add_space(2.0);

                ui.label(RichText::new("Versione").size(10.5).color(palette.muted));
                ui.label(
                    RichText::new(format!("{VERSION} · {COMMIT}"))
                        .size(10.0)
                        .color(palette.muted),
                );
                ui.horizontal(|ui| {
                    if chip(ui, "Controlla aggiornamenti", false, &palette) {
                        self.check_update();
                    }
                    if chip(ui, "Ricarica dock.json", false, &palette) {
                        self.reload(ctx);
                    }
                    if chip(ui, "Esci", false, &palette) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                if let Some(message) = &self.update {
                    ui.label(RichText::new(message.clone()).size(9.5).color(palette.muted));
                }
                if let Some(message) = &self.notice {
                    ui.label(RichText::new(message.clone()).size(9.5).color(palette.muted));
                }

                let status = match self.saved {
                    Some(at) if at.elapsed() < Duration::from_secs(2) => {
                        "Salvato in dock.json".to_owned()
                    }
                    _ => format!("config: {}", self.config_path.display()),
                };
                ui.add_space(2.0);
                ui.label(RichText::new(status).size(9.5).color(palette.muted));
            });
    }

    /// Sfondo animato e, sopra, la pillola e il pannello che si scambiano:
    /// la pillola si spegne mentre il pannello prende il suo posto.
    fn draw(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let palette = self.palette.clone();
        let radius = self.shape_radius();
        let painter = ui.painter();
        paint_shadow(painter, panel, radius);
        painter.rect_filled(panel, radius, palette.panel);
        painter.rect_stroke(
            panel,
            radius,
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );

        let pill = 1.0 - smooth((self.open / 0.45).min(1.0));
        let sheet = smooth(((self.open - 0.35) / 0.65).clamp(0.0, 1.0));
        let center = panel.center().x;
        let top = panel.top();
        // Il contenuto si dispone dentro quello che si vede davvero (il pannello
        // ritagliato sulla finestra), non nella misura teorica: così non esce mai.
        if pill > 0.01 {
            let width = self.layout.compact.x.min(panel.width());
            let rect = Rect::from_min_size(
                egui::pos2(center - width * 0.5, top),
                Vec2::new(width, panel.height()),
            );
            let mut layer = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            layer.set_clip_rect(panel);
            layer.set_opacity(pill);
            self.draw_compact(&mut layer, rect);
        }
        if sheet > 0.01 {
            let width = panel.width();
            let rect = Rect::from_min_size(
                egui::pos2(center - width * 0.5, top),
                Vec2::new(width, panel.height()),
            );
            let mut layer = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            layer.set_clip_rect(panel);
            layer.set_opacity(sheet);
            self.draw_open(&mut layer, rect, ui.ctx());
        }
    }
}

/// Rettangolo del disegno dentro la finestra: il margine resta attorno, il
/// disegno conserva la misura scelta e non esce mai dalla finestra.
fn place_panel(frame: Vec2, layout: &Layout, viewport: Rect) -> Rect {
    let air = layout.air();
    // La finestra è disegno + margine: si toglie il margine e resta
    // esattamente la misura scelta nelle impostazioni.
    let wanted = Vec2::new((frame.x - air.x).max(40.0), (frame.y - air.y).max(20.0));
    // Mai più grande di quello che la finestra offre davvero: se il sistema non
    // le ha ancora dato la misura chiesta, meglio un disegno un filo più piccolo
    // che una barra tagliata dal bordo della finestra.
    let room = Vec2::new(
        (viewport.width() - air.x).max(40.0),
        (viewport.height() - air.y).max(20.0),
    );
    let size = wanted.min(room);
    let top = viewport.top() + (if layout.notch { 0.0 } else { layout.margin });
    let x = match layout.anchor {
        Anchor::Left => viewport.left() + layout.margin,
        Anchor::Right => viewport.right() - layout.margin - size.x,
        Anchor::Center => viewport.center().x - size.x * 0.5,
    };
    Rect::from_min_size(egui::pos2(x, top), size)
}

// ---------------------------------------------------------------- egui app

impl eframe::App for Dock {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for action in crate::native::poll_tray() {
            match action {
                crate::native::TrayAction::Toggle => {
                    let next = !self.target_open;
                    self.set_target(next);
                    ctx.request_repaint();
                }
                crate::native::TrayAction::Ask => self.open_ask_window(false),
                crate::native::TrayAction::ReactivateHotkey => {
                    crate::native::reactivate_hotkey();
                    self.notice = Some(
                        "Riattivazione della scorciatoia richiesta: controlla lo stato in Impostazioni → Launcher."
                            .to_owned(),
                    );
                    ctx.request_repaint();
                }
                crate::native::TrayAction::Quit => {
                    // Chiude anche il launcher, se è aperto, con la stessa
                    // scorciatoia (file «launcher.stop») che usa la scorciatoia.
                    let stop_path = self.config_path.with_file_name("launcher.stop");
                    let _ = std::fs::write(&stop_path, "close");
                    crate::native::stop_tray();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    std::process::exit(0);
                }
            }
        }
        self.drain();
        // Apertura impostazioni richiesta dal launcher (menu «Impostazioni»).
        if self
            .root
            .get("ui")
            .and_then(|value| value.get("open_settings"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            section(&mut self.root, "ui")["open_settings"] = Value::Bool(false);
            self.save();
            self.tab = Tab::Settings;
            self.set_target(true);
            ctx.request_repaint();
        }
        self.debug_sizes(&ctx);
        self.sync_art(&ctx);
        // Al primo fotogramma si dà alla finestra la misura e il posto giusti.
        // Finché il sistema non dice su che schermo siamo si riprova, altrimenti
        // resterebbe dove l'ha messa Windows, staccata dal bordo.
        if !self.placed {
            if let Some(monitor) = ctx.input(|input| input.viewport().monitor_size) {
                self.placed = true;
                let size = self.layout.compact_window();
                let y = self.layout.screen_y();
                self.size = size;
                self.window_y = y;
                self.last_size = Instant::now();
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                let x = self.origin_x(monitor.x, size.x);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
            }
        }
        // La cornice che il sistema disegna attorno alla finestra non c'entra
        // con la pillola: si spegne (e si tiene spenta) a ogni fotogramma.
        crate::native::quiet_frame(frame);
        // Scala reale del monitor su cui è la finestra: si aggiorna se la dock
        // viene spostata su un altro schermo.
        ctx.set_pixels_per_point(crate::native::window_scale_factor(frame));
        // Finestra strumento: il dock non compare in Alt+Tab.
        crate::native::tool_window(frame);
        // L'orologio deve avanzare anche senza eventi; mentre suona la musica
        // nella scheda aperta si disegna spesso, così la barra dei tempi scorre.
        let live = self.target_open && self.tab == Tab::Music && self.snapshot.music.playing();
        let repaint_ms = if live {
            100
        } else if self.layout.browser_hide {
            300
        } else {
            1000
        };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));

        // Esito del controllo aggiornamenti, appena il thread risponde.
        let mut update = None;
        if let Some(rx) = &self.update_rx {
            if let Ok(message) = rx.try_recv() {
                update = Some(message);
            }
        }
        if let Some(message) = update {
            self.update = Some(message);
            self.update_rx = None;
        }

        // Novità da GitHub: si mostra la cache e si aggiorna una volta sola
        // ogni 30 minuti, così l'avvio non chiama GitHub a ogni apertura.
        self.refresh_news(&ctx, false);
        let mut news_got: Option<Result<crate::news::News, String>> = None;
        let mut news_drop = false;
        if let Some(rx) = &self.news_rx {
            match rx.try_recv() {
                Ok(result) => news_got = Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => news_drop = true,
            }
        }
        if news_drop {
            self.news_rx = None;
        }
        if let Some(result) = news_got {
            self.news_rx = None;
            match result {
                Ok(news) => {
                    let now = crate::news::now_secs();
                    let cache = crate::news::Cache {
                        fetched_at: now,
                        news: news.clone(),
                    };
                    crate::news::save_cache(&self.news_cache, &cache);
                    self.news = news;
                    self.news_at = now;
                    self.news_notice = None;
                }
                Err(error) => {
                    self.news_notice = Some(if self.news_at > 0 {
                        format!("{error} Mostro l'ultima lista salvata.")
                    } else {
                        format!("{error} Nessuna lista salvata.")
                    });
                }
            }
            ctx.request_repaint();
        }

        // Cose ricevute con il bot Telegram: il thread manda un evento quando
        // il file cambia; le voci nuove compaiono come avviso nella dock.
        let mut received_event = None;
        if let Some(rx) = &self.received_rx {
            while let Ok(event) = rx.try_recv() {
                received_event = Some(event);
            }
        }
        if let Some(event) = received_event {
            self.received = event.items;
            if !event.new.is_empty() {
                let newest = event.new.last().map(|item| item.announce()).unwrap_or_default();
                let extra = event.new.len().saturating_sub(1);
                let message = if extra > 0 {
                    format!("{newest} (+{extra})")
                } else {
                    newest
                };
                self.received_toast = Some(ReceivedToast {
                    message,
                    until: Instant::now() + Duration::from_secs(10),
                });
                for item in &event.new {
                    let key = item.key();
                    if !self.received_unread.contains(&key) {
                        self.received_unread.push(key);
                    }
                }
                if self.tab == Tab::Received {
                    self.received_notice = None;
                }
                ctx.request_repaint();
            }
        }
        if self
            .received_toast
            .as_ref()
            .is_some_and(|toast| Instant::now() >= toast.until)
        {
            self.received_toast = None;
        }
        if self.received_toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        // Pomodoro: avanza le fasi.
        if self.pomodoro_running {
            if let Some(deadline) = self.pomodoro_deadline {
                if Instant::now() >= deadline {
                    if self.pomodoro_phase == PomodoroPhase::Work {
                        self.pomodoro_phase = PomodoroPhase::Break;
                        self.pomodoro_deadline =
                            Some(Instant::now() + Duration::from_secs(self.pomodoro_break_min as u64 * 60));
                        self.event_toast = Some(ReceivedToast {
                            message: "Pausa 5 minuti".to_owned(),
                            until: Instant::now() + Duration::from_secs(10),
                        });
                    } else {
                        self.pomodoro_running = false;
                        self.pomodoro_deadline = None;
                        self.event_toast = Some(ReceivedToast {
                            message: "Pomodoro finito".to_owned(),
                            until: Instant::now() + Duration::from_secs(10),
                        });
                    }
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(500));
                }
            }
        }

        // Calendario: aggiorna eventi (server + ICS) anche fuori dalla scheda,
        // così la pillola e le notifiche funzionano.
        self.refresh_calendar(&ctx, false);
        self.refresh_ics(&ctx, false);
        self.refresh_tasks(&ctx, false);

        // Apertura calendario richiesta dal launcher.
        let open_cal_path = self.config_path.with_file_name("calendar.open");
        if std::fs::read_to_string(&open_cal_path).is_ok() {
            let _ = std::fs::remove_file(&open_cal_path);
            self.tab = Tab::Calendar;
            self.set_target(true);
            ctx.request_repaint();
        }
        // Apertura task manager richiesta dal launcher.
        let open_tasks_path = self.config_path.with_file_name("tasks.open");
        if std::fs::read_to_string(&open_tasks_path).is_ok() {
            let _ = std::fs::remove_file(&open_tasks_path);
            self.tab = Tab::Tasks;
            self.set_target(true);
            ctx.request_repaint();
        }

        // Creazione evento richiesta dal launcher (file calendar.create).
        let create_path = self.config_path.with_file_name("calendar.create");
        if let Ok(text) = std::fs::read_to_string(&create_path) {
            let _ = std::fs::remove_file(&create_path);
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                self.tab = Tab::Calendar;
                self.set_target(true);
                self.event_form_open = true;
                self.event_form_title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.event_form_date = value
                    .get("date")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.event_form_time = value
                    .get("time")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.event_form_all_day = value
                    .get("all_day")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.event_form_status = None;
                ctx.request_repaint();
            }
        }

        // Notifica di un evento imminente (5 minuti prima), una sola volta.
        let now = chrono::Local::now().naive_local();
        let imminent: Vec<crate::calendar::CalendarEvent> = self
            .all_calendar_events()
            .into_iter()
            .filter(|event| {
                if let Some(dt) = event_datetime(event) {
                    let diff = (dt - now).num_minutes();
                    (0..=5).contains(&diff)
                } else {
                    false
                }
            })
            .collect();
        for event in imminent {
            if self.notified_events.insert(event.id.clone()) {
                let dt = event_datetime(&event).unwrap();
                let minutes = (dt - now).num_minutes();
                let message = if minutes <= 1 {
                    format!("Ora: {}", event.title)
                } else {
                    format!("Tra {} min: {}", minutes, event.title)
                };
                self.event_toast = Some(ReceivedToast {
                    message,
                    until: Instant::now() + Duration::from_secs(30),
                });
                ctx.request_repaint();
            }
        }
        if self
            .event_toast
            .as_ref()
            .is_some_and(|toast| Instant::now() >= toast.until)
        {
            self.event_toast = None;
        }

        // Il pannello delle impostazioni aperto e' un uso diretto lungo: NOKK
        // puo' tenere caricati i modelli finche' resta aperto.
        crate::power::set_settings_open(self.target_open && self.tab == Tab::Settings);

        // A schermo intero la barra si ritira, e torna appena si esce. Il
        // pannello aperto resta: l'utente lo sta usando.
        let hidden = Dock::auto_hide_hidden(
            self.layout.auto_hide,
            self.target_open,
            crate::voice::wake_listening_active(),
            crate::native::fullscreen_active(),
        );
        if hidden != self.hidden {
            self.hidden = hidden;
            ctx.request_repaint();
        }

        // Quando una finestra (browser o altra) copre la zona della dock, la
        // dock si fa piccola per lasciare libere le schede e le finestre sotto.
        // Si riapre portandoci il mouse sopra. Il rilevamento è debounced
        // (150 ms) per evitare sfarfallii; sul desktop (nessuna finestra in
        // primo piano) o con il mouse sulla dock resta visibile.
        let panel = self.panel_rect(ui.max_rect());
        let dock_rect = ctx
            .input(|input| input.viewport().outer_rect.or(input.viewport().inner_rect));
        let mouse_on_dock = ui.rect_contains_pointer(panel);
        let detected = if self.layout.browser_hide && !crate::voice::wake_listening_active() {
            match dock_rect {
                Some(rect) => crate::native::should_hide_dock(
                    (
                        rect.min.x as i32,
                        rect.min.y as i32,
                        rect.max.x as i32,
                        rect.max.y as i32,
                    ),
                    crate::native::foreground_window_rect(),
                    mouse_on_dock,
                    true,
                ),
                None => false,
            }
        } else {
            false
        };
        if detected != self.browser_candidate {
            self.browser_candidate = detected;
            self.browser_candidate_since = Instant::now();
        }
        if self.browser_candidate != self.browser_mode
            && self.browser_candidate_since.elapsed() >= Duration::from_millis(150)
        {
            self.browser_mode = self.browser_candidate;
            ctx.request_repaint();
        }

        if self.hotkey_capture {
            // Esc annulla la cattura della nuova scorciatoia.
            if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.hotkey_capture = false;
                self.notice = Some("Scorciatoia non cambiata.".to_owned());
            }
        } else if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            if self.target_open {
                self.set_target(false);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        // Apertura al passaggio del mouse, chiusura con un attimo di grazia.
        // Mentre si richiude si guarda solo la pillola: così il puntatore che
        // resta dov'era il pannello non lo riapre a metà animazione.
        let indicator_only = self.hidden && self.listening_enabled();
        let watch = if self.target_open {
            panel
        } else if self.hidden {
            // A schermo intero la barra non si apre al passaggio del mouse.
            Rect::NOTHING
        } else {
            let compact = self.layout.compact;
            Rect::from_center_size(
                egui::pos2(panel.center().x, panel.top() + compact.y * 0.5),
                compact,
            )
        };
        // Con un browser in primo piano il pannello si chiude da solo, tranne
        // quando il puntatore è sopra la dock (l'utente la sta usando) o è aperto
        // un menu a tendina o un popup (fanno parte della dock).
        // I menu a tendina (Motore del parlato, wake, microfono) sono finestre
        // separate gestite da egui: le rileviamo anche quando ctx.any_popup_open()
        // non le vede, e teniamo la regione di hover aggiornata col loro rettangolo.
        let mut combo_open = false;
        let mut popup_rect: Option<Rect> = None;
        for salt in ["motore-parlato", "motore-wake", "voce-microfono"] {
            let id = egui::Id::new(salt);
            if egui::ComboBox::is_open(&ctx, id) {
                combo_open = true;
                let popup_id = id.with("popup");
                if let Some(rect) = ctx.memory(|memory| memory.area_rect(popup_id)) {
                    popup_rect = Some(match popup_rect {
                        Some(existing) => existing.union(rect),
                        None => rect,
                    });
                }
            }
        }
        let popup_open = ctx.any_popup_open() || combo_open;
        let pointer = ctx.input(|input| input.pointer.hover_pos());
        let pointer_on_panel = ui.rect_contains_pointer(panel);
        let region = Self::hover_region(panel, popup_rect);
        let pointer_in_region = pointer.map(|pos| region.contains(pos)).unwrap_or(false);
        let hovering = Self::should_keep_open(popup_open, pointer_on_panel || pointer_in_region);
        // Log temporaneo per diagnosticare il menu a tendina.
        if self.target_open {
            let log_path = crate::api::config_path()
                .parent()
                .map(|p| p.join("autohide.log"))
                .unwrap_or_else(|| std::path::PathBuf::from("autohide.log"));
            let line = format!(
                "popup_open={} pointer={:?} panel={:?} region={:?} hovering={} browser_mode={} target_open={}\n",
                popup_open, pointer, panel, region, hovering, self.browser_mode, self.target_open
            );
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        if popup_open {
            self.popup_grace_until = Some(Instant::now() + Duration::from_millis(1000));
        }
        let in_grace = self
            .popup_grace_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false);
        if self.browser_mode && self.target_open && !hovering && !popup_open && !in_grace {
            self.set_target(false);
        }
        if popup_open || in_grace || ui.rect_contains_pointer(watch) {
            self.left_at = None;
            self.set_target(true);
            if in_grace {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        } else if self.target_open {
            match self.left_at {
                Some(at) if at.elapsed() >= COLLAPSE_AFTER => self.set_target(false),
                // Ci si risveglia appena scade l'attesa: senza eventi il
                // pannello resterebbe aperto fino al ridisegno successivo.
                Some(at) => ctx.request_repaint_after(COLLAPSE_AFTER.saturating_sub(at.elapsed())),
                None => {
                    self.left_at = Some(Instant::now());
                    ctx.request_repaint_after(COLLAPSE_AFTER);
                }
            }
        }
        self.animate(&ctx);
        // A schermo intero con l'ascolto acceso resta solo il segno minimo del
        // microfono: leggero, senza barra, senza pannello e senza hover.
        if indicator_only {
            let full = ui.max_rect();
            crate::native::clip_rounded(frame, &ctx, full, full, 4.0, false);
            if (full.width() - INDICATOR_SIZE).abs() < 2.0
                && (full.height() - INDICATOR_SIZE).abs() < 2.0
            {
                draw_mic_indicator_only(ui.painter(), full, &self.palette);
            }
            return;
        }
        let full = ui.max_rect();
        let panel = self.panel_rect(full);
        crate::native::clip_rounded(frame, &ctx, full, panel, self.radius as f32, self.layout.notch);

        // La barra non si trascina: sta dove dicono `layout.anchor` e i margini.
        // Nessun `interact` sul pannello, così un clic resta ai widget e un
        // trascinamento non sposta la finestra fuori posto.
        self.draw(ui, panel);
    }
}

pub fn run(opaque: bool) -> eframe::Result {
    // Scorciatoia globale: apre (o chiude) il launcher in stile Raycast.
    crate::native::spawn_launcher_hotkey();
    // Parola di attivazione (voice.wake_phrase, «Nok»): apre lo stesso pannello.
    crate::voice::spawn_wake_listener();
    let config_path = std::env::var("NOKK_DOCK_CONFIG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(crate::api::config_path);
    // Risparmio: segue schermo intero e impostazioni e avvisa NOKK e voce.
    let root: Value = std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|text| {
            serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
        })
        .unwrap_or(Value::Null);
    crate::power::spawn_monitor(
        crate::api::ApiConfig::from_value(&root),
        crate::voice::VoiceConfig::from_value(&root),
    );
    // Timer e sveglie: un thread del processo, indipendente dalla finestra e
    // dai fotogrammi. Gira anche con la barra nascosta o fuori schermo; se il
    // processo si chiude, i promemoria restano in reminders.json e gli scaduti
    // avvisano una volta alla riapertura.
    crate::tools::spawn_reminder_watch(config_path.clone());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(DEFAULT_COMPACT)
            .with_decorations(false)
            .with_transparent(!opaque)
            .with_resizable(false)
            // Niente pulsante nella barra delle applicazioni: il dock sta nella tray.
            .with_taskbar(false)
            .with_always_on_top(),
        ..Default::default()
    };
    let result = eframe::run_native(
        "NOKK",
        options,
        Box::new(move |cc| Ok(Box::new(Dock::new(cc, config_path)))),
    );
    crate::native::stop_tray();
    result
}

// ---------------------------------------------------------------- controlli

/// Campo di una chiave API: una riga sola, mascherata. Accetta quello che si
/// scrive e quello che si incolla con Ctrl+V.
fn api_key_field(ui: &mut egui::Ui, key: &mut String, hint: &str) -> egui::Response {
    ui.add_sized(
        [240.0, 24.0],
        egui::TextEdit::singleline(key)
            .password(true)
            .hint_text(hint.to_owned()),
    )
}

/// Campo della chiave di riserva, con il suggerimento di OpenRouter.
fn fallback_key_field(ui: &mut egui::Ui, key: &mut String) -> egui::Response {
    api_key_field(ui, key, "sk-or-v1-…")
}

/// Pulsante rotondo dei controlli musicali; `true` se è stato premuto.
fn control(ui: &mut egui::Ui, icon: &str, primary: bool, palette: &Palette) -> bool {
    let size = if primary { 40.0 } else { 34.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.12);
    let background = if primary {
        prune(palette.accent, palette.panel, 0.12 * hover)
    } else {
        prune(palette.soft, palette.hover(), hover)
    };
    ui.painter()
        .circle_filled(rect.center(), size * 0.5, background);
    draw_icon(
        ui.painter(),
        rect.center(),
        size * 0.45,
        icon,
        if primary { palette.on_accent } else { palette.text },
        background,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Chip tonda di una scelta: `true` se è stata premuta.
/// Ombra morbida sotto il disegno: rettangoli arrotondati sempre più larghi e
/// sempre più trasparenti. Il margine trasparente della finestra le lascia
/// spazio, così non la taglia il bordo.
fn paint_shadow(painter: &egui::Painter, rect: Rect, radius: CornerRadius) {
    for step in (1..=4).rev() {
        let grow = step as f32 * 2.0;
        let alpha = (6 + step * 2) as u8;
        painter.rect_filled(
            rect.translate(Vec2::new(0.0, grow * 0.4)).expand(grow),
            CornerRadius {
                nw: radius.nw.saturating_add(step as u8),
                ne: radius.ne.saturating_add(step as u8),
                sw: radius.sw.saturating_add(step as u8),
                se: radius.se.saturating_add(step as u8),
            },
            Color32::from_black_alpha(alpha),
        );
    }
}

/// Riga di una statistica: etichetta, valore e barra che dice quanto è piena.
fn metric(ui: &mut egui::Ui, label: &str, value: &str, fraction: f32, palette: &Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5).color(palette.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).size(11.5).color(palette.text));
        });
    });
    let (bar, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 5.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_filled(bar, CornerRadius::same(3), palette.soft);
    painter.rect_filled(
        Rect::from_min_size(
            bar.min,
            Vec2::new((bar.width() * fraction.clamp(0.0, 1.0)).max(2.0), bar.height()),
        ),
        CornerRadius::same(3),
        palette.text,
    );
    ui.add_space(6.0);
}

fn chip(ui: &mut egui::Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let font = FontId::proportional(11.5);
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), palette.text)
        .size()
        .x
        + 20.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 24.0), egui::Sense::click());
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() && !active,
        0.12,
    );
    let background = if active {
        palette.accent
    } else {
        prune(palette.soft, palette.hover(), hover)
    };
    let foreground = if active {
        palette.on_accent
    } else {
        palette.muted
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(8), background);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, foreground);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Pallino di colore per l'accento.
fn swatch(ui: &mut egui::Ui, color: Color32, active: bool, palette: &Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::click());
    let painter = ui.painter();
    if active {
        painter.circle_stroke(rect.center(), 10.5, Stroke::new(1.6, palette.text));
    }
    painter.circle_filled(rect.center(), 7.5, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Accorcia un testo con «…» finché non entra nella larghezza data.
fn fit_text(painter: &egui::Painter, text: &str, font: &FontId, max_width: f32) -> String {
    let measure = |value: &str| {
        painter
            .layout_no_wrap(value.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let mut kept: Vec<char> = text.chars().collect();
    while !kept.is_empty() {
        kept.pop();
        let candidate = format!("{}\u{2026}", kept.iter().collect::<String>());
        if measure(&candidate) <= max_width {
            return candidate;
        }
    }
    String::new()
}

// ---------------------------------------------------------------- icone

/// Microfono disegnato a mano: capsula, archetto e piedino.
fn draw_mic(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let stroke = Stroke::new((size * 0.14).max(1.1), color);
    let capsule = Rect::from_center_size(
        center + Vec2::new(0.0, -size * 0.10),
        Vec2::new(size * 0.36, size * 0.58),
    );
    let corner = (size * 0.18).round().clamp(1.0, 255.0) as u8;
    painter.rect_filled(capsule, CornerRadius::same(corner), color);
    let arc_center = center + Vec2::new(0.0, -size * 0.04);
    let radius = size * 0.34;
    let mut points = Vec::new();
    for step in 0..=12 {
        let t = step as f32 / 12.0;
        let angle = std::f32::consts::PI * (0.1 + 0.8 * t);
        points.push(arc_center + Vec2::new(angle.cos() * radius, angle.sin() * radius));
    }
    painter.add(egui::Shape::line(points, stroke));
    let stem_top = arc_center + Vec2::new(0.0, radius);
    let stem_bottom = center + Vec2::new(0.0, size * 0.44);
    painter.line_segment([stem_top, stem_bottom], stroke);
    painter.line_segment(
        [
            stem_bottom + Vec2::new(-size * 0.20, 0.0),
            stem_bottom + Vec2::new(size * 0.20, 0.0),
        ],
        stroke,
    );
}

/// Segno minimo mostrato a schermo intero: pallino scuro e microfono chiaro.
fn draw_mic_indicator_only(painter: &egui::Painter, rect: Rect, palette: &Palette) {
    let center = rect.center();
    painter.circle_filled(
        center,
        8.5,
        Color32::from_rgba_unmultiplied(8, 8, 10, 165),
    );
    draw_mic(painter, center + Vec2::new(0.0, -0.4), 10.0, palette.text);
}

/// Icone disegnate a mano: nessun file, si adattano al colore del tema.
fn draw_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    name: &str,
    color: Color32,
    bg: Color32,
) {
    let stroke = Stroke::new((size * 0.12).max(1.2), color);
    let r = size * 0.5;
    match name {
        "note" => {
            painter.circle_filled(center + Vec2::new(-r * 0.45, r * 0.55), r * 0.34, color);
            painter.circle_filled(center + Vec2::new(r * 0.55, r * 0.35), r * 0.34, color);
            painter.line_segment(
                [center + Vec2::new(-r * 0.12, -r * 0.6), center + Vec2::new(-r * 0.12, r * 0.5)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(r * 0.88, -r * 0.8), center + Vec2::new(r * 0.88, r * 0.3)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(-r * 0.12, -r * 0.6), center + Vec2::new(r * 0.88, -r * 0.8)],
                Stroke::new((size * 0.2).max(1.6), color),
            );
        }
        "sun" => {
            painter.circle_stroke(center, r * 0.36, stroke);
            let ray = Stroke::new(stroke.width * 0.8, color);
            for step in 0..8 {
                let angle = std::f32::consts::TAU * step as f32 / 8.0;
                let dir = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment([center + dir * r * 0.58, center + dir * r * 0.92], ray);
            }
        }
        "moon" => {
            // Falce: un cerchio pieno e un secondo cerchio nel colore di fondo.
            painter.circle_filled(center, r * 0.8, color);
            painter.circle_filled(center + Vec2::new(r * 0.45, -r * 0.28), r * 0.72, bg);
        }
        "cloud" => {
            painter.circle_filled(center + Vec2::new(-r * 0.3, 0.0), r * 0.42, color);
            painter.circle_filled(center + Vec2::new(r * 0.1, -r * 0.15), r * 0.5, color);
            painter.circle_filled(center + Vec2::new(r * 0.42, r * 0.05), r * 0.36, color);
            painter.rect_filled(
                Rect::from_center_size(center + Vec2::new(0.0, r * 0.28), Vec2::new(r * 1.5, r * 0.4)),
                CornerRadius::same(3),
                color,
            );
        }
        "rain" | "snow" => {
            draw_icon(painter, center + Vec2::new(0.0, -r * 0.2), size * 0.9, "cloud", color, bg);
            for offset in [-0.45_f32, 0.0, 0.45] {
                painter.line_segment(
                    [
                        center + Vec2::new(r * offset, r * 0.45),
                        center + Vec2::new(r * offset - r * 0.12, r * 0.85),
                    ],
                    stroke,
                );
            }
        }
        "storm" => {
            draw_icon(painter, center + Vec2::new(0.0, -r * 0.25), size * 0.85, "cloud", color, bg);
            painter.line_segment(
                [center + Vec2::new(r * 0.15, r * 0.1), center + Vec2::new(-r * 0.15, r * 0.6)],
                Stroke::new((size * 0.16).max(1.6), color),
            );
        }
        "fog" => {
            for offset in [-0.4_f32, 0.0, 0.4] {
                painter.line_segment(
                    [
                        center + Vec2::new(-r * 0.8, r * offset),
                        center + Vec2::new(r * 0.8, r * offset),
                    ],
                    stroke,
                );
            }
        }
        "cpu" => {
            let body = Rect::from_center_size(center, Vec2::splat(r * 1.3));
            painter.rect_stroke(body, CornerRadius::same(3), stroke, egui::StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_center_size(center, Vec2::splat(r * 0.42)),
                CornerRadius::same(1),
                color,
            );
            let pin = Stroke::new((stroke.width * 0.7).max(1.0), color);
            for offset in [-0.55_f32, 0.0, 0.55] {
                painter.line_segment(
                    [
                        center + Vec2::new(r * offset, -r * 0.65),
                        center + Vec2::new(r * offset, -r),
                    ],
                    pin,
                );
                painter.line_segment(
                    [
                        center + Vec2::new(r * offset, r * 0.65),
                        center + Vec2::new(r * offset, r),
                    ],
                    pin,
                );
                painter.line_segment(
                    [
                        center + Vec2::new(-r * 0.65, r * offset),
                        center + Vec2::new(-r, r * offset),
                    ],
                    pin,
                );
                painter.line_segment(
                    [
                        center + Vec2::new(r * 0.65, r * offset),
                        center + Vec2::new(r, r * offset),
                    ],
                    pin,
                );
            }
        }
        "clock" => {
            painter.circle_stroke(center, r * 0.85, stroke);
            painter.line_segment([center, center + Vec2::new(0.0, -r * 0.5)], stroke);
            painter.line_segment([center, center + Vec2::new(r * 0.38, 0.0)], stroke);
        }
        "gear" => {
            painter.circle_stroke(center, r * 0.42, stroke);
            for step in 0..8 {
                let angle = std::f32::consts::TAU * step as f32 / 8.0;
                let direction = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment(
                    [center + direction * r * 0.62, center + direction * r * 0.95],
                    stroke,
                );
            }
        }
        "clipboard" => {
            let body = Rect::from_center_size(center, Vec2::new(r * 1.35, r * 1.7));
            painter.rect_stroke(body, CornerRadius::same(4), stroke, egui::StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_center_size(center + Vec2::new(0.0, -r * 0.85), Vec2::new(r * 0.8, r * 0.35)),
                CornerRadius::same(2),
                color,
            );
        }
        "inbox" => {
            // Busta: rettangolo e due linee incrociate dalla parte alta.
            let body = Rect::from_center_size(center, Vec2::new(r * 1.7, r * 1.2));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            let flap = Stroke::new(stroke.width * 0.85, color);
            painter.line_segment(
                [
                    egui::pos2(body.left() + 1.0, body.top() + 1.0),
                    egui::pos2(center.x, center.y + r * 0.15),
                ],
                flap,
            );
            painter.line_segment(
                [
                    egui::pos2(body.right() - 1.0, body.top() + 1.0),
                    egui::pos2(center.x, center.y + r * 0.15),
                ],
                flap,
            );
        }
        "news" => {
            let body = Rect::from_center_size(center, Vec2::new(r * 1.7, r * 1.5));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            let line = Stroke::new(stroke.width * 0.8, color);
            for offset in [-0.35_f32, 0.05, 0.45] {
                painter.line_segment(
                    [
                        center + Vec2::new(-r * 0.55, r * offset),
                        center + Vec2::new(r * 0.55, r * offset),
                    ],
                    line,
                );
            }
        }
        "spark" => {
            painter.line_segment(
                [center + Vec2::new(0.0, -r), center + Vec2::new(0.0, r)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(-r, 0.0), center + Vec2::new(r, 0.0)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(-r * 0.55, -r * 0.55), center + Vec2::new(r * 0.55, r * 0.55)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(-r * 0.55, r * 0.55), center + Vec2::new(r * 0.55, -r * 0.55)],
                stroke,
            );
        }
        "play" => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + Vec2::new(-r * 0.45, -r * 0.7),
                    center + Vec2::new(r * 0.7, 0.0),
                    center + Vec2::new(-r * 0.45, r * 0.7),
                ],
                color,
                Stroke::NONE,
            ));
        }
        "pause" => {
            for offset in [-r * 0.35, r * 0.35] {
                painter.rect_filled(
                    Rect::from_center_size(center + Vec2::new(offset, 0.0), Vec2::new(r * 0.32, r * 1.4)),
                    CornerRadius::same(2),
                    color,
                );
            }
        }
        "prev" | "next" => {
            let direction = if name == "next" { 1.0 } else { -1.0 };
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + Vec2::new(-r * 0.5 * direction, -r * 0.6),
                    center + Vec2::new(r * 0.35 * direction, 0.0),
                    center + Vec2::new(-r * 0.5 * direction, r * 0.6),
                ],
                color,
                Stroke::NONE,
            ));
            painter.rect_filled(
                Rect::from_center_size(
                    center + Vec2::new(r * 0.55 * direction, 0.0),
                    Vec2::new(r * 0.22, r * 1.2),
                ),
                CornerRadius::same(1),
                color,
            );
        }
        "task" => {
            let body = Rect::from_center_size(center, Vec2::new(r * 1.4, r * 1.4));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            for dy in [-r * 0.35_f32, 0.05_f32, r * 0.45] {
                painter.line_segment(
                    [egui::pos2(body.left() + r * 0.2, center.y + r * dy), egui::pos2(body.right() - r * 0.2, center.y + r * dy)],
                    stroke,
                );
            }
        }
        "calendar" => {
            let body = Rect::from_center_size(center, Vec2::new(r * 1.45, r * 1.45));
            painter.rect_stroke(body, CornerRadius::same(3), stroke, egui::StrokeKind::Inside);
            let top = body.top() + r * 0.4;
            painter.line_segment(
                [egui::pos2(body.left(), top), egui::pos2(body.right(), top)],
                stroke,
            );
            for offset in [-r * 0.35, r * 0.35] {
                painter.line_segment(
                    [
                        egui::pos2(center.x + offset, body.top() - r * 0.15),
                        egui::pos2(center.x + offset, body.top() + r * 0.15),
                    ],
                    stroke,
                );
            }
            for (dx, dy) in [(-0.35_f32, 0.05_f32), (0.0, 0.05), (0.35, 0.05)] {
                painter.circle_filled(
                    egui::pos2(center.x + r * dx, center.y + r * dy),
                    r * 0.12,
                    color,
                );
            }
        }
        _ => {
            painter.circle_filled(center, r * 0.5, color);
        }
    }
}

/// Nome del mese in italiano.
fn month_name(month: u32) -> &'static str {
    match month {
        1 => "gennaio",
        2 => "febbraio",
        3 => "marzo",
        4 => "aprile",
        5 => "maggio",
        6 => "giugno",
        7 => "luglio",
        8 => "agosto",
        9 => "settembre",
        10 => "ottobre",
        11 => "novembre",
        12 => "dicembre",
        _ => "",
    }
}

/// Nome del giorno della settimana in italiano.
fn weekday_name(weekday: chrono::Weekday) -> &'static str {
    match weekday {
        chrono::Weekday::Mon => "lunedì",
        chrono::Weekday::Tue => "martedì",
        chrono::Weekday::Wed => "mercoledì",
        chrono::Weekday::Thu => "giovedì",
        chrono::Weekday::Fri => "venerdì",
        chrono::Weekday::Sat => "sabato",
        chrono::Weekday::Sun => "domenica",
    }
}

fn format_date_long(date: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    format!(
        "{} {} {}",
        weekday_name(date.weekday()),
        date.day(),
        month_name(date.month())
    )
}

fn format_date_short(date: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    format!("{} {}", date.day(), month_name(date.month()))
}

fn event_datetime(event: &crate::calendar::CalendarEvent) -> Option<chrono::NaiveDateTime> {
    let date = event.date()?;
    if event.all_day {
        return Some(date.and_hms_opt(0, 0, 0).unwrap());
    }
    let time = time_part(&event.start);
    if time.is_empty() {
        return Some(date.and_hms_opt(0, 0, 0).unwrap());
    }
    let parts: Vec<&str> = time.split(':').collect();
    let h: u32 = parts.first().and_then(|v| v.parse().ok()).unwrap_or(0);
    let m: u32 = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(date.and_hms_opt(h.min(23), m.min(59), 0).unwrap_or_else(|| date.and_hms_opt(0, 0, 0).unwrap()))
}

fn time_part(start: &str) -> String {
    let trimmed = start.trim();
    if let Some(index) = trimmed.find('T') {
        trimmed[index + 1..].trim().to_owned()
    } else if trimmed.len() > 10 {
        trimmed[10..].trim().to_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hover_region_includes_popup_with_margin() {
        let panel = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        let popup = Rect::from_min_max(egui::pos2(120.0, 60.0), egui::pos2(220.0, 160.0));
        let region = Dock::hover_region(panel, Some(popup));
        assert!(region.contains(egui::pos2(150.0, 100.0)));
        assert!(Dock::should_keep_open(true, false));
        assert!(Dock::should_keep_open(false, true));
        assert!(!Dock::should_keep_open(false, false));
    }

    #[test]
    fn listening_keeps_dock_visible_during_auto_hide() {
        // Ascolto attivo: niente nascondimento, anche a schermo intero.
        assert!(!Dock::auto_hide_hidden(true, false, true, true));
        // Ascolto spento: il comportamento normale resta.
        assert!(Dock::auto_hide_hidden(true, false, false, true));
        assert!(!Dock::auto_hide_hidden(false, false, false, true));
        assert!(!Dock::auto_hide_hidden(true, true, false, true));
        assert!(!Dock::auto_hide_hidden(true, false, false, false));
    }

    #[test]
    fn the_default_accent_is_white_with_dark_text() {
        let palette = Palette::from_config(&json!({}));
        assert!(luminance(palette.accent) > 0.9);
        assert!(luminance(palette.on_accent) < 0.3);
    }

    #[test]
    fn the_small_window_section_is_saved_with_the_rest_of_the_config() {
        let mut root = json!({
            "theme": { "preset": "mint" },
            "small_window": {
                "enabled": true,
                "position": "left",
                "size": "large",
                "density": "normal"
            }
        });
        let path = std::env::temp_dir().join(format!(
            "nokk-dock-config-test-{}.json",
            std::process::id()
        ));
        assert!(write_config(&path, &root));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let small = SmallWindowConfig::from_root(&saved);
        assert_eq!(small.position, SmallPosition::Left);
        assert_eq!(small.size, SmallSize::Large);
        assert_eq!(small.density, SmallDensity::Normal);
        assert_eq!(saved["theme"]["preset"], json!("mint"));
        let _ = std::fs::remove_file(&path);
        // Una sezione non valida non rompe il caricamento.
        root["small_window"] = json!("rotta");
        assert_eq!(SmallWindowConfig::from_root(&root), SmallWindowConfig::default());
    }

    #[test]
    fn a_dark_accent_is_lifted_and_keeps_readable_text() {
        let palette = Palette::from_config(&json!({ "theme": { "accent": "#0a0a0a" } }));
        assert!((luminance(palette.accent) - luminance(palette.panel)).abs() > 0.2);
        assert!((luminance(palette.accent) - luminance(palette.on_accent)).abs() > 0.3);
    }

    /// La chiave di riserva si scrive e si incolla nel suo campo. Se il campo
    /// non prende il testo (spento, in sola lettura, coperto) il test fallisce.
    #[test]
    fn the_fallback_key_field_takes_typing_and_paste() {
        let ctx = egui::Context::default();
        let mut key = String::new();
        let frame = |ctx: &egui::Context,
                     key: &mut String,
                     events: Vec<egui::Event>|
         -> egui::Pos2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(600.0, 200.0),
                )),
                focused: true,
                events,
                ..Default::default()
            };
            let mut center = egui::Pos2::ZERO;
            let mut output = ctx.run_ui(input, |ui| {
                center = fallback_key_field(ui, key).rect.center();
            });
            // Senza una finestra vera le texture si buttano via: si dice a egui
            // che sono state gestite, altrimenti protesta.
            output.textures_delta.clear();
            center
        };
        let center = frame(&ctx, &mut key, Vec::new());
        let press = |pressed: bool| egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(
            &ctx,
            &mut key,
            vec![egui::Event::PointerMoved(center), press(true), press(false)],
        );
        frame(
            &ctx,
            &mut key,
            vec![egui::Event::Text("abc".to_owned())],
        );
        assert_eq!(key, "abc", "il campo non prende quello che si scrive");
        frame(
            &ctx,
            &mut key,
            vec![egui::Event::Paste("sk-or-v1-test".to_owned())],
        );
        assert_eq!(
            key, "abcsk-or-v1-test",
            "il campo non prende quello che si incolla"
        );
    }

    /// La finestra usa gli appunti di Windows (feature `clipboard` di eframe):
    /// senza quella, Ctrl+V non incolla niente in nessun campo, chiave compresa.
    #[test]
    fn eframe_enables_the_system_clipboard() {
        let manifest = include_str!("../Cargo.toml");
        let eframe = manifest
            .lines()
            .find(|line| line.trim_start().starts_with("eframe ="))
            .unwrap_or("");
        assert!(
            eframe.contains("\"clipboard\""),
            "eframe deve avere la feature clipboard per incollare la chiave"
        );
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn layout_defaults_match_the_dock() {
        let layout = Layout::from_config(&json!({}));
        assert_eq!(layout.compact, DEFAULT_COMPACT);
        assert_eq!(layout.expanded, DEFAULT_EXPANDED);
        assert_eq!(layout.anchor, Anchor::Center);
    }

    #[test]
    fn layout_reads_sizes_and_anchor_and_clamps_them() {
        let layout = Layout::from_config(&json!({
            "layout": {
                "compact_width": 100.0,
                "compact_height": 60.0,
                "panel_width": 700.0,
                "panel_height": 400.0,
                "anchor": "right"
            }
        }));
        assert_eq!(layout.compact.x, 280.0);
        assert_eq!(layout.compact.y, 60.0);
        assert_eq!(layout.expanded, Vec2::new(700.0, 400.0));
        assert_eq!(layout.anchor, Anchor::Right);
        assert_eq!(layout.margin, DEFAULT_MARGIN);
    }

    #[test]
    fn the_notch_shape_is_opt_in() {
        let pill = Layout::from_config(&json!({}));
        assert!(!pill.notch);
        let notch = Layout::from_config(&json!({ "layout": { "notch": true } }));
        assert!(notch.notch);
    }

    #[test]
    fn the_margin_can_go_from_nothing_to_almost_nothing() {
        let tight = Layout::from_config(&json!({ "layout": { "margin": 0.0 } }));
        assert_eq!(tight.margin, 0.0);
        let huge = Layout::from_config(&json!({ "layout": { "margin": 90.0 } }));
        assert_eq!(huge.margin, 24.0);
    }

    #[test]
    fn the_margin_adds_air_instead_of_shrinking_the_bar() {
        let none = Layout::from_config(&json!({ "layout": { "margin": 0.0 } }));
        let wide = Layout::from_config(&json!({ "layout": { "margin": 18.0 } }));
        // Il disegno resta lo stesso: cambia solo la finestra attorno.
        assert_eq!(none.compact, wide.compact);
        assert_eq!(none.compact_window(), none.compact);
        assert_eq!(wide.compact_window(), wide.compact + Vec2::new(36.0, 36.0));
        let notch = Layout::from_config(&json!({ "layout": { "margin": 10.0, "notch": true } }));
        assert_eq!(notch.air(), Vec2::new(20.0, 10.0));
        assert_eq!(notch.compact_window(), notch.compact + Vec2::new(20.0, 10.0));
    }

    #[test]
    fn the_bar_can_retreat_on_fullscreen() {
        assert!(!Layout::from_config(&json!({})).auto_hide);
        assert!(Layout::from_config(&json!({ "layout": { "auto_hide": true } })).auto_hide);
    }

    #[test]
    fn the_pill_can_keep_its_distance_from_the_screen_edge() {
        let spaced = Layout::from_config(&json!({ "layout": { "top_gap": 18.0 } }));
        assert_eq!(spaced.top_gap, 18.0);
        assert_eq!(spaced.screen_y(), 18.0);
        // Senza spaziatura la pillola tocca il bordo come prima.
        assert_eq!(Layout::from_config(&json!({})).screen_y(), 0.0);
        // Il notch nasce dal bordo: la spaziatura non lo stacca.
        let notch = Layout::from_config(&json!({ "layout": { "top_gap": 18.0, "notch": true } }));
        assert_eq!(notch.screen_y(), 0.0);
        // Fuori misura: si ferma al massimo previsto.
        let huge = Layout::from_config(&json!({ "layout": { "top_gap": 900.0 } }));
        assert_eq!(huge.top_gap, 64.0);
    }

    #[test]
    fn the_drawing_keeps_its_size_inside_the_window() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(1600.0, 900.0));
        let config = |extra: Value| -> Layout {
            let mut root = json!({
                "layout": { "compact_width": 460, "compact_height": 50, "margin": 6 }
            });
            if let Value::Object(patch) = extra {
                for (key, value) in patch {
                    root["layout"][key] = value;
                }
            }
            Layout::from_config(&root)
        };
        let center = config(Value::Null);
        assert_eq!(center.compact_window(), Vec2::new(472.0, 62.0));
        let panel = place_panel(center.compact_window(), &center, screen);
        assert_eq!(panel.size(), Vec2::new(460.0, 50.0));
        assert_eq!(panel.min, egui::pos2(570.0, 6.0));

        let left = config(json!({ "anchor": "left" }));
        assert_eq!(
            place_panel(left.compact_window(), &left, screen).min,
            egui::pos2(6.0, 6.0)
        );
        let right = config(json!({ "anchor": "right" }));
        assert_eq!(
            place_panel(right.compact_window(), &right, screen).max.x,
            1594.0
        );
        // Forma notch: il disegno tocca il bordo superiore e il margine resta
        // solo ai lati e sotto.
        let notch = config(json!({ "notch": true }));
        let panel = place_panel(notch.compact_window(), &notch, screen);
        assert_eq!(panel.min.y, 0.0);
        assert_eq!(panel.size(), Vec2::new(460.0, 50.0));
    }

    #[test]
    fn the_panel_never_gets_smaller_than_the_pill() {
        let layout = Layout::from_config(&json!({
            "layout": {
                "compact_width": 600.0,
                "compact_height": 50.0,
                "panel_width": 420.0,
                "panel_height": 240.0
            }
        }));
        assert!(layout.expanded.x >= layout.compact.x);
        assert!(layout.expanded.y >= layout.compact.y + 90.0);
    }
}

#[cfg(test)]
mod spring_tests {
    use super::*;

    #[test]
    fn spring_step_moves_toward_target() {
        let mut value = 0.0;
        let mut velocity = 0.0;
        spring_step(&mut value, &mut velocity, 1.0, 0.016);
        assert!(value > 0.0);
        assert!(value < 1.0);
    }

    #[test]
    fn spring_step_snaps_when_close() {
        let mut value = 0.9999;
        let mut velocity = 0.0;
        spring_step(&mut value, &mut velocity, 1.0, 0.016);
        assert_eq!(value, 1.0);
        assert_eq!(velocity, 0.0);
    }

    #[test]
    fn spring_step_reaches_target_in_finite_time() {
        let mut value = 0.0;
        let mut velocity = 0.0;
        for _ in 0..200 {
            spring_step(&mut value, &mut velocity, 1.0, 0.016);
        }
        assert!((value - 1.0).abs() < 0.01);
    }

    #[test]
    fn spring_step_does_not_overshoot_forever() {
        let mut value = 0.0;
        let mut velocity = 0.0;
        let mut max = 0.0f32;
        for _ in 0..100 {
            spring_step(&mut value, &mut velocity, 1.0, 0.016);
            if value > max {
                max = value;
            }
        }
        assert!(max < 1.3);
    }
}
