//! Voce: microfono, trascrizione tramite NOKK e parola di attivazione.
//!
//! - `record_utterance` registra dal microfono predefinito finché c'è voce e
//!   poi si ferma dopo un secondo di silenzio (16 kHz, mono, 16 bit, WAV).
//! - `transcribe` manda il WAV a `POST /api/transcribe` di NOKK (la stessa
//!   trascrizione usata dalla pagina web) e restituisce il testo.
//! - `spawn_wake_listener` ascolta in sottofondo: quando sente la parola di
//!   attivazione (`voice.wake_phrase` in `dock.json`, predefinita «Nok») apre
//!   il pannello vocale; se dopo la parola c'è già una domanda, la manda.
//!
//! Il microfono usa `winmm` direttamente, senza crate in più. Sui sistemi che
//! non sono Windows la registrazione risponde con un messaggio leggibile.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::api::ApiConfig;

/// Frequenza di campionamento del microfono (quella che usano i modelli vocali).
pub const SAMPLE_RATE: u32 = 16000;
/// Byte al secondo: mono, 16 bit.
pub const BYTES_PER_SECOND: usize = SAMPLE_RATE as usize * 2;
/// Parola di attivazione predefinita, la stessa di NOKK.
pub const DEFAULT_WAKE_PHRASE: &str = "Nok";
/// Oltre questo limite NOKK rifiuta la registrazione.
const MAX_AUDIO_BYTES: usize = 10 * 1024 * 1024;
/// Servizio locale di trascrizione (Whisper), avviato dal dock se serve.
pub const DEFAULT_STT_URL: &str = "http://127.0.0.1:8010/transcribe";
/// Lingua parlata: l'italiano, se in dock.json non si sceglie altro.
pub const DEFAULT_LANGUAGE: &str = "it";

/// Livello minimo (RMS su campioni i16) perché un pezzo di audio conti come voce
/// con la sensibilità predefinita.
pub const SPEECH_LEVEL: f32 = 500.0;
/// Sensibilità della wake word: da 1 (bassa) a 10 (alta); 5 e' il valore normale.
pub const MIN_SENSITIVITY: u8 = 1;
pub const MAX_SENSITIVITY: u8 = 10;
pub const DEFAULT_SENSITIVITY: u8 = 3;
/// Frase mostrata nelle impostazioni (il riconoscimento accetta anche «nock»).
pub const DISPLAY_WAKE_PHRASE: &str = "hey nokk";
/// Silenzio dopo il quale la frase è finita. Non troppo breve: una pausa a
/// metà frase non deve tagliare le parole.
const SILENCE_AFTER: f32 = 1.25;

/// Livello RMS che fa scattare l'ascolto della wake word con la sensibilità data.
pub fn wake_level(sensitivity: u8) -> f32 {
    let value = sensitivity.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY) as f32;
    SPEECH_LEVEL * (DEFAULT_SENSITIVITY as f32 / value)
}
/// Quanto audio tenere prima dell'inizio della voce, per non tagliare la prima sillaba.
const PREROLL_CHUNKS: usize = 3;

/// `voice.wake_phrase` da `dock.json`.
pub fn wake_phrase_from(root: &Value) -> String {
    root.get("voice")
        .and_then(|voice| voice.get("wake_phrase"))
        .and_then(Value::as_str)
        .map(|phrase| phrase.trim().to_owned())
        .filter(|phrase| !phrase.is_empty())
        .unwrap_or_else(|| DEFAULT_WAKE_PHRASE.to_owned())
}

/// `voice.enabled` da `dock.json`: vero se non è spento.
pub fn wake_enabled_from(root: &Value) -> bool {
    root.get("voice")
        .and_then(|voice| voice.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Impostazioni della voce in `dock.json` (sezione `voice`).
#[derive(Clone, Debug)]
pub struct VoiceConfig {
    /// Servizio locale di trascrizione; vuoto per usare solo NOKK.
    pub stt_url: String,
    /// Lingua parlata (`it`, `en`, ...); vuota per farla indovinare.
    pub language: String,
    /// Nome del microfono scelto; vuoto = predefinito del sistema.
    pub mic: String,
    /// Sensibilità della wake word, 1..10 (5 = normale).
    pub sensitivity: u8,
    /// Motore del parlato: "default" (servizio Python) o "tinyasr".
    pub speech_engine: String,
    /// Motore della wake word: "default" o "phonlet".
    pub wake_engine: String,
    /// Percorso del modello Phonlet Wake (file .pwake).
    pub phonlet_model_path: String,
    /// Percorso del file keywords.json per Phonlet Wake.
    pub phonlet_keywords_path: String,
    /// Frase da riconoscere con Phonlet Wake (deve essere nel keywords.json).
    pub phonlet_phrase: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            stt_url: DEFAULT_STT_URL.to_owned(),
            language: DEFAULT_LANGUAGE.to_owned(),
            mic: String::new(),
            sensitivity: DEFAULT_SENSITIVITY,
            speech_engine: "default".to_owned(),
            wake_engine: "default".to_owned(),
            phonlet_model_path: String::new(),
            phonlet_keywords_path: String::new(),
            phonlet_phrase: "hey nokk".to_owned(),
        }
    }
}

impl VoiceConfig {
    pub fn from_value(root: &Value) -> Self {
        let voice = root.get("voice");
        let stt_url = match voice.and_then(|value| value.get("stt_url")).and_then(Value::as_str) {
            Some(value) => value.trim().trim_end_matches('/').to_owned(),
            None => DEFAULT_STT_URL.to_owned(),
        };
        let language = voice
            .and_then(|value| value.get("language"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned())
            .unwrap_or_else(|| DEFAULT_LANGUAGE.to_owned());
        let mic = voice
            .and_then(|value| value.get("mic"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default();
        let sensitivity = voice
            .and_then(|value| value.get("sensitivity"))
            .and_then(Value::as_f64)
            .map(|value| value.round().clamp(MIN_SENSITIVITY as f64, MAX_SENSITIVITY as f64) as u8)
            .unwrap_or(DEFAULT_SENSITIVITY);
        let speech_engine = match voice.and_then(|value| value.get("speech_engine")).and_then(Value::as_str) {
            Some(value) => {
                let value = value.trim().to_lowercase();
                if value == "tinyasr" { "tinyasr".to_owned() } else { "default".to_owned() }
            }
            None => "default".to_owned(),
        };
        let wake_engine = match voice.and_then(|value| value.get("wake_engine")).and_then(Value::as_str) {
            Some(value) => {
                let value = value.trim().to_lowercase();
                if value == "phonlet" { "phonlet".to_owned() } else { "default".to_owned() }
            }
            None => "default".to_owned(),
        };
        let phonlet_model_path = voice
            .and_then(|value| value.get("phonlet_model_path"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default();
        let phonlet_keywords_path = voice
            .and_then(|value| value.get("phonlet_keywords_path"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default();
        let phonlet_phrase = voice
            .and_then(|value| value.get("phonlet_phrase"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "hey nokk".to_owned());
        Self {
            stt_url,
            language,
            mic,
            sensitivity,
            speech_engine,
            wake_engine,
            phonlet_model_path,
            phonlet_keywords_path,
            phonlet_phrase,
        }
    }
}

// ---------------------------------------------------------------- WAV

/// Avvolge i campioni PCM (16 kHz, mono, 16 bit) in un file WAV.
pub fn wav_from_pcm(pcm: &[u8]) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(BYTES_PER_SECOND as u32).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bit per campione
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

fn rms(pcm: &[u8]) -> f32 {
    if pcm.len() < 2 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for pair in pcm.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f64;
        sum += sample * sample;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt() as f32
    }
}

// ---------------------------------------------------------------- microfono

fn wav_from_recorded(pcm: Vec<u8>) -> Result<Vec<u8>, String> {
    if pcm.len() < BYTES_PER_SECOND / 2 {
        return Err("Non ho sentito nulla. Riprova.".to_owned());
    }
    Ok(wav_from_pcm(&pcm))
}

/// Registra una frase dal microfono scelto (`""` = predefinito del sistema) e
/// restituisce un WAV pronto per la trascrizione; si ferma subito se l'epoch
/// cambia (`notify_settings_changed`): il pannello la usa per smettere di
/// ascoltare quando si scrive o si invia.
pub fn record_wav_cancellable(
    wait_secs: f32,
    max_secs: f32,
    mic_name: &str,
    threshold: f32,
    epoch: u64,
) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        let (pcm, _peak) = mic::record(mic_name, threshold, wait_secs, max_secs, Some(epoch), None)?;
        wav_from_recorded(pcm)
    }
    #[cfg(not(windows))]
    {
        let _ = (wait_secs, max_secs, mic_name, threshold, epoch);
        Err("Il microfono è disponibile solo su Windows.".to_owned())
    }
}

/// Registra per la wake word: si interrompe subito se cambiano microfono o
/// sensibilità, o se nelle impostazioni parte una prova dal vivo.
fn record_wake_wav(
    wait_secs: f32,
    max_secs: f32,
    mic_name: &str,
    threshold: f32,
) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        let epoch = settings_epoch();
        let (pcm, _peak) = mic::record(mic_name, threshold, wait_secs, max_secs, Some(epoch), None)?;
        wav_from_recorded(pcm)
    }
    #[cfg(not(windows))]
    {
        let _ = (wait_secs, max_secs, mic_name, threshold);
        Err("Il microfono è disponibile solo su Windows.".to_owned())
    }
}

/// Controllo rapido del livello: ascolta per `seconds` secondi dal microfono
/// scelto, riporta il livello corrente e restituisce massimo e rumore di fondo
/// (RMS).
pub fn probe_level(
    mic_name: &str,
    seconds: f32,
    on_level: &dyn Fn(f32),
) -> Result<(f32, f32), String> {
    #[cfg(windows)]
    {
        mic::listen_level(mic_name, seconds, on_level)
    }
    #[cfg(not(windows))]
    {
        let _ = (mic_name, seconds, on_level);
        Err("Il microfono è disponibile solo su Windows.".to_owned())
    }
}

/// Prova dal vivo della wake word: registra con la soglia data, riporta il
/// livello e restituisce il WAV (vuoto se non ha sentito voce) con il picco.
pub fn test_wake(
    mic_name: &str,
    threshold: f32,
    wait_secs: f32,
    max_secs: f32,
    on_level: &dyn Fn(f32),
) -> Result<(Vec<u8>, f32), String> {
    #[cfg(windows)]
    {
        let (pcm, peak) = mic::record(mic_name, threshold, wait_secs, max_secs, None, Some(on_level))?;
        let wav = if pcm.len() < BYTES_PER_SECOND / 2 {
            Vec::new()
        } else {
            wav_from_pcm(&pcm)
        };
        Ok((wav, peak))
    }
    #[cfg(not(windows))]
    {
        let _ = (mic_name, threshold, wait_secs, max_secs, on_level);
        Err("Il microfono è disponibile solo su Windows.".to_owned())
    }
}

/// Nomi dei microfoni disponibili nel PC.
pub fn microphones() -> Vec<String> {
    #[cfg(windows)]
    {
        mic::devices()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Vero se `name` corrisponde a un microfono dell'elenco.
pub fn mic_in_list(mics: &[String], name: &str) -> bool {
    let wanted = name.trim().to_lowercase();
    !wanted.is_empty() && mics.iter().any(|mic| mic.trim().to_lowercase() == wanted)
}

/// Cambia quando cambiano microfono o sensibilità: l'ascolto in corso si ferma
/// e riparte con le impostazioni nuove.
static SETTINGS_EPOCH: AtomicU64 = AtomicU64::new(1);
/// Vero per qualche secondo dopo che la wake word ha aperto la schedina:
/// la dock lo usa per restare visibile invece di nascondersi.
static WAKE_LISTENING_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Maggiore di zero mentre un test dal vivo usa il microfono.
static LISTEN_PAUSED: AtomicUsize = AtomicUsize::new(0);

pub fn settings_epoch() -> u64 {
    SETTINGS_EPOCH.load(Ordering::SeqCst)
}

pub fn notify_settings_changed() {
    SETTINGS_EPOCH.fetch_add(1, Ordering::SeqCst);
}

pub fn listening_paused() -> bool {
    LISTEN_PAUSED.load(Ordering::SeqCst) > 0
}

/// Vero per qualche secondo dopo l'attivazione della wake word: la dock non
/// si nasconde mentre la schedina si apre e resta visibile.
pub fn wake_listening_active() -> bool {
    WAKE_LISTENING_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

/// Segna l'ascolto della wake word come attivo per `seconds` secondi, poi lo
/// spegne da solo. Chiamato quando la wake word apre la schedina.
pub fn set_wake_listening_active(seconds: u64) {
    WAKE_LISTENING_ACTIVE.store(true, std::sync::atomic::Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        WAKE_LISTENING_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// Tiene in pausa l'ascolto della wake word mentre un test usa il microfono.
pub struct ListenPause;

impl ListenPause {
    pub fn start() -> Self {
        LISTEN_PAUSED.fetch_add(1, Ordering::SeqCst);
        SETTINGS_EPOCH.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ListenPause {
    fn drop(&mut self) {
        LISTEN_PAUSED.fetch_sub(1, Ordering::SeqCst);
        SETTINGS_EPOCH.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(windows)]
mod mic {
    use super::{listening_paused, rms, settings_epoch, BYTES_PER_SECOND, PREROLL_CHUNKS, SAMPLE_RATE, SILENCE_AFTER};
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    /// Un blocco da 0,25 secondi.
    const CHUNK_BYTES: usize = SAMPLE_RATE as usize / 2;
    const BUFFERS: usize = 4;
    const WHDR_DONE: u32 = 0x0000_0001;
    const WAVE_MAPPER: u32 = u32::MAX;

    #[repr(C)]
    struct WaveFormatEx {
        format_tag: u16,
        channels: u16,
        samples_per_sec: u32,
        avg_bytes_per_sec: u32,
        block_align: u16,
        bits_per_sample: u16,
        extra_size: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        data: *mut u8,
        buffer_length: u32,
        bytes_recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveInOpen(
            handle: *mut *mut c_void,
            device: u32,
            format: *const WaveFormatEx,
            callback: usize,
            instance: usize,
            flags: u32,
        ) -> u32;
        fn waveInPrepareHeader(handle: *mut c_void, header: *mut WaveHdr, size: u32) -> u32;
        fn waveInUnprepareHeader(handle: *mut c_void, header: *mut WaveHdr, size: u32) -> u32;
        fn waveInAddBuffer(handle: *mut c_void, header: *mut WaveHdr, size: u32) -> u32;
        fn waveInStart(handle: *mut c_void) -> u32;
        fn waveInStop(handle: *mut c_void) -> u32;
        fn waveInReset(handle: *mut c_void) -> u32;
        fn waveInClose(handle: *mut c_void) -> u32;
        fn waveInGetNumDevs() -> u32;
        fn waveInGetDevCapsW(device: u32, caps: *mut WaveInCapsW, size: u32) -> u32;
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct WaveInCapsW {
        mid: u16,
        pid: u16,
        driver_version: u32,
        name: [u16; 32],
        channels: u16,
        reserved: u16,
        support: u32,
    }

    /// Nomi dei microfoni disponibili, nell'ordine di Windows.
    pub fn devices() -> Vec<String> {
        let count = unsafe { waveInGetNumDevs() };
        let mut names = Vec::new();
        for index in 0..count {
            let mut caps: WaveInCapsW = unsafe { std::mem::zeroed() };
            let code = unsafe {
                waveInGetDevCapsW(index, &mut caps, core::mem::size_of::<WaveInCapsW>() as u32)
            };
            if code != 0 {
                continue;
            }
            let length = caps
                .name
                .iter()
                .position(|&value| value == 0)
                .unwrap_or(caps.name.len());
            let name = String::from_utf16_lossy(&caps.name[..length]).trim().to_owned();
            names.push(if name.is_empty() {
                format!("Microfono {}", index + 1)
            } else {
                name
            });
        }
        names
    }

    fn device_index(mic_name: &str) -> Option<u32> {
        let wanted = mic_name.trim().to_lowercase();
        if wanted.is_empty() {
            return None;
        }
        devices()
            .iter()
            .position(|name| name.trim().to_lowercase() == wanted)
            .map(|index| index as u32)
    }

    struct Mic {
        handle: *mut c_void,
        headers: Box<[WaveHdr; BUFFERS]>,
        buffers: Vec<Vec<u8>>,
    }

    impl Mic {
        fn open(device: u32) -> Result<Self, String> {
            let format = WaveFormatEx {
                format_tag: 1, // PCM
                channels: 1,
                samples_per_sec: SAMPLE_RATE,
                avg_bytes_per_sec: BYTES_PER_SECOND as u32,
                block_align: 2,
                bits_per_sample: 16,
                extra_size: 0,
            };
            let mut handle: *mut c_void = std::ptr::null_mut();
            let code = unsafe {
                waveInOpen(&mut handle, device, &format, 0, 0, 0)
            };
            if code != 0 || handle.is_null() {
                return Err(format!(
                    "Microfono non disponibile (codice {code}). Controlla che ce ne sia uno collegato."
                ));
            }
            let mut buffers: Vec<Vec<u8>> = (0..BUFFERS).map(|_| vec![0u8; CHUNK_BYTES]).collect();
            let mut headers: Box<[WaveHdr; BUFFERS]> =
                Box::new(std::array::from_fn(|_| unsafe { std::mem::zeroed() }));
            let size = core::mem::size_of::<WaveHdr>() as u32;
            for index in 0..BUFFERS {
                headers[index].data = buffers[index].as_mut_ptr();
                headers[index].buffer_length = CHUNK_BYTES as u32;
                let code = unsafe { waveInPrepareHeader(handle, &mut headers[index], size) };
                if code != 0 {
                    return Err(format!("Microfono non pronto (codice {code})."));
                }
            }
            let mut mic = Self {
                handle,
                headers,
                buffers,
            };
            for index in 0..BUFFERS {
                let header = mic.header_ptr(index);
                let code = unsafe { waveInAddBuffer(mic.handle, header, size) };
                if code != 0 {
                    return Err(format!("Microfono non pronto (codice {code})."));
                }
            }
            let code = unsafe { waveInStart(mic.handle) };
            if code != 0 {
                return Err(format!("Registrazione non avviata (codice {code})."));
            }
            Ok(mic)
        }

        /// Apre il microfono scelto per nome; se non c'è più o non risponde,
        /// torna al predefinito del sistema senza errori.
        fn open_selected(mic_name: &str) -> Result<Self, String> {
            let wanted = mic_name.trim();
            if !wanted.is_empty() {
                if let Some(index) = device_index(wanted) {
                    if let Ok(mic) = Self::open(index) {
                        return Ok(mic);
                    }
                }
            }
            Self::open(WAVE_MAPPER)
        }

        /// Puntatore stabile all'intestazione: sta in una `Box`, non si sposta.
        fn header_ptr(&mut self, index: usize) -> *mut WaveHdr {
            &mut self.headers[index] as *mut WaveHdr
        }

        /// Indice del primo blocco riempito, se c'è.
        fn ready(&self) -> Option<usize> {
            (0..BUFFERS).find(|&index| self.headers[index].flags & WHDR_DONE != 0)
        }

        /// Copia il blocco riempito e lo rimette in coda alla registrazione.
        fn take(&mut self, index: usize) -> Vec<u8> {
            let size = core::mem::size_of::<WaveHdr>() as u32;
            let header = self.header_ptr(index);
            unsafe {
                let recorded = ((*header).bytes_recorded as usize).min(CHUNK_BYTES);
                let chunk = self.buffers[index][..recorded].to_vec();
                (*header).bytes_recorded = 0;
                (*header).flags &= !WHDR_DONE;
                let _ = waveInAddBuffer(self.handle, header, size);
                chunk
            }
        }
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            let size = core::mem::size_of::<WaveHdr>() as u32;
            unsafe {
                waveInStop(self.handle);
                waveInReset(self.handle);
                for index in 0..BUFFERS {
                    let _ = waveInUnprepareHeader(self.handle, &mut self.headers[index], size);
                }
                waveInClose(self.handle);
            }
        }
    }

    /// Registra una frase: aspetta la voce per `wait_secs` (soglia RMS
    /// `threshold`), poi si ferma dopo `SILENCE_AFTER` secondi di silenzio o a
    /// `max_secs` di voce. Restituisce PCM e il livello massimo visto.
    /// Con `abort_epoch` si ferma subito, senza voce, se le impostazioni
    /// cambiano o l'ascolto viene messo in pausa (anche a metà frase). `on_level` riceve il livello
    /// di ogni blocco (`0,25 s`) per la barra dal vivo.
    pub fn record(
        mic_name: &str,
        threshold: f32,
        wait_secs: f32,
        max_secs: f32,
        abort_epoch: Option<u64>,
        on_level: Option<&dyn Fn(f32)>,
    ) -> Result<(Vec<u8>, f32), String> {
        let mut device = Mic::open_selected(mic_name)?;
        let started = Instant::now();
        let hard_limit = Duration::from_secs_f32(wait_secs + max_secs + 2.0);
        let mut pcm: Vec<u8> = Vec::new();
        let mut preroll: Vec<Vec<u8>> = Vec::new();
        let mut spoken = false;
        let mut speech_secs = 0.0f32;
        let mut silence_secs = 0.0f32;
        let mut peak = 0.0f32;
        loop {
            if started.elapsed() > hard_limit {
                break;
            }
            if let Some(epoch) = abort_epoch {
                if settings_epoch() != epoch || listening_paused() {
                    return Ok((Vec::new(), peak));
                }
            }
            let Some(index) = device.ready() else {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            };
            let chunk = device.take(index);
            if chunk.is_empty() {
                continue;
            }
            let level = rms(&chunk);
            peak = peak.max(level);
            if let Some(callback) = on_level {
                callback(level);
            }
            let seconds = chunk.len() as f32 / BYTES_PER_SECOND as f32;
            if !spoken {
                if level >= threshold {
                    spoken = true;
                    for previous in preroll.drain(..) {
                        pcm.extend_from_slice(&previous);
                    }
                    pcm.extend_from_slice(&chunk);
                    speech_secs += seconds;
                } else {
                    preroll.push(chunk);
                    if preroll.len() > PREROLL_CHUNKS {
                        preroll.remove(0);
                    }
                    if started.elapsed().as_secs_f32() >= wait_secs {
                        break;
                    }
                }
                continue;
            }
            pcm.extend_from_slice(&chunk);
            speech_secs += seconds;
            if level >= threshold {
                silence_secs = 0.0;
            } else {
                silence_secs += seconds;
            }
            if silence_secs >= SILENCE_AFTER || speech_secs >= max_secs {
                break;
            }
        }
        if !spoken {
            return Ok((Vec::new(), peak));
        }
        Ok((pcm, peak))
    }

    /// Controllo rapido: ascolta per `seconds` secondi dal microfono scelto,
    /// riporta il livello corrente e restituisce (massimo, rumore di fondo)
    /// in RMS. Il rumore di fondo è il livello sotto cui sta il 20% dei blocchi.
    pub fn listen_level(
        mic_name: &str,
        seconds: f32,
        on_level: &dyn Fn(f32),
    ) -> Result<(f32, f32), String> {
        let mut device = Mic::open_selected(mic_name)?;
        let started = Instant::now();
        let limit = Duration::from_secs_f32(seconds.max(0.5));
        let mut peak = 0.0f32;
        let mut levels: Vec<f32> = Vec::new();
        while started.elapsed() < limit {
            let Some(index) = device.ready() else {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            };
            let chunk = device.take(index);
            if chunk.is_empty() {
                continue;
            }
            let level = rms(&chunk);
            peak = peak.max(level);
            levels.push(level);
            on_level(level);
        }
        levels.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let floor = levels
            .get(levels.len() / 5)
            .copied()
            .unwrap_or(0.0);
        Ok((peak, floor))
    }
}

// ---------------------------------------------------------------- trascrizione

fn parse(body: &str) -> Value {
    serde_json::from_str::<Value>(body)
        .ok()
        .filter(Value::is_object)
        .unwrap_or(Value::Null)
}

/// Manda il WAV a `POST {base_url}/api/transcribe` e restituisce il testo.
pub fn transcribe(api: &ApiConfig, wav: &[u8]) -> Result<String, String> {
    if api.base_url.trim().is_empty() {
        return Err("Indica l'indirizzo di NOKK in dock.json.".to_owned());
    }
    if api.api_key.trim().is_empty() {
        return Err(
            "Chiave API mancante: creala in NOKK -> Impostazioni -> API e aggiungila a dock.json."
                .to_owned(),
        );
    }
    if wav.len() > MAX_AUDIO_BYTES {
        return Err("La registrazione è troppo lunga (massimo 10 MB).".to_owned());
    }
    let payload = json!({
        "audio": base64::engine::general_purpose::STANDARD.encode(wav),
        "mime_type": "audio/wav",
    });
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .new_agent();
    let url = format!("{}/api/transcribe", api.base_url);
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    let response = agent
        .post(&url)
        .header("X-API-Key", api.api_key.trim())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .send(body);
    let mut response = match response {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => {
            return Err("La trascrizione non ha risposto in tempo. Riprova.".to_owned());
        }
        Err(error) => return Err(format!("NOKK non è raggiungibile ({error}).")),
    };
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    let body = parse(&text);
    if status >= 400 {
        return Err(crate::api::error_message(status, &body));
    }
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Ok(text)
}

/// Perché il servizio locale non ha dato il testo.
enum LocalError {
    /// Non è acceso: si può ripiegare su NOKK.
    Unreachable,
    /// Ha risposto ma con un errore (o troppo tardi).
    Failed(String),
}

/// Trascrive con il servizio locale di Whisper; se non è acceso ripiega su NOKK.
/// `accurate`: true = modello grande, fedele alle parole; false = modello
/// piccolo e veloce, per la sola parola di attivazione.
pub fn transcribe_with_mode(
    api: &ApiConfig,
    voice: &VoiceConfig,
    wav: &[u8],
    accurate: bool,
) -> Result<String, String> {
    if voice.speech_engine == "tinyasr" {
        let dir = crate::speech::tinyasr_dir();
        if crate::speech::tinyasr_ready(&dir) {
            match crate::speech::transcribe_with_tinyasr(wav, &dir) {
                Ok(text) => {
                    crate::speech::set_last_tinyasr_error(None);
                    return Ok(text);
                }
                Err(error) => {
                    crate::speech::set_last_tinyasr_error(Some(error));
                }
            }
        } else {
            crate::speech::set_last_tinyasr_error(Some(
                "Modello TinyASR mancante o non valido in %APPDATA%\\nokk\\tinyasr\\.".to_owned(),
            ));
        }
    }
    if !voice.stt_url.is_empty() {
        match transcribe_local(&voice.stt_url, &voice.language, wav, accurate) {
            Ok(text) => return Ok(text),
            Err(LocalError::Failed(message)) => return Err(message),
            Err(LocalError::Unreachable) => {}
        }
    }
    transcribe(api, wav)
}

/// Trascrizione fedele (modello accurato) per le richieste dell'utente.
pub fn transcribe_with(api: &ApiConfig, voice: &VoiceConfig, wav: &[u8]) -> Result<String, String> {
    transcribe_with_mode(api, voice, wav, true)
}

fn transcribe_local(
    url: &str,
    language: &str,
    wav: &[u8],
    accurate: bool,
) -> Result<String, LocalError> {
    let payload = json!({
        "audio": base64::engine::general_purpose::STANDARD.encode(wav),
        "mime_type": "audio/wav",
        "language": language,
        "accurate": accurate,
    });
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .new_agent();
    let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    let response = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "nokk-dock-rs/0.1")
        .send(body);
    let mut response = match response {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => {
            return Err(LocalError::Failed(
                "Il servizio voce locale non ha risposto in tempo. Riprova.".to_owned(),
            ));
        }
        Err(ureq::Error::Io(_)) => return Err(LocalError::Unreachable),
        Err(_) => return Err(LocalError::Unreachable),
    };
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    let body = parse(&text);
    if status >= 400 {
        let message = body
            .get("error")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("Trascrizione non riuscita.")
            .to_owned();
        return Err(LocalError::Failed(message));
    }
    Ok(body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned())
}

/// Indirizzo di `/health` dello stesso servizio (`.../transcribe` → `.../health`).
fn health_url(stt_url: &str) -> String {
    let base = stt_url.trim_end_matches('/');
    let base = match base.rfind('/') {
        Some(index) => &base[..index],
        None => base,
    };
    format!("{base}/health")
}

fn voice_health(stt_url: &str) -> bool {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(600)))
        .build()
        .new_agent();
    matches!(agent.get(&health_url(stt_url)).call(), Ok(response) if response.status().as_u16() == 200)
}

/// Accende il servizio voce locale se non è già acceso: così l'utente non deve
/// avviarlo a mano. Se non si trova (eseguibile spostato altrove) si usa NOKK.
#[cfg(windows)]
fn ensure_voice_server(stt_url: &str) {
    if stt_url.is_empty() || voice_health(stt_url) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // exe: dock-rs/target/release/dock-rs.exe → dock-rs/voice/
    let Some(dock_dir) = exe
        .parent()
        .and_then(std::path::Path::parent)
        .and_then(std::path::Path::parent)
    else {
        return;
    };
    let voice_dir = dock_dir.join("voice");
    let script = voice_dir.join("voice_server.py");
    let python = voice_dir.join(".venv").join("Scripts").join("python.exe");
    if !script.is_file() || !python.is_file() {
        return;
    }
    let mut command = std::process::Command::new(python);
    command.arg(&script).current_dir(&voice_dir);
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    if command.spawn().is_err() {
        return;
    }
    // Il modello si carica in un paio di secondi; si aspetta che risponda.
    for _ in 0..80 {
        if voice_health(stt_url) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(not(windows))]
fn ensure_voice_server(_stt_url: &str) {}

// ---------------------------------------------------------------- parola di attivazione

/// Parole normalizzate: minuscole, solo lettere e numeri separati da spazi.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.chars()
                .map(|c| match c {
                    'à' | 'á' | 'â' | 'ä' => 'a',
                    'è' | 'é' | 'ê' | 'ë' => 'e',
                    'ì' | 'í' | 'î' | 'ï' => 'i',
                    'ò' | 'ó' | 'ô' | 'ö' => 'o',
                    'ù' | 'ú' | 'û' | 'ü' => 'u',
                    other => other,
                })
                .collect::<String>()
        })
        .collect()
}

/// Famiglie di parole che il riconoscimento vocale confonde tra loro.
fn word_family(word: &str) -> &'static [&'static str] {
    match word {
        "nok" | "nokk" | "nock" | "knock" | "knok" | "noc" => {
            &["nok", "nokk", "nock", "knock", "knok", "noc"]
        }
        "hey" | "ehi" | "hei" => &["hey", "ehi", "hei", "ei", "eh", "e", "a", "ok", "okay"],
        _ => &[],
    }
}

/// Parole vere che non sono la parola di attivazione.
const NOT_WAKE: &[&str] = &[
    "no", "non", "ne", "nel", "nello", "nella", "nei", "negli", "niente",
    "nulla", "numero", "numeri", "nome", "nomi", "notte", "notti", "nove",
    "nostro", "nostra", "nuovo", "nuova", "nessuno", "nessuna", "nuca",
];

/// Vero se la parola letta assomiglia alla parola di attivazione storpiata
/// («knack», «nac», «inaq»...): inizia come «knock» e non è una parola vera.
fn looks_like_wake_word(word: &str) -> bool {
    if word.len() < 3 || word.len() > 6 || NOT_WAKE.contains(&word) {
        return false;
    }
    if !word.chars().all(|character| character.is_ascii_alphabetic()) {
        return false;
    }
    let stripped = word.trim_start_matches(['a', 'e', 'i', 'o', 'u']);
    let candidate = if stripped.len() >= 3 { stripped } else { word };
    let mut letters = candidate.chars();
    let first = letters.next().unwrap_or(' ');
    (first == 'n' || first == 'k') && letters.any(|character| matches!(character, 'k' | 'c' | 'q' | 'g'))
}

/// Vero se una parola letta può valere una parola della frase di attivazione.
fn token_matches(phrase_word: &str, text_word: &str) -> bool {
    let wanted = word_family(phrase_word);
    if phrase_word == text_word || wanted.contains(&text_word) {
        return true;
    }
    let is_wake_family = wanted.iter().any(|word| matches!(*word, "nok" | "nock" | "knock"));
    if is_wake_family
        && (matches!(phrase_word, "nok" | "nokk" | "nock" | "knock" | "knok" | "noc")
            || phrase_word == text_word)
    {
        return looks_like_wake_word(text_word);
    }
    let heard = word_family(text_word);
    heard.iter().any(|word| wanted.contains(word))
}

/// Se il testo contiene la parola di attivazione, restituisce quello che viene
/// dopo (vuoto se c'è solo la parola). `None` se non c'è.
pub fn wake_match(text: &str, phrase: &str) -> Option<String> {
    let tokens = words(text);
    let original: Vec<&str> = text.split_whitespace().collect();
    let wanted = words(phrase);
    if tokens.is_empty() || wanted.is_empty() || wanted.len() > tokens.len() {
        return None;
    }
    let length = wanted.len();
    for start in 0..=tokens.len() - length {
        if !wanted
            .iter()
            .enumerate()
            .all(|(offset, word)| token_matches(word, &tokens[start + offset]))
        {
            continue;
        }
        // Si tiene il testo originale: si saltano le parole già lette come
        // parola di attivazione, senza badare agli apostrofi.
        let token_end = start + length;
        let mut consumed = 0usize;
        let mut reached = false;
        let mut rest_words: Vec<&str> = Vec::new();
        for word in &original {
            if !reached {
                consumed += words(word).len().max(1);
                if consumed >= token_end {
                    reached = true;
                }
            } else {
                rest_words.push(*word);
            }
        }
        let mut rest = rest_words.join(" ");
        rest = rest
            .trim()
            .trim_start_matches(|c: char| {
                matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | '-' | '·')
            })
            .trim()
            .to_owned();
        return Some(rest);
    }
    None
}

// ---------------------------------------------------------------- ascolto continuo

/// Argomenti della finestra aperta dalla wake word: piccola se è accesa,
/// altrimenti il vecchio pannello grande.
fn panel_args(small: bool, question: Option<&str>) -> Vec<String> {
    let mut args = vec![if small { "--small-window" } else { "--ask-window" }.to_owned()];
    match question.map(str::trim).filter(|rest| !rest.is_empty()) {
        Some(rest) => {
            // Dopo la risposta la finestra resta in ascolto per un eventuale
            // seguito e si chiude da sola dopo 10 secondi di silenzio.
            args.push("--question".to_owned());
            args.push(rest.to_owned());
            args.push("--ask".to_owned());
            args.push("--conversation".to_owned());
        }
        None => args.push("--voice".to_owned()),
    }
    args
}

/// Apre la finestra vocale (piccola o grande) con la domanda, se è già
/// stata detta.
fn launch_panel(question: Option<&str>) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let config_path = std::env::var("NOKK_DOCK_CONFIG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(crate::api::config_path);
    let root = std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    let small = crate::small::SmallWindowConfig::from_root(&root).enabled;
    let mut command = std::process::Command::new(exe);
    command.args(panel_args(small, question));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let spawn_result = command.spawn();
    // Traccia su file: se la schedina non si apre, il motivo è qui.
    let log_path = config_path
        .parent()
        .map(|p| p.join("wake.log"))
        .unwrap_or_else(|| std::path::PathBuf::from("wake.log"));
    let line = match &spawn_result {
        Ok(child) => format!(
            "wake: avvio schedina ok (pid {}, small={}, question={:?})\n",
            child.id(),
            small,
            question
        ),
        Err(error) => format!(
            "wake: avvio schedina fallito: {error} (small={}, question={:?})\n",
            small, question
        ),
    };
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, line.as_bytes()));
}

/// Suono breve all'attivazione della wake word: nessuna finestra, nessun file.
/// Rispetta il mute della schedina (passare `audio_enabled`).
pub fn wake_beep(audio_enabled: bool) {
    if !audio_enabled {
        return;
    }
    #[cfg(windows)]
    {
        std::thread::spawn(|| {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn Beep(dwFreq: u32, dwDur: u32) -> i32;
            }
            unsafe {
                let _ = Beep(880, 120);
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = audio_enabled;
    }
}

/// Ascolta in sottofondo la parola di attivazione e apre il pannello vocale.
/// Riparte da solo se qualcosa va storto; non blocca mai il dock.
pub fn spawn_wake_listener() {
    if std::env::var("NOKK_WAKE")
        .map(|value| value.trim() == "0")
        .unwrap_or(false)
    {
        return;
    }
    let config_path = std::env::var("NOKK_DOCK_CONFIG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(crate::api::config_path);
    std::thread::spawn(move || {
        let mut server_checked = false;
        loop {
            if listening_paused() {
                std::thread::sleep(Duration::from_millis(120));
                continue;
            }
            let root = std::fs::read_to_string(&config_path)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .unwrap_or(Value::Null);
            if !wake_enabled_from(&root) {
                // Ascolto spento: il microfono resta chiuso; si rilegge spesso
                // così riaccenderlo fa ripartire subito la wake word.
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            let api = ApiConfig::from_value(&root);
            let voice = VoiceConfig::from_value(&root);
            if !server_checked {
                server_checked = true;
                ensure_voice_server(&voice.stt_url);
            }
            if !api.configured() && voice.stt_url.is_empty() {
                // Senza indirizzo e chiave non si può trascrivere: si riprova
                // più tardi, senza tenere acceso il microfono.
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            let phrase = wake_phrase_from(&root);
            let threshold = wake_level(voice.sensitivity);
            let wav = match record_wake_wav(6.0, 12.0, &voice.mic, threshold) {
                Ok(wav) => wav,
                Err(message) if message.starts_with("Non ho sentito") => continue,
                Err(_) => {
                    // Nessun microfono o errore del driver: non si insiste.
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
            };
            // Se è scelto Phonlet Wake, lo si usa come rilevatore della parola;
            // se non trova nulla si passa oltre senza trascrivere.
            let mut phonlet_triggered = false;
            if voice.wake_engine == "phonlet"
                && crate::phonlet::phonlet_ready(&voice.phonlet_model_path, &voice.phonlet_keywords_path)
            {
                match crate::phonlet::phonlet_detects(
                    &voice.phonlet_model_path,
                    &voice.phonlet_keywords_path,
                    voice.sensitivity,
                    &wav,
                ) {
                    Ok(false) => continue,
                    Err(_) => {}
                    Ok(true) => phonlet_triggered = true,
                }
            }
            // Prima lettura veloce, solo per trovare la parola di attivazione.
            let mut launched = false;
            match transcribe_with_mode(&api, &voice, &wav, false) {
                Ok(text) => {
                    if let Some(rest) = wake_match(&text, &phrase) {
                        let mut question = rest;
                        if !question.is_empty() {
                            // C'è già la richiesta: si rilegge la stessa frase
                            // col modello accurato, così le parole sono fedeli.
                            if let Ok(better) = transcribe_with_mode(&api, &voice, &wav, true) {
                                if let Some(better_rest) = wake_match(&better, &phrase) {
                                    if !better_rest.is_empty() {
                                        question = better_rest;
                                    }
                                }
                            }
                        }
                        launch_panel(Some(&question));
                        launched = true;
                        std::thread::sleep(Duration::from_secs(5));
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_secs(4)),
            }
            // Con Phonlet la wake word è già confermata: anche se la
            // trascrizione non trova la frase (o fallisce), la schedina si
            // apre lo stesso, in ascolto, così Franz vede che NOKK ha sentito.
            if phonlet_triggered && !launched {
                launch_panel(None);
                launched = true;
                std::thread::sleep(Duration::from_secs(5));
            }
            // Segnale sonoro e stato visibile: solo dopo l'apertura reale.
            if launched {
                let audio_enabled = crate::small::SmallWindowConfig::from_root(&root).audio;
                wake_beep(audio_enabled);
                set_wake_listening_active(15);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_has_the_right_header() {
        let pcm = vec![0u8; 3200];
        let wav = wav_from_pcm(&pcm);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + pcm.len());
        assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), 16000);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 3200);
    }

    #[test]
    fn the_wake_word_can_come_with_a_question() {
        assert_eq!(wake_match("Nok, che ore sono?", "Nok").as_deref(), Some("che ore sono?"));
        assert_eq!(wake_match("Nokk che tempo fa", "Nok").as_deref(), Some("che tempo fa"));
        assert_eq!(wake_match("Noc, accendi le luci", "Nok").as_deref(), Some("accendi le luci"));
        assert_eq!(wake_match("Ehi Nokk apri Spotify", "Nok").as_deref(), Some("apri Spotify"));
        assert_eq!(wake_match("NOKK", "Nok").as_deref(), Some(""));
    }

    #[test]
    fn hey_knock_can_be_heard_in_a_few_ways() {
        assert_eq!(wake_match("Hey knock, che ore sono?", "hey knock").as_deref(), Some("che ore sono?"));
        assert_eq!(wake_match("Hey nock che tempo fa", "hey knock").as_deref(), Some("che tempo fa"));
        assert_eq!(wake_match("Ehi knock apri Spotify", "hey knock").as_deref(), Some("apri Spotify"));
        assert_eq!(wake_match("A knock", "hey knock").as_deref(), Some(""));
        assert_eq!(wake_match("Knock knock", "hey knock"), None);
        assert_eq!(wake_match("Nok, che ore sono?", "hey knock"), None);
    }

    #[test]
    fn whisper_spellings_of_hey_knock_still_work() {
        // Come li scriveva Whisper «small» sull'audio di prova in italiano
        // (con il modello accurato resta valido lo stesso.)
        assert_eq!(
            wake_match("Hey Nack, apri WhatsApp e scrivi a Marco", "hey nock").as_deref(),
            Some("apri WhatsApp e scrivi a Marco")
        );
        assert_eq!(
            wake_match("Ehi Knack, che ore sono?", "hey knock").as_deref(),
            Some("che ore sono?")
        );
        assert_eq!(
            wake_match("Hey Nac, ricordami domani mattina alle 8 di chiamare il medico", "hey knock").as_deref(),
            Some("ricordami domani mattina alle 8 di chiamare il medico")
        );
        assert_eq!(wake_match("E inaq.", "hey knock").as_deref(), Some(""));
        assert_eq!(wake_match("Hey knock, l'ho visto", "hey knock").as_deref(), Some("l'ho visto"));
        // Frasi normali che cominciano con «e»: nessun falso risveglio.
        assert_eq!(wake_match("E non lo so", "hey knock"), None);
        assert_eq!(wake_match("E niente, ho sbagliato", "hey knock"), None);
        assert_eq!(wake_match("Mio nipote gioca", "hey knock"), None);
        assert_eq!(wake_match("Hey, cosa fai?", "hey knock"), None);
    }

    #[test]
    fn the_wake_word_opens_the_small_window_unless_it_is_off() {
        let small = panel_args(true, None);
        assert_eq!(small[0], "--small-window");
        assert!(small.iter().any(|arg| arg == "--voice"));
        let small_question = panel_args(true, Some("che ore sono"));
        assert_eq!(small_question[0], "--small-window");
        assert!(small_question.iter().any(|arg| arg == "--ask"));
        assert!(small_question.iter().any(|arg| arg == "--conversation"));
        assert!(small_question.iter().any(|arg| arg == "--question"));
        // Se la finestra piccola è spenta resta il vecchio pannello grande.
        let big = panel_args(false, None);
        assert_eq!(big[0], "--ask-window");
        assert!(!big.iter().any(|arg| arg == "--small-window"));
        let root = json!({ "small_window": { "enabled": false } });
        assert!(!crate::small::SmallWindowConfig::from_root(&root).enabled);
    }

    #[test]
    fn the_voice_config_has_local_defaults() {
        let config = VoiceConfig::from_value(&json!({}));
        assert_eq!(config.stt_url, DEFAULT_STT_URL);
        assert_eq!(config.language, "it");
        assert_eq!(config.mic, "");
        assert_eq!(config.sensitivity, DEFAULT_SENSITIVITY);
        let custom = VoiceConfig::from_value(&json!({ "voice": { "stt_url": "", "language": "en" } }));
        assert!(custom.stt_url.is_empty());
        assert_eq!(custom.language, "en");
        assert_eq!(health_url("http://127.0.0.1:8010/transcribe"), "http://127.0.0.1:8010/health");
    }

    #[test]
    fn voice_config_reads_phonlet_phrase() {
        let config = VoiceConfig::from_value(&json!({}));
        assert_eq!(config.phonlet_phrase, "hey nokk");
        let custom = VoiceConfig::from_value(&json!({ "voice": { "phonlet_phrase": "  ciao nokk  " } }));
        assert_eq!(custom.phonlet_phrase, "ciao nokk");
        let empty = VoiceConfig::from_value(&json!({ "voice": { "phonlet_phrase": "   " } }));
        assert_eq!(empty.phonlet_phrase, "hey nokk");
    }

    #[test]
    fn voice_config_reads_microphone_and_sensitivity() {
        let config = VoiceConfig::from_value(&json!({
            "voice": { "mic": "  Microfono USB  ", "sensitivity": 8 }
        }));
        assert_eq!(config.mic, "Microfono USB");
        assert_eq!(config.sensitivity, 8);
        let low = VoiceConfig::from_value(&json!({ "voice": { "sensitivity": 0 } }));
        assert_eq!(low.sensitivity, MIN_SENSITIVITY);
        let high = VoiceConfig::from_value(&json!({ "voice": { "sensitivity": 50 } }));
        assert_eq!(high.sensitivity, MAX_SENSITIVITY);
        let text = VoiceConfig::from_value(&json!({ "voice": { "sensitivity": "alta" } }));
        assert_eq!(text.sensitivity, DEFAULT_SENSITIVITY);
    }

    #[test]
    fn sensitivity_changes_the_wake_level() {
        assert_eq!(wake_level(DEFAULT_SENSITIVITY), SPEECH_LEVEL);
        assert!(wake_level(MAX_SENSITIVITY) < wake_level(DEFAULT_SENSITIVITY));
        assert!(wake_level(MIN_SENSITIVITY) > wake_level(DEFAULT_SENSITIVITY));
        assert_eq!(wake_level(0), wake_level(MIN_SENSITIVITY));
        assert_eq!(wake_level(99), wake_level(MAX_SENSITIVITY));
    }

    #[test]
    fn wake_listening_active_starts_off_and_can_be_set() {
        // Stato di ascolto: spento di base.
        crate::voice::set_wake_listening_active(0);
        // Lo spegnimento è asincrono (thread): si aspetta un attimo.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!crate::voice::wake_listening_active());
        crate::voice::set_wake_listening_active(10);
        assert!(crate::voice::wake_listening_active());
        // Lo si spegne di nuovo per non sporcare gli altri test.
        crate::voice::set_wake_listening_active(0);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!crate::voice::wake_listening_active());
    }

    #[test]
    fn a_missing_microphone_is_not_in_the_list() {
        let mics = vec!["Microfono USB".to_owned(), "Webcam".to_owned()];
        assert!(mic_in_list(&mics, "microfono usb"));
        assert!(mic_in_list(&mics, "  Webcam "));
        assert!(!mic_in_list(&mics, "Microfono sparito"));
        assert!(!mic_in_list(&mics, ""));
    }

    #[test]
    fn hey_nokk_from_the_settings_accepts_nock_and_lookalikes() {
        assert_eq!(wake_match("Hey nock, che ore sono?", "hey nock").as_deref(), Some("che ore sono?"));
        assert_eq!(wake_match("Hey nokk che tempo fa", "hey nock").as_deref(), Some("che tempo fa"));
        assert_eq!(wake_match("Ehi nack, accendi la luce", "hey nokk").as_deref(), Some("accendi la luce"));
        assert_eq!(wake_match("Hey Nokk", "hey nock").as_deref(), Some(""));
        assert_eq!(wake_match("Hey nokk, che ore sono?", DISPLAY_WAKE_PHRASE).as_deref(), Some("che ore sono?"));
        assert_eq!(wake_match("Hey nock, che ore sono?", DISPLAY_WAKE_PHRASE).as_deref(), Some("che ore sono?"));
        assert_eq!(wake_match("Buongiorno a tutti", DISPLAY_WAKE_PHRASE), None);
    }

    #[test]
    fn normal_speech_is_not_a_wake_word() {
        assert_eq!(wake_match("Oggi è una bella giornata", "Nok"), None);
        assert_eq!(wake_match("Che cosa hai detto", "Nok"), None);
        assert_eq!(wake_match("", "Nok"), None);
    }

    #[test]
    fn the_wake_phrase_comes_from_the_config() {
        let root = json!({ "voice": { "wake_phrase": "  Ehi Nokk " } });
        assert_eq!(wake_phrase_from(&root), "Ehi Nokk");
        assert_eq!(wake_phrase_from(&json!({})), "Nok");
        assert_eq!(wake_match("Ehi Nokk, ciao", &wake_phrase_from(&root)).as_deref(), Some("ciao"));
        assert!(wake_enabled_from(&json!({})));
        assert!(!wake_enabled_from(&json!({ "voice": { "enabled": false } })));
    }
}
