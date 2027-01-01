//! Finestra «Chiedi a NOKK»: barra, allegato, conversazione, risposta.
//!
//! Viene aperta dalla barra (`--ask-window`) oppure da sola:
//!
//!     dock-rs --image shot.png --question "…" --ask


use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Stroke, Vec2};

use crate::api::{ApiConfig, AskEvent, ImageData};

/// Silenzio massimo, dopo una risposta, prima di chiudere la conversazione.
const CONVERSATION_TIMEOUT: Duration = Duration::from_secs(10);
/// Margine trasparente attorno al pannello della finestra piccola.
const SMALL_MARGIN: f32 = 6.0;
/// Distanza della finestra piccola dal bordo dello schermo (in punti).
const SMALL_GAP: f32 = 14.0;

/// Secondi che mancano a `deadline`, arrotondati per eccesso (per il countdown).
fn remaining_secs(deadline: Instant) -> u64 {
    let millis = deadline.saturating_duration_since(Instant::now()).as_millis();
    ((millis + 999) / 1000) as u64
}

// ---------------------------------------------------------------- palette

/// Gli stessi colori del preset «nokk»: nero pieno, bianco, un solo accento.
#[derive(Clone)]
struct Palette {
    panel: Color32,
    soft: Color32,
    soft_hover: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    accent_hover: Color32,
    on_accent: Color32,
    danger: Color32,
}

impl Palette {
    fn nokk() -> Self {
        Self {
            panel: Color32::from_rgb(0x08, 0x08, 0x0a),
            soft: Color32::from_rgb(0x13, 0x13, 0x16),
            soft_hover: Color32::from_rgb(0x1b, 0x1b, 0x20),
            border: Color32::from_rgb(0x24, 0x24, 0x29),
            text: Color32::from_rgb(0xf5, 0xf5, 0xf7),
            muted: Color32::from_rgb(0x8a, 0x8a, 0x90),
            accent: Color32::from_rgb(0xff, 0xff, 0xff),
            accent_hover: Color32::from_rgb(0xe4, 0xe4, 0xe9),
            on_accent: Color32::from_rgb(0x08, 0x08, 0x0a),
            danger: Color32::from_rgb(0xff, 0x6b, 0x81),
        }
    }

    /// Stessi colori del tema scelto nel dock (`theme` in `dock.json`).
    fn from_dock(root: &serde_json::Value) -> Self {
        let dock = crate::dock::Palette::from_config(root);
        let mix = |a: Color32, b: Color32, t: f32| -> Color32 {
            let channel = |x: u8, y: u8| {
                (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8
            };
            Color32::from_rgb(
                channel(a.r(), b.r()),
                channel(a.g(), b.g()),
                channel(a.b(), b.b()),
            )
        };
        Self {
            panel: dock.panel,
            soft: dock.soft,
            soft_hover: mix(dock.soft, dock.accent, 0.10),
            border: dock.border,
            text: dock.text,
            muted: dock.muted,
            accent: dock.accent,
            accent_hover: mix(dock.accent, dock.panel, 0.12),
            on_accent: dock.on_accent,
            danger: Color32::from_rgb(0xff, 0x6b, 0x81),
        }
    }
}

// ---------------------------------------------------------------- stato

struct AskApp {
    palette: Palette,
    api: ApiConfig,
    voice_cfg: crate::voice::VoiceConfig,
    question: String,
    status: String,
    attachment: Option<Attachment>,
    /// Allegato pronto per l'API: viene consumato al primo invio.
    image: Option<ImageData>,
    conversation: Vec<Exchange>,
    history: Vec<(String, String)>,
    worker: Option<Receiver<AskEvent>>,
    pending: Option<String>,
    streaming: Option<String>,
    busy: bool,
    copied: bool,
    /// Lettura ad alta voce della risposta nella schedina.
    audio_enabled: bool,
    auto_ask: bool,
    /// Cattura in corso: il thread manda indietro lo scatto.
    capture: Option<Receiver<Result<crate::capture::Shot, String>>>,
    capturing: bool,
    capture_auto: bool,
    /// Pannello vocale: all'apertura registra subito la domanda.
    voice_auto: bool,
    /// Registrazione in corso: il thread manda indietro il testo trascritto.
    voice: Option<Receiver<Result<String, String>>>,
    /// Conversazione a voce: dopo la risposta continua ad ascoltare e si
    /// chiude da sola se non arriva un altro input entro 10 secondi.
    conversation_mode: bool,
    /// La risposta è arrivata: tocca ad ascoltare la prossima battuta.
    follow_up: bool,
    /// Scadenza per il prossimo input; None mentre NOKK pensa o risponde.
    idle_deadline: Option<Instant>,
    /// Vero dopo la prima risposta: lo stato può chiedere «Serve altro?».
    has_reply: bool,
    /// Vero mentre il campo domanda ha il cursore: non si chiude mentre si scrive.
    input_focused: bool,
    /// La scrittura aveva fermato il conto alla rovescia della conversazione.
    typing_paused: bool,
    /// Conferma in attesa per un'azione sul desktop.
    approval: Option<ApprovalCard>,
    /// Un'azione sul desktop è in esecuzione: si può fermare con «Ferma».
    desktop_running: bool,
    /// File di configurazione: a ogni invio si rilegge la modalità desktop.
    config_path: std::path::PathBuf,
    /// Finestra piccola in basso (wake word): niente pannello grande.
    small: bool,
    /// Sezione `small_window` di `dock.json`, riletta mentre è aperta.
    small_cfg: crate::small::SmallWindowConfig,
    /// Ultimo controllo di `dock.json`.
    small_checked: Instant,
    /// Ultimo `theme` applicato alla finestra piccola.
    small_theme: serde_json::Value,
    /// Permesso di uso diretto lungo: finche' la finestra e' aperta NOKK e il
    /// servizio voce tengono caricati i modelli; alla chiusura li liberano.
    _warm: crate::power::WarmLease,
    /// Limite di 30 richieste all'ora per NOKK di riserva.
    fallback_limiter: std::sync::Arc<crate::fallback::RateLimiter>,
    /// La risposta in arrivo viene da NOKK di riserva.
    fallback_pending: bool,
}

struct Attachment {
    title: String,
    detail: String,
    texture: Option<egui::TextureHandle>,
}

struct Exchange {
    question: String,
    answer: String,
    error: bool,
    fallback: bool,
}

/// Si passa a NOKK di riserva solo se il server non si raggiunge o non
/// risponde entro l'attesa iniziale, e la chiave di riserva c'è.
fn should_fallback(server_unreachable: bool, config: &crate::fallback::FallbackConfig) -> bool {
    server_unreachable && config.configured()
}

/// Legge la sezione `fallback` di `dock.json` adesso: le modifiche nelle
/// impostazioni valgono senza riaprire la finestra.
fn fallback_config(path: &std::path::Path) -> crate::fallback::FallbackConfig {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .map(|root| crate::fallback::FallbackConfig::from_value(&root))
        .unwrap_or_else(crate::fallback::FallbackConfig::default)
}

/// Richiesta di conferma per un'azione sul desktop.
struct ApprovalCard {
    question: String,
    request: crate::desktop::Request,
    summary: String,
    state: ApprovalState,
}

#[derive(Clone, Debug, PartialEq)]
enum ApprovalState {
    Waiting,
    Sending,
    Done(bool),
    Failed(String),
}

/// Vero mentre Jenny sta scrivendo: la conversazione a voce non deve chiudersi
/// sotto le dita.
fn typing_pauses_close(question: &str, focused: bool) -> bool {
    focused || !question.trim().is_empty()
}

// ---------------------------------------------------------------- estensioni
// «Chiedi a NOKK» esegue in locale i comandi delle estensioni installate:
// «accordatore aiuto», «accorda il violino». Senza nome né comando il testo
// va a NOKK come domanda normale.

/// Comando di estensione scelto per una frase detta a NOKK.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionRequest {
    pub extension_id: String,
    pub command: String,
    pub title: String,
    pub query: String,
}

fn clean_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_owned()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn is_help_name(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "aiuto" | "help")
}

fn command_in_extension(
    ext: &crate::extensions::Extension,
    rest: &str,
    raw: &str,
) -> Option<ExtensionRequest> {
    let commands = &ext.manifest.commands;
    let pick = |command: &crate::extensions::ExtensionCommand| {
        if command.confirm {
            return None;
        }
        Some(ExtensionRequest {
            extension_id: ext.id.clone(),
            command: command.name.clone(),
            title: command.title.clone(),
            query: raw.to_owned(),
        })
    };
    let rest_words = clean_words(rest);
    let Some(first) = rest_words.first() else {
        // Niente altro dopo il nome: mostra l'aiuto, se c'è.
        return commands
            .iter()
            .find(|command| is_help_name(&command.name))
            .and_then(pick);
    };
    if let Some(command) = commands
        .iter()
        .find(|command| command.name.to_lowercase() == *first)
    {
        return pick(command);
    }
    // Parola chiave o parola del titolo del comando: «imposta» → frequenza,
    // «elenca» → note.
    if first.chars().count() >= 4 {
        let mut hits: Vec<&crate::extensions::ExtensionCommand> = Vec::new();
        for command in commands {
            let mut words: Vec<String> = command
                .keywords
                .iter()
                .flat_map(|keyword| clean_words(keyword))
                .collect();
            words.extend(clean_words(&command.title));
            if words.iter().any(|word| word == first) {
                hits.push(command);
            }
        }
        if hits.len() == 1 {
            return pick(hits[0]);
        }
    }
    // Comando predefinito: il primo che non sia l'aiuto.
    commands
        .iter()
        .find(|command| !is_help_name(&command.name))
        .and_then(pick)
}

/// Comando di un'estensione chiesto a parole: la frase deve cominciare con il
/// nome o il titolo dell'estensione («accordatore …») o con il nome di un suo
/// comando unico tra le estensioni («accorda il violino»).
pub fn match_extension_command(
    query: &str,
    extensions: &[crate::extensions::Extension],
) -> Option<ExtensionRequest> {
    let raw = query.trim();
    let words = clean_words(raw);
    let first = words.first()?.clone();
    let usable: Vec<&crate::extensions::Extension> = extensions
        .iter()
        .filter(|ext| ext.enabled && ext.error.is_none())
        .collect();
    // 1. Nome, titolo o id dell'estensione all'inizio della frase.
    let mut named: Option<(&crate::extensions::Extension, usize)> = None;
    for ext in &usable {
        let mut names = vec![
            ext.id.to_lowercase(),
            ext.manifest.name.to_lowercase(),
            ext.manifest.title.to_lowercase(),
        ];
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        names.dedup();
        for name in names {
            let name_words = clean_words(&name);
            if name_words.is_empty() || name_words.len() > words.len() {
                continue;
            }
            if name_words.iter().zip(&words).all(|(a, b)| a == b)
                && named.map(|(_, len)| name_words.len() > len).unwrap_or(true)
            {
                named = Some((ext, name_words.len()));
            }
        }
    }
    if let Some((ext, len)) = named {
        let rest = words[len..].join(" ");
        return command_in_extension(ext, &rest, raw);
    }
    // 2. Nome del comando all'inizio della frase, se è lungo (almeno 5
    // lettere, così «note» da sola resta una domanda) e unico.
    if first.chars().count() >= 5 {
        let mut hits = Vec::new();
        for ext in &usable {
            for command in &ext.manifest.commands {
                if command.name.to_lowercase() == first && !command.confirm {
                    hits.push((*ext, command));
                }
            }
        }
        if hits.len() == 1 {
            let (ext, command) = hits[0];
            return Some(ExtensionRequest {
                extension_id: ext.id.clone(),
                command: command.name.clone(),
                title: command.title.clone(),
                query: raw.to_owned(),
            });
        }
    }
    None
}

/// Cerca il comando di estensione per una frase, leggendo `dock.json` e la
/// cartella delle estensioni.
pub fn extension_command_for(
    query: &str,
    config_path: &std::path::Path,
) -> Option<ExtensionRequest> {
    let config = crate::extensions::ExtensionsConfig::from_file(config_path);
    let dir = crate::extensions::extensions_dir(config_path);
    let extensions = crate::extensions::discover_extensions(&dir, &config.disabled);
    match_extension_command(query, &extensions)
}

/// Testo leggibile dall'output di un'estensione: il testo intero, le voci
/// dell'elenco o l'errore.
pub fn extension_reply_text(title: &str, output: &crate::extensions::ExtensionOutput) -> String {
    match output {
        crate::extensions::ExtensionOutput::Text(text) => {
            if text.trim().is_empty() {
                format!("{title}: nessun risultato.")
            } else {
                text.trim().to_owned()
            }
        }
        crate::extensions::ExtensionOutput::List(items) => {
            if items.is_empty() {
                return format!("{title}: nessun risultato.");
            }
            items
                .iter()
                .map(|item| {
                    let subtitle = item.subtitle.trim();
                    if subtitle.is_empty() {
                        item.title.trim().to_owned()
                    } else {
                        format!("{} — {}", item.title.trim(), subtitle)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        crate::extensions::ExtensionOutput::Error(error) => error.clone(),
    }
}

/// Esegue il comando e restituisce il testo da mostrare nella finestra.
pub fn run_extension_request(request: &ExtensionRequest, config_path: &std::path::Path) -> String {
    let config = crate::extensions::ExtensionsConfig::from_file(config_path);
    let dir = crate::extensions::extensions_dir(config_path);
    let extensions = crate::extensions::discover_extensions(&dir, &config.disabled);
    let Some(extension) = extensions
        .into_iter()
        .find(|entry| entry.id == request.extension_id)
    else {
        return format!("Estensione «{}» non trovata.", request.extension_id);
    };
    if !extension.enabled {
        return format!("L'estensione «{}» è disabilitata.", request.extension_id);
    }
    if let Some(error) = &extension.error {
        return error.clone();
    }
    let Some(definition) = extension
        .manifest
        .commands
        .iter()
        .find(|entry| entry.name == request.command)
    else {
        return format!(
            "Comando «{}» non trovato nell'estensione «{}».",
            request.command, request.extension_id
        );
    };
    let Some(script) = &extension.script else {
        return "Script dell'estensione mancante.".to_owned();
    };
    let seconds = definition
        .timeout
        .or(extension.manifest.timeout)
        .unwrap_or(config.timeout)
        .clamp(
            crate::extensions::MIN_TIMEOUT,
            crate::extensions::MAX_TIMEOUT,
        );
    let output = crate::extensions::run_extension(
        script,
        &extension.dir,
        &definition.name,
        &request.query,
        Duration::from_secs(seconds),
        crate::launcher::current_platform(),
    );
    let parsed = crate::extensions::interpret_output(&output, seconds);
    extension_reply_text(&definition.title, &parsed)
}

// ---------------------------------------------------------------- avvio

struct Args {
    image: Option<String>,
    question: String,
    config: std::path::PathBuf,
    opaque: bool,
    ask_now: bool,
    capture: bool,
    voice: bool,
    conversation: bool,
    small: bool,
}

impl Args {
    fn parse() -> Self {
        Self::parse_from(std::env::args().skip(1))
    }

    fn parse_from<I>(items: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut args = Self {
            image: None,
            question: String::new(),
            config: crate::api::config_path(),
            opaque: false,
            ask_now: false,
            capture: false,
            voice: false,
            conversation: false,
            small: false,
        };
        let mut items = items.into_iter();
        while let Some(flag) = items.next() {
            match flag.as_str() {
                "--image" => args.image = items.next(),
                "--question" => args.question = items.next().unwrap_or_default(),
                "--config" => {
                    if let Some(path) = items.next() {
                        args.config = std::path::PathBuf::from(path);
                    }
                }
                "--ask" => args.ask_now = true,
                "--capture" => args.capture = true,
                "--voice" => {
                    args.voice = true;
                    args.conversation = true;
                }
                // Conversazione continuata: usata quando la domanda arriva
                // dalla voce con la parola di attivazione.
                "--conversation" => args.conversation = true,
                "--small-window" => args.small = true,
                "--opaque" => args.opaque = true,
                _ => {}
            }
        }
        args
    }
}

fn human_size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.0} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn load_texture(ctx: &egui::Context, path: &str) -> Option<(egui::TextureHandle, (u32, u32))> {
    let image = image::open(path).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    let size = [width as usize, height as usize];
    let pixels = image.into_raw();
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
    let handle = ctx.load_texture("allegato", color_image, egui::TextureOptions::LINEAR);
    Some((handle, (width, height)))
}

/// Legge il testo ad alta voce usando il TTS locale di Windows (SAPI).
/// Nessuna finestra: PowerShell gira nascosto e si chiude dopo la frase.
fn speak_text(text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let text = text.to_owned();
    #[cfg(windows)]
    {
        std::thread::spawn(move || {
            use std::os::windows::process::CommandExt;
            // Sceglie una voce italiana migliore (Elsa/Isabella) se presente,
            // poi regola ritmo e volume. Il testo arriva dalla variabile d'ambiente
            // per evitare problemi di virgolette nella riga di comando.
            let script = r#"
                Add-Type -AssemblyName System.Speech
                $s = New-Object System.Speech.Synthesis.SpeechSynthesizer
                $preferred = @('Elsa', 'Isabella')
                $voice = $null
                foreach ($name in $preferred) {
                    $match = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Name -like "*$name*" } | Select-Object -First 1
                    if ($match) { $voice = $match.VoiceInfo.Name; break }
                }
                if (-not $voice) {
                    $match = $s.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -like 'it*' } | Select-Object -First 1
                    if ($match) { $voice = $match.VoiceInfo.Name }
                }
                if ($voice) { $s.SelectVoice($voice) }
                $s.Rate = 1
                $s.Volume = 100
                $s.Speak($env:NOKK_TTS_TEXT)
                $s.Dispose()
            "#;
            let _ = std::process::Command::new("powershell")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .env("NOKK_TTS_TEXT", &text)
                .creation_flags(0x0800_0000)
                .status();
        });
    }
    #[cfg(not(windows))]
    {
        let _ = text;
    }
}

impl AskApp {
    fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Self {
        let root = std::fs::read_to_string(&args.config)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or(serde_json::Value::Null);
        let small = args.small;
        let small_cfg = crate::small::SmallWindowConfig::from_root(&root);
        let audio_enabled = small_cfg.audio;
        let palette = if small {
            Palette::from_dock(&root)
        } else {
            Palette::nokk()
        };
        let text = palette.text;
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = Vec2::new(10.0, 10.0);
            style.spacing.button_padding = Vec2::new(10.0, 6.0);
            style.visuals.override_text_color = Some(if small {
                text
            } else {
                Color32::from_rgb(0xf5, 0xf5, 0xf7)
            });
            style.visuals.selection.bg_fill = Color32::from_rgb(0x2a, 0x2a, 0x30);
            style.visuals.panel_fill = Color32::TRANSPARENT;
        });
        cc.egui_ctx
            .set_pixels_per_point(crate::native::scale_factor());
        cc.egui_ctx.tessellation_options_mut(|options| {
            options.feathering = true;
            options.feathering_size_in_pixels = 1.0;
        });
        let api = ApiConfig::from_value(&root);
        let voice_cfg = crate::voice::VoiceConfig::from_value(&root);
        let (attachment, image) = match args.image.as_deref() {
            Some(path) => {
                let detail = std::fs::metadata(path)
                    .map(|meta| format!("{} · {}", crate::api::mime_for(path).rsplit('/').next().unwrap_or("PNG").to_uppercase(), human_size(meta.len())))
                    .unwrap_or_else(|_| "immagine".to_owned());
                let detail = match load_texture(&cc.egui_ctx, path) {
                    Some((_, (width, height))) => format!("{detail} · {width}\u{00d7}{height}"),
                    None => "immagine non leggibile".to_owned(),
                };
                let loaded = crate::api::image_from_file(path).ok();
                (
                    Some(Attachment {
                        title: "Screenshot".to_owned(),
                        detail,
                        texture: load_texture(&cc.egui_ctx, path).map(|(texture, _)| texture),
                    }),
                    loaded,
                )
            }
            None => (None, None),
        };

        let fallback = crate::fallback::FallbackConfig::from_value(&root);
        let status = if api.configured() {
            "Pronto.".to_owned()
        } else if fallback.configured() {
            "Pronto (NOKK di riserva).".to_owned()
        } else if !api.has_any_key() {
            format!(
                "Chiave API mancante: aggiungila in {} (nokk.api_key o nokk.main_api_key).",
                args.config.display()
            )
        } else {
            "Indica l'indirizzo di NOKK in dock.json.".to_owned()
        };

        let capture_auto = args.capture && attachment.is_none();
        let warm = crate::power::WarmLease::start(&api, &voice_cfg, "conversation");
        Self {
            palette,
            api,
            voice_cfg,
            question: args.question,
            status,
            attachment,
            image,
            conversation: Vec::new(),
            history: Vec::new(),
            worker: None,
            pending: None,
            streaming: None,
            busy: false,
            copied: false,
            audio_enabled,
            auto_ask: args.ask_now,
            capture: None,
            capturing: false,
            capture_auto,
            voice_auto: args.voice,
            voice: None,
            conversation_mode: args.conversation,
            follow_up: false,
            idle_deadline: None,
            has_reply: false,
            input_focused: false,
            typing_paused: false,
            approval: None,
            desktop_running: false,
            config_path: args.config.clone(),
            small,
            small_cfg,
            small_checked: Instant::now(),
            small_theme: root.get("theme").cloned().unwrap_or(serde_json::Value::Null),
            _warm: warm,
            fallback_limiter: std::sync::Arc::new(crate::fallback::RateLimiter::default()),
            fallback_pending: false,
        }
    }

    fn answer_text(&self) -> String {
        self.conversation
            .iter()
            .filter(|exchange| !exchange.error)
            .map(|exchange| exchange.answer.clone())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Parte con la richiesta: la rete vive su un thread, l'interfaccia aspetta.
    fn submit(&mut self, ctx: &egui::Context) {
        let text = self.question.trim().to_owned();
        if self.busy {
            return;
        }
        if text.is_empty() {
            self.status = "Scrivi una domanda prima di inviare.".to_owned();
            return;
        }
        // Il controllo del desktop vive nella dock: questi comandi funzionano
        // anche senza server NOKK e non passano dall'API.
        if let Some(request) = crate::desktop::parse(&text) {
            self.submit_desktop(ctx, text, request);
            return;
        }
        // Anche i comandi delle estensioni installate girano in locale:
        // «accordatore aiuto», «accorda il violino».
        if let Some(request) = extension_command_for(&text, &self.config_path) {
            self.start_extension_job(ctx, text, request);
            return;
        }
        let fallback = fallback_config(&self.config_path);
        if !self.api.configured() && !fallback.configured() {
            self.status = if !self.api.has_any_key() && fallback.api_key.is_empty() {
                "Chiave OpenRouter mancante: inseriscila in Impostazioni -> NOKK di riserva -> Chiave OpenRouter (non in API di NOKK).".to_owned()
            } else if !self.api.has_any_key() {
                "Chiave API NOKK mancante: creala in Impostazioni -> API (oppure usa solo NOKK di riserva).".to_owned()
            } else {
                "Indica l'indirizzo di NOKK in dock.json.".to_owned()
            };
            return;
        }
        // Se stava ascoltando, la registrazione si ferma subito e il microfono
        // si libera: da qui in poi conta solo il testo inviato.
        if self.voice.take().is_some() {
            crate::voice::notify_settings_changed();
        }
        self.idle_deadline = None;
        self.typing_paused = false;
        let api = self.api.clone();
        let limiter = self.fallback_limiter.clone();
        let image = self.image.take();
        let history = self.history.clone();
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.busy = true;
        self.pending = Some(text.clone());
        self.streaming = None;
        self.attachment = None;
        self.question.clear();
        self.follow_up = false;
        self.idle_deadline = None;
        self.voice = None;
        self.fallback_pending = false;
        self.status = "NOKK sta pensando…".to_owned();
        let repaint = ctx.clone();
        let painter = ctx.clone();
        let events = tx.clone();
        std::thread::spawn(move || {
            let emit = |event: AskEvent| {
                let _ = events.send(event);
                painter.request_repaint();
            };
            let outcome = if !api.configured() {
                // Solo NOKK di riserva: non c'è server NOKK configurato.
                emit(AskEvent::Status("Uso NOKK di riserva…".to_owned()));
                crate::fallback::ask(&fallback, &text, &history, &limiter)
                    .map(|reply| (reply, true))
            } else {
                match crate::api::ask_ex(&api, &text, image.as_ref(), &history, &emit) {
                    Ok(reply) => Ok((reply, false)),
                    Err(error) if should_fallback(error.is_unreachable(), &fallback) => {
                        emit(AskEvent::Status(
                            "NOKK non risponde: uso NOKK di riserva…".to_owned(),
                        ));
                        crate::fallback::ask(&fallback, &text, &history, &limiter)
                            .map(|reply| (reply, true))
                    }
                    Err(error) => Err(error.message()),
                }
            };
            match outcome {
                Ok((reply, from_fallback)) => {
                    if from_fallback {
                        let _ = tx.send(AskEvent::Fallback);
                    }
                    let _ = tx.send(AskEvent::Reply(reply));
                }
                Err(message) => {
                    let _ = tx.send(AskEvent::Error(message));
                }
            }
            repaint.request_repaint();
        });
    }

    /// Svuota la coda degli eventi arrivati dal thread della richiesta.
    fn pump(&mut self) {
        let Some(rx) = &self.worker else { return };
        loop {
            match rx.try_recv() {
                Ok(AskEvent::Status(text)) => self.status = text,
                Ok(AskEvent::Partial(text)) => {
                    self.status = format!("NOKK sta scrivendo… {} caratteri", text.chars().count());
                    self.streaming = Some(text);
                }
                Ok(AskEvent::Fallback) => {
                    self.fallback_pending = true;
                }
                Ok(AskEvent::Reply(text)) => {
                    let question = self.pending.take().unwrap_or_default();
                    let fallback = std::mem::take(&mut self.fallback_pending);
                    self.history.push(("user".to_owned(), question.clone()));
                    self.history.push(("assistant".to_owned(), text.clone()));
                    self.history = self.history.split_off(self.history.len().saturating_sub(12));
                    let answer = if self.small {
                        crate::small::compact_text(&text, self.small_cfg.answer_limit())
                    } else {
                        text.clone()
                    };
                    self.conversation.push(Exchange {
                        question,
                        answer: answer.clone(),
                        error: false,
                        fallback,
                    });
                    self.streaming = None;
                    self.busy = false;
                    self.has_reply = true;
                    if crate::small::should_speak(self.audio_enabled, &answer) {
                        speak_text(&answer);
                    }
                    self.idle_deadline = None;
                    self.follow_up = self.conversation_mode;
                    self.approval = None;
                    self.desktop_running = false;
                    self.status = if fallback {
                        "Risposta pronta (NOKK di riserva).".to_owned()
                    } else {
                        "Risposta pronta.".to_owned()
                    };
                }
                Ok(AskEvent::Error(message)) => {
                    let question = self.pending.take().unwrap_or_default();
                    self.fallback_pending = false;
                    self.conversation.push(Exchange {
                        question,
                        answer: message,
                        error: true,
                        fallback: false,
                    });
                    self.streaming = None;
                    self.busy = false;
                    self.idle_deadline = None;
                    self.follow_up = self.conversation_mode;
                    self.approval = None;
                    self.desktop_running = false;
                    self.status = "Richiesta non riuscita.".to_owned();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.fallback_pending = false;
                    self.busy = false;
                    self.desktop_running = false;
                    self.approval = None;
                    break;
                }
            }
        }
    }

    /// Controllo del desktop: legge le impostazioni e decide se rifiutare,
    /// chiedere conferma o eseguire subito. Nessuna azione salta questo passo.
    fn submit_desktop(
        &mut self,
        ctx: &egui::Context,
        question: String,
        request: crate::desktop::Request,
    ) {
        if self.voice.take().is_some() {
            crate::voice::notify_settings_changed();
        }
        self.idle_deadline = None;
        self.typing_paused = false;
        self.question.clear();
        self.streaming = None;
        let mode = crate::desktop::DesktopMode::from_file(&self.config_path);
        match crate::desktop::gate(mode, request) {
            crate::desktop::Gate::Refused(reason) => {
                crate::desktop::log_refused(&self.config_path, "Comando desktop", &reason);
                self.conversation.push(Exchange {
                    question,
                    answer: reason.clone(),
                    error: true,
                    fallback: false,
                });
                self.has_reply = true;
                self.follow_up = self.conversation_mode;
                self.approval = None;
                self.busy = false;
                self.status = reason;
            }
            crate::desktop::Gate::Confirm(request) => {
                let summary = request.summary.clone();
                self.pending = Some(question.clone());
                self.approval = Some(ApprovalCard {
                    question,
                    request,
                    summary,
                    state: ApprovalState::Waiting,
                });
                self.busy = true;
                self.status = "La dock chiede conferma prima di agire sul desktop.".to_owned();
            }
            crate::desktop::Gate::Run(request) => {
                self.start_desktop_job(ctx, question, request);
            }
        }
    }

    /// Avvia l'azione sul desktop su un thread: l'interfaccia resta viva e il
    /// pulsante «Ferma» può interromperla.
    fn start_desktop_job(
        &mut self,
        ctx: &egui::Context,
        question: String,
        request: crate::desktop::Request,
    ) {
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.busy = true;
        self.desktop_running = true;
        self.pending = Some(question);
        self.streaming = None;
        self.attachment = None;
        self.approval = None;
        self.follow_up = false;
        self.idle_deadline = None;
        self.voice = None;
        self.status = "Eseguo l'azione sul desktop…".to_owned();
        let config_path = self.config_path.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(AskEvent::Status("Eseguo l'azione sul desktop…".to_owned()));
            match crate::desktop::execute(&request, &config_path) {
                Ok(message) => {
                    let _ = tx.send(AskEvent::Reply(message));
                }
                Err(message) => {
                    let _ = tx.send(AskEvent::Error(message));
                }
            }
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(80));
    }

    /// Esegue un comando di estensione chiesto a NOKK: lo script gira su un
    /// thread, la finestra resta viva e alla fine mostra l'output.
    fn start_extension_job(
        &mut self,
        ctx: &egui::Context,
        question: String,
        request: ExtensionRequest,
    ) {
        if self.voice.take().is_some() {
            crate::voice::notify_settings_changed();
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.busy = true;
        self.desktop_running = false;
        self.pending = Some(question);
        self.streaming = None;
        self.attachment = None;
        self.approval = None;
        self.follow_up = false;
        self.idle_deadline = None;
        self.fallback_pending = false;
        self.status = "Eseguo il comando dell'estensione…".to_owned();
        let config_path = self.config_path.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(AskEvent::Status(
                "Eseguo il comando dell'estensione…".to_owned(),
            ));
            let reply = run_extension_request(&request, &config_path);
            let _ = tx.send(AskEvent::Reply(reply));
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(80));
    }

    /// Risposta (sì/no) alla richiesta di conferma locale.
    fn respond_approval(&mut self, ctx: &egui::Context, approved: bool) {
        let Some(card) = self.approval.as_ref() else {
            return;
        };
        if !matches!(card.state, ApprovalState::Waiting | ApprovalState::Failed(_)) {
            return;
        }
        if approved {
            let question = card.question.clone();
            let request = card.request.clone();
            if let Some(card) = self.approval.as_mut() {
                card.state = ApprovalState::Sending;
            }
            self.start_desktop_job(ctx, question, request);
        } else {
            let summary = card.summary.clone();
            let question = card.question.clone();
            if let Some(card) = self.approval.as_mut() {
                card.state = ApprovalState::Done(false);
            }
            self.pending = None;
            self.busy = false;
            let answer = format!("Rifiutato: nessuna azione sul desktop ({summary}).");
            crate::desktop::log_refused(&self.config_path, &summary, "Rifiutato dall'utente.");
            self.conversation.push(Exchange {
                question,
                answer: answer.clone(),
                error: false,
                fallback: false,
            });
            self.has_reply = true;
            self.follow_up = self.conversation_mode;
            self.status = answer;
        }
    }

    /// Fa sparire la finestra, scatta lo schermo e riappare con l'allegato.
    /// Il lavoro gira su un thread: l'interfaccia non si blocca mai.
    fn start_capture(&mut self, ctx: &egui::Context) {
        if self.capturing {
            return;
        }
        self.capturing = true;
        self.status = "Cattura dello schermo\u{2026}".to_owned();
        // Senza questo lo scatto conterrebbe la finestra stessa.
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        let (tx, rx) = mpsc::channel();
        self.capture = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(320));
            let _ = tx.send(crate::capture::capture());
            repaint.request_repaint();
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }

    /// Ritira lo scatto quando il thread della cattura ha finito.
    fn pump_capture(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.capture else {
            return;
        };
        let outcome = match rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
                None
            }
            Err(TryRecvError::Disconnected) => Some(Err("Cattura interrotta.".to_owned())),
        };
        let Some(outcome) = outcome else {
            return;
        };
        self.capture = None;
        self.capturing = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        match outcome {
            Ok(shot) => self.attach_shot(ctx, shot),
            Err(message) => self.status = message,
        }
    }

    /// Aspetta che l'utente parli (fino a `wait_secs`), poi trascrive e manda
    /// il testo a NOKK. Tutto gira su un thread, l'interfaccia resta reattiva.
    fn listen(&mut self, ctx: &egui::Context, wait_secs: f32) {
        if self.busy || self.voice.is_some() {
            return;
        }
        let api = self.api.clone();
        let voice_cfg = self.voice_cfg.clone();
        let (tx, rx) = mpsc::channel();
        self.voice = Some(rx);
        self.status = if self.has_reply {
            "Serve altro? Ti ascolto\u{2026}".to_owned()
        } else {
            "Ti ascolto\u{2026} parla ora.".to_owned()
        };
        let epoch = crate::voice::settings_epoch();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let outcome = crate::voice::record_wav_cancellable(
                wait_secs,
                20.0,
                &voice_cfg.mic,
                crate::voice::SPEECH_LEVEL,
                epoch,
            )
            .and_then(|wav| crate::voice::transcribe_with(&api, &voice_cfg, &wav));
            let _ = tx.send(outcome);
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    /// Inizia ad ascoltare la prossima battuta. In conversazione il silenzio
    /// oltre i 10 secondi chiude la finestra.
    fn begin_listening(&mut self, ctx: &egui::Context) {
        if self.busy || self.voice.is_some() {
            return;
        }
        if self.conversation_mode {
            self.idle_deadline = Some(Instant::now() + CONVERSATION_TIMEOUT);
            self.listen(ctx, CONVERSATION_TIMEOUT.as_secs_f32());
        } else {
            self.listen(ctx, 7.0);
        }
    }

    /// Nessuna voce sentita: in conversazione si resta in ascolto fino alla
    /// scadenza dei 10 secondi, poi la finestra si chiude.
    fn voice_idle(&mut self, ctx: &egui::Context) {
        if !self.conversation_mode {
            self.status = "Non ho sentito nulla. Riprova.".to_owned();
            return;
        }
        match self.idle_deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.listen(ctx, remaining.as_secs_f32());
                }
            }
            None => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Dopo una risposta continua ad ascoltare («Serve altro?») e chiude la
    /// finestra se non arriva un altro input entro 10 secondi.
    fn conversation_tick(&mut self, ctx: &egui::Context) {
        if !self.conversation_mode {
            return;
        }
        // La chiusura a 10 secondi vale solo per la conversazione a voce: se
        // Jenny sta scrivendo, la finestra resta aperta e il microfono si libera.
        if typing_pauses_close(&self.question, self.input_focused) {
            if self.voice.take().is_some() {
                crate::voice::notify_settings_changed();
            }
            self.idle_deadline = None;
            self.typing_paused = true;
            if !self.busy {
                self.status = "Scrivi la domanda e premi Invio.".to_owned();
            }
            return;
        }
        if self.typing_paused {
            self.typing_paused = false;
            if self.has_reply && !self.busy {
                // Scrittura finita: riparte il conto alla rovescia di 10 secondi.
                self.follow_up = true;
            }
        }
        if self.follow_up
            && !self.busy
            && self.voice.is_none()
            && !self.capturing
            && self.capture.is_none()
        {
            self.follow_up = false;
            self.begin_listening(ctx);
        }
        let Some(deadline) = self.idle_deadline else {
            return;
        };
        if self.busy {
            return;
        }
        if self.voice.is_none() && !self.capturing && self.capture.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.listen(ctx, remaining.as_secs_f32());
        }
        if self.voice.is_some() {
            let secs = remaining_secs(deadline);
            let prefix = if self.has_reply {
                "Serve altro? Ti ascolto\u{2026}"
            } else {
                "Ti ascolto\u{2026} parla ora."
            };
            self.status = format!("{prefix} (chiusura tra {secs} s se non parli)");
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Ritira il testo arrivato dal thread della voce e lo manda a NOKK.
    fn pump_voice(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.voice else {
            return;
        };
        let outcome = match rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(120));
                None
            }
            Err(TryRecvError::Disconnected) => Some(Err("Registrazione interrotta.".to_owned())),
        };
        let Some(outcome) = outcome else {
            return;
        };
        self.voice = None;
        match outcome {
            Ok(text) if !text.trim().is_empty() => {
                self.question = text.trim().to_owned();
                self.status = "Trascritto: mando a NOKK\u{2026}".to_owned();
                self.submit(ctx);
            }
            Ok(_) => self.voice_idle(ctx),
            Err(message) if message.starts_with("Non ho sentito") => self.voice_idle(ctx),
            Err(message) => {
                self.follow_up = false;
                self.idle_deadline = None;
                self.status = message;
            }
        }
    }

    fn attach_shot(&mut self, ctx: &egui::Context, shot: crate::capture::Shot) {
        let detail = format!(
            "PNG \u{00b7} {} \u{00b7} {}\u{00d7}{}",
            human_size(shot.bytes.len() as u64),
            shot.width,
            shot.height
        );
        let handle = texture_from_rgba(ctx, &shot.rgba, shot.width, shot.height);
        self.image = Some(ImageData {
            name: "screenshot.png".to_owned(),
            mime_type: "image/png".to_owned(),
            data: base64::engine::general_purpose::STANDARD.encode(&shot.bytes),
        });
        self.attachment = Some(Attachment {
            title: "Screenshot dello schermo".to_owned(),
            detail,
            texture: handle,
        });
        self.status = "Screenshot allegato: scrivi la domanda e premi Invia.".to_owned();
    }
}

/// Texture dell'anteprima a partire dai pixel dello scatto.
fn texture_from_rgba(
    ctx: &egui::Context,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Option<egui::TextureHandle> {
    if rgba.is_empty() || width == 0 || height == 0 {
        return None;
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba);
    Some(ctx.load_texture("allegato", image, egui::TextureOptions::LINEAR))
}

pub fn run() -> eframe::Result {
    let args = Args::parse();
    if args.small {
        return run_small(args);
    }
    let opaque = args.opaque;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([740.0, 620.0])
            .with_min_inner_size([560.0, 420.0])
            // Niente barra del titolo: lo sfondo trasparente lascia vedere gli
            // angoli arrotondati del pannello invece di un rettangolo nero.
            .with_decorations(false)
            .with_transparent(!opaque),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Chiedi a NOKK",
        options,
        Box::new(move |cc| Ok(Box::new(AskApp::new(cc, args)))),
    )
}

/// Finestra piccola in basso: senza cornice, sempre sopra, non prende il
/// fuoco all'apertura e non lo toglie agli altri programmi.
fn run_small(args: Args) -> eframe::Result {
    let root = std::fs::read_to_string(&args.config)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or(serde_json::Value::Null);
    let cfg = crate::small::SmallWindowConfig::from_root(&root);
    let size = cfg.size.dimensions();
    let start = crate::native::small_initial_position(cfg.position, size, SMALL_GAP);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([size.x, size.y])
            .with_decorations(false)
            .with_transparent(!args.opaque)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_active(false)
            .with_position(egui::pos2(start[0], start[1])),
        centered: false,
        ..Default::default()
    };
    eframe::run_native(
        "NOKK",
        options,
        Box::new(move |cc| Ok(Box::new(AskApp::new(cc, args)))),
    )
}

// ---------------------------------------------------------------- interfaccia

impl eframe::App for AskApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Anche questa finestra sta senza cornice né ombra di sistema.
        crate::native::quiet_frame(frame);
        ctx.set_pixels_per_point(crate::native::window_scale_factor(frame));
        if self.small {
            self.refresh_small(&ctx);
            crate::native::small_window(
                frame,
                self.small_cfg.position,
                SMALL_GAP * ctx.pixels_per_point(),
            );
        }
        self.pump();
        self.pump_capture(&ctx);
        self.pump_voice(&ctx);
        if self.voice_auto {
            self.voice_auto = false;
            self.begin_listening(&ctx);
        }
        if self.capture_auto {
            self.capture_auto = false;
            self.start_capture(&ctx);
        }
        if self.auto_ask {
            self.auto_ask = false;
            if !self.question.trim().is_empty() {
                self.submit(&ctx);
            }
        }
        self.conversation_tick(&ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.small {
            let outer = ui.max_rect();
            let panel = outer.shrink(SMALL_MARGIN);
            crate::native::clip_rounded(frame, &ctx, outer, panel, 18.0, false);
            self.small_ui(ui, &ctx);
            return;
        }

        let outer = ui.max_rect();
        let panel = outer.shrink(8.0);
        crate::native::clip_rounded(frame, &ctx, outer, panel, 22.0, false);
        ui.painter()
            .rect_filled(panel, CornerRadius::same(22), self.palette.panel);
        ui.painter().rect_stroke(
            panel,
            CornerRadius::same(22),
            Stroke::new(1.0, self.palette.border),
            egui::StrokeKind::Inside,
        );

        // Senza barra del titolo ci si sposta afferrando il pannello; i widget
        // creati dopo hanno la precedenza, quindi vale solo sulle zone vuote.
        let grip = ui.interact(panel, ui.scope_id().with("trascina"), egui::Sense::drag());
        if grip.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if grip.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(panel.shrink2(Vec2::new(22.0, 20.0)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        self.body(&mut content, &ctx);
    }
}

impl AskApp {
    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.search_bar(ui, ctx);
        self.section(ui, "ALLEGATI");
        self.attachment_card(ui, &ctx);
        self.section(ui, "CONVERSAZIONE");
        self.conversation(ui, ctx);
        self.footer(ui);
    }

    fn section(&self, ui: &mut egui::Ui, text: &str) {
        ui.add_space(12.0);
        ui.label(
            RichText::new(text)
                .size(10.0)
                .color(self.palette.muted)
                .strong(),
        );
        ui.add_space(2.0);
    }

    fn search_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let height = 48.0;
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(15), self.palette.soft);
        painter.rect_stroke(
            rect,
            CornerRadius::same(15),
            Stroke::new(1.0, self.palette.border),
            egui::StrokeKind::Inside,
        );

        // Lente disegnata a mano: cerchio + manico.
        let lens = egui::pos2(rect.left() + 24.0, rect.center().y);
        painter.circle_stroke(lens, 7.5, Stroke::new(1.7, self.palette.muted));
        painter.line_segment(
            [lens + Vec2::new(5.4, 5.4), lens + Vec2::new(10.6, 10.6)],
            Stroke::new(1.7, self.palette.muted),
        );

        let close_rect = chip_rect(rect.right() - 10.0, 32.0, rect.center().y);
        let send_rect = chip_rect(close_rect.left() - 8.0, 74.0, rect.center().y);

        let mut field = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    egui::pos2(rect.left() + 44.0, rect.top() + 6.0),
                    egui::pos2(send_rect.left() - 12.0, rect.bottom() - 6.0),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let edit = egui::TextEdit::singleline(&mut self.question)
            .frame(egui::Frame::NONE)
            .font(FontId::proportional(16.0))
            .text_color(self.palette.text)
            .hint_text(
                RichText::new("Chiedi qualcosa a NOKK\u{2026}")
                    .size(15.0)
                    .color(self.palette.muted),
            )
            .desired_width(f32::INFINITY);
        let edit_response = field.add(edit);
        let enter = edit_response.lost_focus() && field.input(|i| i.key_pressed(egui::Key::Enter));
        self.input_focused = edit_response.has_focus();

        let mut send = enter;
        if pill(ui, close_rect, "\u{00d7}", false, &self.palette).clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if pill(ui, send_rect, "Invia", true, &self.palette).clicked() {
            send = true;
        }
        if send {
            if edit_response.has_focus() {
                ctx.memory_mut(|memory| memory.surrender_focus(edit_response.id));
            }
            self.input_focused = false;
            self.submit(ctx);
        }
    }

    fn attachment_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 84.0),
            egui::Sense::hover(),
        );
        ui.painter()
            .rect_filled(rect, CornerRadius::same(14), self.palette.soft);

        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(14.0, 12.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );

        let mut removed = false;
        match &self.attachment {
            Some(attachment) => {
                if let Some(texture) = &attachment.texture {
                    row.add(
                        egui::Image::new(egui::load::SizedTexture::new(
                            texture.id(),
                            Vec2::new(96.0, 60.0),
                        ))
                        .corner_radius(CornerRadius::same(10)),
                    );
                    row.add_space(4.0);
                }
                row.vertical(|ui| {
                    ui.label(
                        RichText::new(&attachment.title)
                            .size(14.5)
                            .color(self.palette.text)
                            .strong(),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(&attachment.detail)
                            .size(11.5)
                            .color(self.palette.muted),
                    );
                });
            }
            None => {
                row.label(
                    RichText::new("Nessun allegato")
                        .size(13.5)
                        .color(self.palette.text),
                );
            }
        }

        // Il pulsante cattura vive nella sua area: prima si disegna il chip e
        // solo dopo si guarda il clic, così non lo copre nessun altro widget.
        let mut shoot = false;
        if self.attachment.is_some() {
            let remove = chip_rect(rect.right() - 14.0, 84.0, rect.center().y);
            if pill(&mut row, remove, "Rimuovi", false, &self.palette).clicked() {
                removed = true;
            }
            let again = chip_rect(remove.left() - 8.0, 88.0, rect.center().y);
            if pill(&mut row, again, "Riprendi", false, &self.palette).clicked() {
                shoot = true;
            }
        } else {
            let capture = chip_rect(rect.right() - 14.0, 140.0, rect.center().y);
            let label = if self.capturing {
                "Cattura\u{2026}"
            } else {
                "Cattura schermo"
            };
            if pill(&mut row, capture, label, true, &self.palette).clicked() {
                shoot = true;
            }
        }
        if removed {
            self.attachment = None;
            self.image = None;
            self.status = "Allegato rimosso.".to_owned();
        }
        if shoot {
            self.start_capture(ctx);
        }
    }

    fn conversation(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let height = (ui.available_height() - 52.0).max(110.0);
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            egui::Sense::hover(),
        );
        let mut area = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let mut approval_choice: Option<bool> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut area, |ui| {
                if self.conversation.is_empty() && self.pending.is_none() {
                    let intro = match &self.attachment {
                        Some(_) => {
                            "Screenshot allegato: scrivi cosa vuoi sapere e premi Invia. \
                             Senza domanda parte la richiesta predefinita."
                        }
                        None => "Scrivi una domanda e premi Invio: la risposta compare qui. Con «Cattura schermo» alleghi lo scatto.",
                    };
                    ui.label(RichText::new(intro).size(13.5).color(self.palette.muted));
                    return;
                }
                for exchange in &self.conversation {
                    label_muted(ui, "Tu", &self.palette);
                    ui.add_space(4.0);
                    egui::Frame::NONE
                        .fill(self.palette.soft)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&exchange.question)
                                    .size(14.0)
                                    .color(self.palette.text),
                            );
                        });
                    ui.add_space(12.0);
                    label_muted(
                        ui,
                        if exchange.fallback {
                            "NOKK DI RISERVA"
                        } else {
                            "NOKK"
                        },
                        &self.palette,
                    );
                    ui.add_space(4.0);
                    let color = if exchange.error {
                        self.palette.danger
                    } else {
                        self.palette.text
                    };
                    ui.label(RichText::new(&exchange.answer).size(14.0).color(color));
                    ui.add_space(16.0);
                }
                // Domanda già inviata, risposta non ancora arrivata.
                if let Some(pending) = &self.pending {
                    label_muted(ui, "Tu", &self.palette);
                    ui.add_space(4.0);
                    egui::Frame::NONE
                        .fill(self.palette.soft)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.label(RichText::new(pending).size(14.0).color(self.palette.text));
                        });
                    ui.add_space(12.0);
                    label_muted(
                        ui,
                        if self.fallback_pending {
                            "NOKK DI RISERVA"
                        } else {
                            "NOKK"
                        },
                        &self.palette,
                    );
                    ui.add_space(4.0);
                    match &self.streaming {
                        Some(text) => {
                            ui.label(RichText::new(text).size(14.0).color(self.palette.text));
                        }
                        None => {
                            ui.label(
                                RichText::new("Sta pensando\u{2026}")
                                    .size(13.5)
                                    .color(self.palette.muted),
                            );
                        }
                    }
                    ui.add_space(16.0);
                }
                // Conferma prima di un'azione sul desktop (modalità «chiedi prima»).
                if let Some(approval) = &self.approval {
                    ui.add_space(4.0);
                    let card = egui::Frame::NONE
                        .fill(self.palette.soft)
                        .stroke(Stroke::new(1.0, self.palette.border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("CONTROLLO DEL DESKTOP")
                                    .size(10.0)
                                    .color(self.palette.muted)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            match &approval.state {
                                ApprovalState::Waiting | ApprovalState::Failed(_) => {
                                    ui.label(
                                        RichText::new(
                                            "La dock chiede conferma prima di eseguire un'azione sul desktop:",
                                        )
                                        .size(13.5)
                                        .color(self.palette.text),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(&approval.summary)
                                            .size(14.5)
                                            .color(self.palette.text)
                                            .strong(),
                                    );
                                    if let ApprovalState::Failed(message) = &approval.state {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "Azione non eseguita: {message}"
                                            ))
                                            .size(11.5)
                                            .color(self.palette.danger),
                                        );
                                    }
                                    ui.add_space(8.0);
                                    let (row, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 32.0),
                                        egui::Sense::hover(),
                                    );
                                    let no_rect =
                                        chip_rect(row.left() + 78.0, 78.0, row.center().y);
                                    let yes_rect = Rect::from_min_size(
                                        egui::pos2(no_rect.right() + 8.0, no_rect.top()),
                                        Vec2::new(118.0, 30.0),
                                    );
                                    if pill(ui, no_rect, "No", false, &self.palette).clicked() {
                                        approval_choice = Some(false);
                                    }
                                    if pill(ui, yes_rect, "Sì, procedi", true, &self.palette)
                                        .clicked()
                                    {
                                        approval_choice = Some(true);
                                    }
                                }
                                ApprovalState::Sending => {
                                    ui.label(
                                        RichText::new("Eseguo l'azione\u{2026}")
                                            .size(13.5)
                                            .color(self.palette.text),
                                    );
                                }
                                ApprovalState::Done(true) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "Confermato. Eseguo: {}",
                                            approval.summary
                                        ))
                                        .size(13.5)
                                        .color(self.palette.text),
                                    );
                                }
                                ApprovalState::Done(false) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "Rifiutato. Nessuna azione sul desktop: {}",
                                            approval.summary
                                        ))
                                        .size(13.5)
                                        .color(self.palette.text),
                                    );
                                }
                            }
                        });
                    // La conferma deve stare sotto gli occhi, anche dopo una
                    // conversazione lunga: si scorre fino ai pulsanti.
                    if matches!(
                        approval.state,
                        ApprovalState::Waiting | ApprovalState::Failed(_)
                    ) {
                        ui.scroll_to_rect(card.response.rect, Some(egui::Align::Max));
                    }
                }
            });
        if let Some(choice) = approval_choice {
            self.respond_approval(ctx, choice);
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let (line, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 1.0),
            egui::Sense::hover(),
        );
        ui.painter()
            .rect_filled(line, CornerRadius::ZERO, self.palette.border);
        ui.add_space(10.0);

        let (row_rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 32.0),
            egui::Sense::hover(),
        );
        ui.painter().text(
            egui::pos2(row_rect.left(), row_rect.center().y),
            Align2::LEFT_CENTER,
            &self.status,
            FontId::proportional(12.0),
            self.palette.muted,
        );

        let chip = chip_rect(row_rect.right(), 116.0, row_rect.center().y);
        let label = if self.copied {
            "Copiato"
        } else {
            "Copia risposta"
        };
        if pill(ui, chip, label, false, &self.palette).clicked() {
            let ctx = ui.ctx().clone();
            self.copy_answer(&ctx);
        }
        if self.desktop_running {
            let stop = Rect::from_min_size(
                egui::pos2(chip.left() - 8.0 - 70.0, chip.top()),
                Vec2::new(70.0, chip.height()),
            );
            if pill(ui, stop, "Ferma", false, &self.palette).clicked() {
                crate::desktop::request_stop(&self.config_path);
                self.status = "Arresto richiesto: l'azione si ferma subito.".to_owned();
            }
        }
    }

    /// Copia l'ultima risposta negli appunti. Su Windows si usa l'API di
    /// sistema, che funziona anche senza fuoco (finestra piccola).
    fn copy_answer(&mut self, ctx: &egui::Context) {
        let text = self.answer_text();
        if text.is_empty() {
            self.status = "Nessuna risposta da copiare.".to_owned();
            return;
        }
        if !crate::native::set_clipboard_text(&text) {
            ctx.copy_text(text);
        }
        self.copied = true;
        self.status = "Risposta copiata negli appunti.".to_owned();
    }
}

impl AskApp {
    /// Rilegge `small_window` e `theme` da `dock.json`: posizione, misura,
    /// testo e colori cambiano anche mentre la finestra è aperta.
    fn refresh_small(&mut self, ctx: &egui::Context) {
        let wait = Duration::from_millis(250);
        if self.small_checked.elapsed() < wait {
            ctx.request_repaint_after(wait.saturating_sub(self.small_checked.elapsed()));
            return;
        }
        self.small_checked = Instant::now();
        let root = std::fs::read_to_string(&self.config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or(serde_json::Value::Null);
        let cfg = crate::small::SmallWindowConfig::from_root(&root);
        if !cfg.enabled {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if cfg.size != self.small_cfg.size {
            let size = cfg.size.dimensions();
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        let theme = root
            .get("theme")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if theme != self.small_theme {
            self.small_theme = theme;
            self.palette = Palette::from_dock(&root);
            let text = self.palette.text;
            ctx.all_styles_mut(|style| style.visuals.override_text_color = Some(text));
        }
        self.small_cfg = cfg;
        self.audio_enabled = cfg.audio;
        ctx.request_repaint_after(wait);
    }

    /// Pannello compatto: testo breve, pulsanti Chiudi e Copia, conferma del
    /// desktop. Nessun elenco lungo e nessun trascinamento.
    fn small_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let panel = ui.max_rect().shrink(SMALL_MARGIN);
        let radius = CornerRadius::same(18);
        ui.painter().rect_filled(panel, radius, palette.panel);
        ui.painter().rect_stroke(
            panel,
            radius,
            Stroke::new(1.0, palette.border),
            egui::StrokeKind::Inside,
        );
        let inner = panel.shrink2(Vec2::new(16.0, 12.0));
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        content.set_clip_rect(inner);

        let top = inner.top();
        content.painter().text(
            egui::pos2(inner.left(), top + 12.0),
            Align2::LEFT_CENTER,
            "NOKK",
            FontId::proportional(11.0),
            palette.muted,
        );
        let close_rect = Rect::from_min_size(egui::pos2(inner.right() - 60.0, top), Vec2::new(60.0, 24.0));
        let audio_rect = Rect::from_min_size(
            egui::pos2(close_rect.left() - 6.0 - 60.0, top),
            Vec2::new(60.0, 24.0),
        );
        let copy_rect = Rect::from_min_size(
            egui::pos2(audio_rect.left() - 6.0 - 60.0, top),
            Vec2::new(60.0, 24.0),
        );
        let mut close = false;
        let mut copy = false;
        let mut audio_toggle = false;
        if pill(&mut content, close_rect, "Chiudi", false, &palette).clicked() {
            close = true;
        }
        let audio_label = if self.audio_enabled { "Audio" } else { "Muto" };
        if pill(&mut content, audio_rect, audio_label, self.audio_enabled, &palette).clicked() {
            audio_toggle = true;
        }
        let copy_label = if self.copied { "Copiato" } else { "Copia" };
        if pill(&mut content, copy_rect, copy_label, false, &palette).clicked() {
            copy = true;
        }

        let body_rect = Rect::from_min_max(
            egui::pos2(inner.left(), top + 32.0),
            egui::pos2(inner.right(), inner.bottom() - 18.0),
        );
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body.set_clip_rect(body_rect);
        body.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);

        let density = self.small_cfg.density;
        let mut approval_choice: Option<bool> = None;
        if let Some(approval) = &self.approval {
            body.label(
                RichText::new("CONFERMA DESKTOP")
                    .size(9.5)
                    .color(palette.muted)
                    .strong(),
            );
            body.label(
                RichText::new(crate::small::compact_text(&approval.summary, 160))
                    .size(12.0)
                    .color(palette.text),
            );
            match &approval.state {
                ApprovalState::Waiting | ApprovalState::Failed(_) => {
                    body.horizontal(|ui| {
                        let (yes, _) = ui.allocate_exact_size(Vec2::new(54.0, 24.0), egui::Sense::hover());
                        if pill(ui, yes, "Sì", true, &palette).clicked() {
                            approval_choice = Some(true);
                        }
                        let (no, _) = ui.allocate_exact_size(Vec2::new(54.0, 24.0), egui::Sense::hover());
                        if pill(ui, no, "No", false, &palette).clicked() {
                            approval_choice = Some(false);
                        }
                        if let ApprovalState::Failed(message) = &approval.state {
                            ui.label(
                                RichText::new(crate::small::compact_text(message, 70))
                                    .size(10.0)
                                    .color(palette.danger),
                            );
                        }
                    });
                }
                ApprovalState::Sending => {
                    body.label(RichText::new("Invio…").size(11.0).color(palette.muted));
                }
                ApprovalState::Done(true) => {
                    body.label(RichText::new("Fatto.").size(11.0).color(palette.muted));
                }
                ApprovalState::Done(false) => {
                    body.label(RichText::new("Rifiutato.").size(11.0).color(palette.muted));
                }
            }
        } else if let Some(pending) = &self.pending {
            if density == crate::small::SmallDensity::Normal {
                let question = crate::small::compact_text(pending, self.small_cfg.question_limit());
                if !question.is_empty() {
                    body.label(RichText::new(format!("Tu: {question}")).size(11.5).color(palette.muted));
                }
            }
            match &self.streaming {
                Some(text) => {
                    let answer = crate::small::compact_text(text, self.small_cfg.answer_limit());
                    body.label(RichText::new(answer).size(13.0).color(palette.text));
                }
                None => {
                    body.label(RichText::new("Sta pensando…").size(12.0).color(palette.muted));
                }
            }
            if self.desktop_running {
                let (stop, _) = body.allocate_exact_size(Vec2::new(64.0, 24.0), egui::Sense::hover());
                if pill(&mut body, stop, "Ferma", false, &palette).clicked() {
                    crate::desktop::request_stop(&self.config_path);
                    self.status = "Arresto richiesto: l'azione si ferma subito.".to_owned();
                }
            }
        } else if let Some(exchange) = self.conversation.last() {
            if density == crate::small::SmallDensity::Normal {
                let question = crate::small::compact_text(&exchange.question, self.small_cfg.question_limit());
                if !question.is_empty() {
                    body.label(RichText::new(format!("Tu: {question}")).size(11.5).color(palette.muted));
                }
            }
            let answer = crate::small::compact_text(&exchange.answer, self.small_cfg.answer_limit());
            let color = if exchange.error {
                palette.danger
            } else {
                palette.text
            };
            body.label(RichText::new(answer).size(13.5).color(color));
        } else {
            let status = crate::small::compact_text(&self.status, self.small_cfg.answer_limit());
            body.label(RichText::new(status).size(12.0).color(palette.muted));
        }

        let status = crate::small::compact_text(&self.status, 72);
        content.painter().text(
            egui::pos2(inner.left(), inner.bottom() - 6.0),
            Align2::LEFT_CENTER,
            status,
            FontId::proportional(10.0),
            palette.muted,
        );

        if let Some(choice) = approval_choice {
            self.respond_approval(ctx, choice);
        }
        if copy {
            self.copy_answer(ctx);
        }
        if audio_toggle {
            self.audio_enabled = !self.audio_enabled;
            self.small_cfg.audio = self.audio_enabled;
            let mut root = std::fs::read_to_string(&self.config_path)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
            if !root.is_object() { root = serde_json::json!({}); }
            self.small_cfg.write_to(&mut root);
            let _ = std::fs::write(&self.config_path, serde_json::to_string_pretty(&root).unwrap_or_default());
        }
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

// ---------------------------------------------------------------- widget

/// Etichetta «Tu»/«NOKK» sopra i blocchi della conversazione.
fn label_muted(ui: &mut egui::Ui, text: &str, palette: &Palette) {
    ui.label(RichText::new(text).size(10.0).color(palette.muted).strong());
}

/// Chip del launcher: rettangolo arrotondato, testo centrato, hover.
/// Si disegna a mano perché il `Button` di egui non si allinea alla griglia
/// della barra e porterebbe bordi e padding fuori misura.
fn pill(
    ui: &mut egui::Ui,
    rect: Rect,
    label: &str,
    primary: bool,
    palette: &Palette,
) -> egui::Response {
    let response = ui.interact(rect, ui.scope_id().with(label), egui::Sense::click());
    let hovered = response.hovered();
    let (background, foreground) = if primary {
        (
            if hovered {
                palette.accent_hover
            } else {
                palette.accent
            },
            palette.on_accent,
        )
    } else {
        (
            if hovered {
                palette.soft_hover
            } else {
                palette.soft
            },
            if hovered { palette.text } else { palette.muted },
        )
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(9), background);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.5),
        foreground,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rettangolo di altezza 30 px ancorato al bordo destro della zona.
fn chip_rect(right: f32, width: f32, center_y: f32) -> Rect {
    Rect::from_min_size(
        egui::pos2(right - width, center_y - 15.0),
        Vec2::new(width, 30.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Args {
        Args::parse_from(list.iter().map(|item| item.to_string()))
    }

    #[test]
    fn the_voice_panel_starts_a_conversation() {
        let parsed = args(&["--ask-window", "--voice"]);
        assert!(parsed.voice);
        assert!(parsed.conversation);
        assert!(!parsed.small);
    }

    #[test]
    fn the_small_window_flag_keeps_the_voice_conversation() {
        let parsed = args(&["--small-window", "--voice"]);
        assert!(parsed.small);
        assert!(parsed.voice);
        assert!(parsed.conversation);
        let asked = args(&[
            "--small-window",
            "--question",
            "che ore sono",
            "--ask",
            "--conversation",
        ]);
        assert!(asked.small);
        assert!(asked.ask_now);
        assert!(asked.conversation);
        assert_eq!(asked.question, "che ore sono");
    }

    #[test]
    fn the_small_window_uses_the_dock_theme_colors() {
        let dark = Palette::from_dock(&serde_json::json!({}));
        let sand = Palette::from_dock(&serde_json::json!({ "theme": { "preset": "sand" } }));
        // Tema chiaro: pannello chiaro e testo scuro.
        assert!(sand.panel.r() > 200);
        assert!(sand.text.r() < 80);
        assert!(dark.panel.r() < 40);
        assert!(dark.text.r() > 200);
    }

    #[test]
    fn a_spoken_question_continues_the_conversation() {
        let parsed = args(&[
            "--ask-window",
            "--question",
            "che ore sono",
            "--ask",
            "--conversation",
        ]);
        assert!(parsed.ask_now);
        assert!(parsed.conversation);
        assert!(!parsed.voice);
        assert_eq!(parsed.question, "che ore sono");
    }

    #[test]
    fn a_typed_question_does_not_start_listening() {
        let parsed = args(&["--ask-window", "--question", "ciao", "--ask"]);
        assert!(!parsed.conversation);
        assert!(!parsed.voice);
    }

    #[test]
    fn the_conversation_closes_after_ten_seconds() {
        assert_eq!(CONVERSATION_TIMEOUT, Duration::from_secs(10));
    }

    #[test]
    fn the_countdown_rounds_up() {
        let deadline = Instant::now() + Duration::from_millis(1500);
        assert_eq!(remaining_secs(deadline), 2);
        assert_eq!(remaining_secs(Instant::now() - Duration::from_secs(1)), 0);
    }

    #[test]
    fn fallback_only_takes_over_when_the_server_is_unreachable() {
        let with_key = crate::fallback::FallbackConfig {
            api_key: "sk-or-test".to_owned(),
            ..crate::fallback::FallbackConfig::default()
        };
        let without_key = crate::fallback::FallbackConfig::default();
        assert!(should_fallback(true, &with_key));
        // Il server ha risposto con un errore (per esempio 502/503): niente riserva.
        assert!(!should_fallback(false, &with_key));
        assert!(!should_fallback(true, &without_key));
    }

    #[test]
    fn writing_pauses_the_ten_second_close() {
        assert!(typing_pauses_close("", true));
        assert!(typing_pauses_close("ciao", false));
        assert!(typing_pauses_close("ciao", true));
        assert!(!typing_pauses_close("", false));
        assert!(!typing_pauses_close("   ", false));
    }

    fn accordatore_command(
        name: &str,
        title: &str,
        keywords: &[&str],
        confirm: bool,
    ) -> crate::extensions::ExtensionCommand {
        crate::extensions::ExtensionCommand {
            name: name.to_owned(),
            title: title.to_owned(),
            description: String::new(),
            keywords: keywords.iter().map(|word| (*word).to_owned()).collect(),
            icon: String::new(),
            confirm,
            timeout: None,
        }
    }

    fn accordatore_extension() -> crate::extensions::Extension {
        use crate::extensions::{Extension, Manifest};
        Extension {
            id: "accordatore".to_owned(),
            dir: std::path::PathBuf::from("/tmp/ext/accordatore"),
            manifest: Manifest {
                name: "accordatore".to_owned(),
                title: "Accordatore".to_owned(),
                description: String::new(),
                version: "1.1.0".to_owned(),
                icon: "AC".to_owned(),
                script: Some("accordatore.ps1".to_owned()),
                timeout: Some(20),
                commands: vec![
                    accordatore_command(
                        "suona",
                        "Accordatore: suona una nota",
                        &["accordatore", "la", "nota", "violino"],
                        false,
                    ),
                    accordatore_command(
                        "accorda",
                        "Accordatore: accorda il violino",
                        &["accorda", "corde", "violino"],
                        false,
                    ),
                    accordatore_command(
                        "frequenza",
                        "Accordatore: imposta il La",
                        &["imposta", "frequenza", "la"],
                        false,
                    ),
                    accordatore_command(
                        "note",
                        "Accordatore: elenca le note",
                        &["note", "scala"],
                        false,
                    ),
                    accordatore_command("aiuto", "Accordatore", &["aiuto", "come"], false),
                ],
            },
            script: Some(std::path::PathBuf::from(
                "/tmp/ext/accordatore/accordatore.ps1",
            )),
            enabled: true,
            error: None,
        }
    }

    #[test]
    fn accordatore_requests_pick_the_right_command() {
        let all = vec![accordatore_extension()];
        let command = |text: &str| {
            match_extension_command(text, &all).map(|request| request.command)
        };
        assert_eq!(command("accordatore aiuto").as_deref(), Some("aiuto"));
        assert_eq!(command("Accordatore").as_deref(), Some("aiuto"));
        assert_eq!(command("accordatore accorda").as_deref(), Some("accorda"));
        assert_eq!(command("accorda").as_deref(), Some("accorda"));
        assert_eq!(command("accorda il violino").as_deref(), Some("accorda"));
        assert_eq!(
            command("Accorda al fielino.").as_deref(),
            Some("accorda")
        );
        assert_eq!(command("accordatore la").as_deref(), Some("suona"));
        assert_eq!(command("accordatore mi 5").as_deref(), Some("suona"));
        assert_eq!(command("accordatore note").as_deref(), Some("note"));
        assert_eq!(
            command("accordatore elenca le note").as_deref(),
            Some("note")
        );
        assert_eq!(
            command("accordatore imposta il La a 442").as_deref(),
            Some("frequenza")
        );
        let request = match_extension_command("Accordatore aiuto", &all).unwrap();
        assert_eq!(request.extension_id, "accordatore");
        assert_eq!(request.title, "Accordatore");
        assert_eq!(request.query, "Accordatore aiuto");
    }

    #[test]
    fn normal_questions_are_not_extension_commands() {
        let all = vec![accordatore_extension()];
        for text in [
            "",
            "la",
            "note",
            "come si fa una torta",
            "che ore sono",
            "metti la musica",
            "accordo",
            "accordatorex aiuto",
        ] {
            assert!(
                match_extension_command(text, &all).is_none(),
                "«{text}» non deve diventare un comando di estensione"
            );
        }
    }

    #[test]
    fn disabled_or_ambiguous_extensions_do_not_run() {
        use crate::extensions::{Extension, Manifest};
        let mut disabled = accordatore_extension();
        disabled.enabled = false;
        assert!(match_extension_command("accordatore aiuto", &[disabled]).is_none());
        let mut broken = accordatore_extension();
        broken.error = Some("script mancante".to_owned());
        assert!(match_extension_command("accorda il violino", &[broken]).is_none());
        // Un comando con conferma non parte da solo.
        let mut confirmed = accordatore_extension();
        for command in &mut confirmed.manifest.commands {
            if command.name == "accorda" {
                command.confirm = true;
            }
        }
        assert!(match_extension_command("accorda il violino", &[confirmed]).is_none());
        // Nome del comando uguale in due estensioni: senza nome non si sceglie.
        let first = accordatore_extension();
        let second = Extension {
            id: "altra".to_owned(),
            dir: std::path::PathBuf::from("/tmp/ext/altra"),
            manifest: Manifest {
                name: "altra".to_owned(),
                title: "Altra".to_owned(),
                commands: vec![accordatore_command(
                    "accorda",
                    "Altra: accorda",
                    &["accorda"],
                    false,
                )],
                ..Manifest::default()
            },
            script: Some(std::path::PathBuf::from("/tmp/ext/altra/a.ps1")),
            enabled: true,
            error: None,
        };
        assert!(match_extension_command("accorda il violino", &[first.clone(), second.clone()]).is_none());
        // Con il nome dell'estensione si sceglie quella giusta.
        let request = match_extension_command("altra accorda", &[first, second]).unwrap();
        assert_eq!(request.extension_id, "altra");
    }

    #[test]
    fn extension_output_becomes_chat_text() {
        use crate::extensions::{ExtensionItem, ExtensionItemAction, ExtensionOutput};
        let text = extension_reply_text(
            "Accordatore",
            &ExtensionOutput::Text("La4 - 440.00 Hz".to_owned()),
        );
        assert_eq!(text, "La4 - 440.00 Hz");
        let empty = extension_reply_text("Accordatore", &ExtensionOutput::Text(String::new()));
        assert!(empty.contains("nessun risultato"));
        let list = extension_reply_text(
            "Store",
            &ExtensionOutput::List(vec![ExtensionItem {
                title: "Timer".to_owned(),
                subtitle: "Avvia timer".to_owned(),
                icon: "T".to_owned(),
                action: ExtensionItemAction::None,
            }]),
        );
        assert_eq!(list, "Timer — Avvia timer");
        let error = extension_reply_text(
            "Accordatore",
            &ExtensionOutput::Error("Errore dell'estensione: boom".to_owned()),
        );
        assert_eq!(error, "Errore dell'estensione: boom");
    }
}
