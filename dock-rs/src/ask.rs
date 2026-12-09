//! Finestra «Chiedi a NOKK»: barra, allegato, conversazione, risposta.
//!
//! Viene aperta dalla barra (`--ask-window`) oppure da sola:
//!
//!     dock-rs --image shot.png --question "…" --ask


use std::sync::mpsc::{self, Receiver, TryRecvError};

use base64::Engine as _;
use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Stroke, Vec2};

use crate::api::{ApiConfig, AskEvent, ImageData};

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

// ---------------------------------------------------------------- avvio

struct Args {
    image: Option<String>,
    question: String,
    config: std::path::PathBuf,
    opaque: bool,
    ask_now: bool,
    capture: bool,
}

impl Args {
    fn parse() -> Self {
        let mut args = Self {
            image: None,
            question: String::new(),
            config: crate::api::config_path(),
            opaque: false,
            ask_now: false,
            capture: false,
        };
        let mut items = std::env::args().skip(1);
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

        let api = ApiConfig::from_file(&args.config);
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
        Self {
            palette: Palette::nokk(),
            api,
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
        let Some(rx) = &self.worker else { return };
        loop {
            match rx.try_recv() {
                Ok(AskEvent::Status(text)) => self.status = text,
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
                    self.status = "Richiesta non riuscita.".to_owned();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.busy = false;
                    break;
                }
            }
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
        self.conversation(ui);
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
        if edit_response.lost_focus() && field.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.submit(ctx);
        }

        if pill(ui, close_rect, "\u{00d7}", false, &self.palette).clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if pill(ui, send_rect, "Invia", true, &self.palette).clicked() {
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

    fn conversation(&mut self, ui: &mut egui::Ui) {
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
            });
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
