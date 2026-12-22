//! Risparmio di RAM e CPU: permessi di uso diretto e modalita' gioco.
//!
//! NOKK tiene caricati i modelli pesanti (modello AI e modelli vocali) solo
//! durante un uso diretto lungo: una conversazione aperta o il pannello delle
//! impostazioni aperto. Questo modulo manda quei permessi a NOKK e al servizio
//! voce, con una scadenza automatica se il processo si chiude all'improvviso.
//!
//! Quando una finestra a schermo intero prende il primo piano (un gioco), il
//! dock segnala la modalita' gioco: i modelli vengono liberati e la priorita'
//! di NOKK, del servizio voce e del dock scende sotto la norma. Il listener
//! della wake word resta attivo e, appena il gioco si chiude, tutto torna
//! normale.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::api::ApiConfig;
use crate::voice::VoiceConfig;

/// Ogni quanto rimandare il permesso di uso lungo (deve essere meno della sua scadenza).
const HEARTBEAT: Duration = Duration::from_secs(10);
/// Scadenza del permesso "tieni caricato" se il processo non lo rinnova.
const WARM_SECONDS: f64 = 45.0;
/// Ogni quanto rimandare la modalita' gioco mentre lo schermo intero resta aperto.
const GAME_HEARTBEAT: Duration = Duration::from_secs(4);
/// Scadenza della modalita' gioco se il dock si chiude all'improvviso.
const GAME_SECONDS: f64 = 15.0;
/// Ogni quanto controllare cambio di schermo intero e pannello impostazioni.
const CHECK_EVERY: Duration = Duration::from_millis(400);

static SETTINGS_OPEN: AtomicBool = AtomicBool::new(false);

/// Il pannello delle impostazioni del dock e' aperto: e' un uso diretto lungo.
pub fn set_settings_open(open: bool) {
    SETTINGS_OPEN.store(open, Ordering::Relaxed);
}

/// Indirizzo di `/api/power` di NOKK a partire da `nokk.base_url`.
pub fn nokk_power_url(base_url: &str) -> String {
    format!("{}/api/power", base_url.trim().trim_end_matches('/'))
}

/// Indirizzo di `/power` del servizio voce a partire da `voice.stt_url`
/// (`.../transcribe` diventa `.../power`).
pub fn voice_power_url(stt_url: &str) -> Option<String> {
    let base = stt_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    let root = match base.rfind('/') {
        Some(index) => &base[..index],
        None => base,
    };
    Some(format!("{root}/power"))
}

fn post_json(url: &str, payload: &Value) -> bool {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_millis(500)))
        .build()
        .new_agent();
    let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    matches!(
        agent
            .post(url)
            .header("Content-Type", "application/json")
            .send(body),
        Ok(response) if response.status().as_u16() < 400
    )
}

fn send_both(nokk: Option<&str>, voice: Option<&str>, payload: &Value) {
    if let Some(url) = nokk {
        post_json(url, payload);
    }
    if let Some(url) = voice {
        post_json(url, payload);
    }
}

fn endpoints(api: &ApiConfig, voice_cfg: &VoiceConfig) -> (Option<String>, Option<String>) {
    let nokk = if api.base_url.trim().is_empty() {
        None
    } else {
        Some(nokk_power_url(&api.base_url))
    };
    let voice = voice_power_url(&voice_cfg.stt_url);
    (nokk, voice)
}

/// Thread del dock: segue schermo intero e pannello impostazioni e aggiorna
/// NOKK, servizio voce e priorita' del processo.
pub fn spawn_monitor(api: ApiConfig, voice_config: VoiceConfig) {
    std::thread::spawn(move || {
        let (nokk, voice) = endpoints(&api, &voice_config);
        let mut game_sent = false;
        let mut game_beat = Instant::now() - Duration::from_secs(60);
        let mut warm_sent = false;
        let mut warm_beat = Instant::now() - Duration::from_secs(60);
        let mut low = false;
        loop {
            let game = crate::native::fullscreen_active();
            let warm = SETTINGS_OPEN.load(Ordering::Relaxed);
            let now = Instant::now();
            if game != game_sent || (game && now.duration_since(game_beat) >= GAME_HEARTBEAT) {
                let payload = json!({
                    "source": "game",
                    "game": game,
                    "seconds": GAME_SECONDS,
                });
                send_both(nokk.as_deref(), voice.as_deref(), &payload);
                game_sent = game;
                game_beat = now;
            }
            if warm != warm_sent || (warm && now.duration_since(warm_beat) >= HEARTBEAT) {
                let payload = json!({
                    "source": "settings",
                    "warm": warm,
                    "seconds": WARM_SECONDS,
                });
                send_both(nokk.as_deref(), voice.as_deref(), &payload);
                warm_sent = warm;
                warm_beat = now;
            }
            if game != low {
                crate::native::set_process_low_priority(game);
                low = game;
            }
            std::thread::sleep(CHECK_EVERY);
        }
    });
}

/// Permesso "uso diretto lungo" tenuto mentre una finestra di conversazione
/// e' aperta. Alla chiusura manda subito il rilascio; se il processo muore
/// senza rilasciare, il permesso scade da solo dopo 45 secondi.
pub struct WarmLease {
    stop: Arc<AtomicBool>,
    nokk: Option<String>,
    voice: Option<String>,
    source: String,
}

impl WarmLease {
    pub fn start(api: &ApiConfig, voice_config: &VoiceConfig, source: &str) -> Self {
        let (nokk, voice) = endpoints(api, voice_config);
        let lease = Self {
            stop: Arc::new(AtomicBool::new(false)),
            nokk,
            voice,
            source: source.to_owned(),
        };
        let stop = lease.stop.clone();
        let nokk_thread = lease.nokk.clone();
        let voice_thread = lease.voice.clone();
        let source_thread = lease.source.clone();
        std::thread::spawn(move || {
            let payload = json!({
                "source": source_thread,
                "warm": true,
                "seconds": WARM_SECONDS,
            });
            let mut last = Instant::now() - Duration::from_secs(60);
            while !stop.load(Ordering::Relaxed) {
                if last.elapsed() >= HEARTBEAT {
                    send_both(nokk_thread.as_deref(), voice_thread.as_deref(), &payload);
                    last = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        lease
    }
}

impl Drop for WarmLease {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let payload = json!({
            "source": self.source,
            "warm": false,
        });
        send_both(self.nokk.as_deref(), self.voice.as_deref(), &payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_urls_come_from_the_config() {
        assert_eq!(
            nokk_power_url("http://127.0.0.1:8000/"),
            "http://127.0.0.1:8000/api/power"
        );
        assert_eq!(
            voice_power_url("http://127.0.0.1:8010/transcribe").as_deref(),
            Some("http://127.0.0.1:8010/power")
        );
        assert_eq!(voice_power_url(""), None);
    }

    #[test]
    fn the_settings_panel_marks_a_direct_use() {
        set_settings_open(true);
        assert!(SETTINGS_OPEN.load(Ordering::Relaxed));
        set_settings_open(false);
        assert!(!SETTINGS_OPEN.load(Ordering::Relaxed));
    }
}
