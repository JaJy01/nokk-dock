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

/// Secondi che mancano a `deadline`, arrotondati per eccesso (per il countdown).
fn remaining_secs(deadline: Instant) -> u64 {
    let millis = deadline.saturating_duration_since(Instant::now()).as_millis();
    ((millis + 999) / 1000) as u64
}

// ---------------------------------------------------------------- palette

/// Gli stessi colori del preset «nokk»: nero pieno, bianco, un solo accento.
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
    /// Esito dell'invio della conferma, dal thread della rete.
    approval_result: Option<Receiver<(bool, Result<(), String>)>>,
    /// File di configurazione: a ogni invio si rilegge la modalità desktop.
    config_path: std::path::PathBuf,
    /// Permesso di uso diretto lungo: finche' la finestra e' aperta NOKK e il
    /// servizio voce tengono caricati i modelli; alla chiusura li liberano.
    _warm: crate::power::WarmLease,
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
}

/// Richiesta di conferma per un'azione sul desktop.
struct ApprovalCard {
    job_id: String,
    action_id: String,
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

impl AskApp {
    fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Self {
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = Vec2::new(10.0, 10.0);
            style.spacing.button_padding = Vec2::new(10.0, 6.0);
            style.visuals.override_text_color = Some(Color32::from_rgb(0xf5, 0xf5, 0xf7));
            style.visuals.selection.bg_fill = Color32::from_rgb(0x2a, 0x2a, 0x30);
            style.visuals.panel_fill = Color32::TRANSPARENT;
        });

        let root = std::fs::read_to_string(&args.config)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or(serde_json::Value::Null);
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

        let status = if api.configured() {
            "Pronto.".to_owned()
        } else if api.api_key.is_empty() {
            format!(
                "Chiave API mancante: aggiungila in {} (nokk.api_key).",
                args.config.display()
            )
        } else {
            "Indica l'indirizzo di NOKK in dock.json.".to_owned()
        };

        let capture_auto = args.capture && attachment.is_none();
        let warm = crate::power::WarmLease::start(&api, &voice_cfg, "conversation");
        Self {
            palette: Palette::nokk(),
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
            approval_result: None,
            config_path: args.config.clone(),
            _warm: warm,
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
        if !self.api.configured() {
            self.status = if self.api.api_key.is_empty() {
                "Chiave API mancante: creala in NOKK → Impostazioni → API.".to_owned()
            } else {
                "Indica l'indirizzo di NOKK in dock.json.".to_owned()
            };
            return;
        }
        // La modalità del controllo desktop si rilegge a ogni invio: la scelta
        // fatta nelle impostazioni vale subito, anche a finestra già aperta.
        if let Ok(text) = std::fs::read_to_string(&self.config_path) {
            if let Ok(root) = serde_json::from_str::<serde_json::Value>(&text) {
                self.api.desktop = ApiConfig::from_value(&root).desktop;
            }
        }
        // Se stava ascoltando, la registrazione si ferma subito e il microfono
        // si libera: da qui in poi conta solo il testo inviato.
        if self.voice.take().is_some() {
            crate::voice::notify_settings_changed();
        }
        self.idle_deadline = None;
        self.typing_paused = false;
        let api = self.api.clone();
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
        self.status = "NOKK sta pensando…".to_owned();
        let repaint = ctx.clone();
        let painter = ctx.clone();
        std::thread::spawn(move || {
            let events = tx.clone();
            let result = crate::api::ask(&api, &text, image.as_ref(), &history, &move |event| {
                let _ = events.send(event);
                painter.request_repaint();
            });
            match result {
                Ok(reply) => {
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
        let approval_outcome = match &self.approval_result {
            Some(rx) => Some(rx.try_recv()),
            None => None,
        };
        match approval_outcome {
            Some(Ok((approved, outcome))) => {
                self.approval_result = None;
                if let Some(card) = self.approval.as_mut() {
                    match outcome {
                        Ok(()) => {
                            card.state = ApprovalState::Done(approved);
                            self.status = if approved {
                                "Confermato: eseguo l'azione sul desktop…".to_owned()
                            } else {
                                "Rifiutato: nessuna azione sul desktop.".to_owned()
                            };
                        }
                        Err(message) => {
                            card.state = ApprovalState::Failed(message.clone());
                            self.status = format!("Conferma non inviata: {message}");
                        }
                    }
                }
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.approval_result = None;
                if let Some(card) = self.approval.as_mut() {
                    card.state = ApprovalState::Failed("Conferma non inviata.".to_owned());
                }
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let Some(rx) = &self.worker else { return };
        loop {
            match rx.try_recv() {
                Ok(AskEvent::Status(text)) => self.status = text,
                Ok(AskEvent::Approval {
                    job_id,
                    action_id,
                    summary,
                }) => {
                    self.approval = Some(ApprovalCard {
                        job_id,
                        action_id,
                        summary,
                        state: ApprovalState::Waiting,
                    });
                    self.status = "NOKK chiede conferma prima di agire sul desktop.".to_owned();
                }
                Ok(AskEvent::Partial(text)) => {
                    self.status = format!("NOKK sta scrivendo… {} caratteri", text.chars().count());
                    self.streaming = Some(text);
                }
                Ok(AskEvent::Reply(text)) => {
                    let question = self.pending.take().unwrap_or_default();
                    self.history.push(("user".to_owned(), question.clone()));
                    self.history.push(("assistant".to_owned(), text.clone()));
                    self.history = self.history.split_off(self.history.len().saturating_sub(12));
                    self.conversation.push(Exchange {
                        question,
                        answer: text,
                        error: false,
                    });
                    self.streaming = None;
                    self.busy = false;
                    self.has_reply = true;
                    self.idle_deadline = None;
                    self.follow_up = self.conversation_mode;
                    self.approval = None;
                    self.approval_result = None;
                    self.status = "Risposta pronta.".to_owned();
                }
                Ok(AskEvent::Error(message)) => {
                    let question = self.pending.take().unwrap_or_default();
                    self.conversation.push(Exchange {
                        question,
                        answer: message,
                        error: true,
                    });
                    self.streaming = None;
                    self.busy = false;
                    self.idle_deadline = None;
                    self.follow_up = self.conversation_mode;
                    self.approval = None;
                    self.approval_result = None;
                    self.status = "Richiesta non riuscita.".to_owned();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.busy = false;
                    self.approval = None;
                    self.approval_result = None;
                    break;
                }
            }
        }
    }

    /// Invia la risposta (sì/no) alla richiesta di conferma sul thread della rete.
    fn respond_approval(&mut self, ctx: &egui::Context, approved: bool) {
        let Some(card) = self.approval.as_mut() else {
            return;
        };
        if !matches!(card.state, ApprovalState::Waiting | ApprovalState::Failed(_)) {
            return;
        }
        let job_id = card.job_id.clone();
        let action_id = card.action_id.clone();
        card.state = ApprovalState::Sending;
        let api = self.api.clone();
        let (tx, rx) = mpsc::channel();
        self.approval_result = Some(rx);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let outcome = crate::api::approve(&api, &job_id, &action_id, approved);
            let _ = tx.send((approved, outcome));
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(120));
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

// ---------------------------------------------------------------- interfaccia

impl eframe::App for AskApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Anche questa finestra sta senza cornice né ombra di sistema.
        crate::native::quiet_frame(frame);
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

        let outer = ui.max_rect();
        let panel = outer.shrink(8.0);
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
                    label_muted(ui, "NOKK", &self.palette);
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
                    label_muted(ui, "NOKK", &self.palette);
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
                                            "NOKK chiede conferma prima di eseguire un'azione sul desktop:",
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
                                                "Conferma non inviata: {message}"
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
                                        RichText::new("Invio la risposta\u{2026}")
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
            let text = self.answer_text();
            if text.is_empty() {
                self.status = "Nessuna risposta da copiare.".to_owned();
            } else {
                ui.ctx().copy_text(text);
                self.copied = true;
                self.status = "Risposta copiata negli appunti.".to_owned();
            }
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
    fn writing_pauses_the_ten_second_close() {
        assert!(typing_pauses_close("", true));
        assert!(typing_pauses_close("ciao", false));
        assert!(typing_pauses_close("ciao", true));
        assert!(!typing_pauses_close("", false));
        assert!(!typing_pauses_close("   ", false));
    }
}
