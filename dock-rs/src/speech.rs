//! Motore del parlato opzionale TinyASR.
//!
//! TinyASR resta disattivato di base: le impostazioni scelgono tra il servizio
//! Python predefinito e TinyASR (Rust). Il modello si scarica solo su richiesta.

use std::fs;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use std::io::Read;
use std::sync::Mutex;

static LAST_TINYASR_ERROR: Mutex<Option<String>> = Mutex::new(None);
static LAST_TINYASR_DOWNLOAD_ERROR: Mutex<Option<String>> = Mutex::new(None);
static LAST_TINYASR_DOWNLOAD_INFO: Mutex<Option<String>> = Mutex::new(None);

/// Ultimo errore della trascrizione TinyASR, per mostrarlo nelle impostazioni.
pub fn set_last_tinyasr_error(message: Option<String>) {
    if let Ok(mut guard) = LAST_TINYASR_ERROR.lock() {
        *guard = message;
    }
}

/// Legge l'ultimo errore della trascrizione TinyASR.
pub fn last_tinyasr_error() -> Option<String> {
    LAST_TINYASR_ERROR.lock().ok().and_then(|guard| guard.clone())
}

/// Ultimo errore del download TinyASR.
pub fn set_last_tinyasr_download_error(message: Option<String>) {
    if let Ok(mut guard) = LAST_TINYASR_DOWNLOAD_ERROR.lock() {
        *guard = message;
    }
}

pub fn last_tinyasr_download_error() -> Option<String> {
    LAST_TINYASR_DOWNLOAD_ERROR.lock().ok().and_then(|guard| guard.clone())
}

/// Ultimo stato/info del download TinyASR (URL, byte).
pub fn set_last_tinyasr_download_info(message: Option<String>) {
    if let Ok(mut guard) = LAST_TINYASR_DOWNLOAD_INFO.lock() {
        *guard = message;
    }
}

pub fn last_tinyasr_download_info() -> Option<String> {
    LAST_TINYASR_DOWNLOAD_INFO.lock().ok().and_then(|guard| guard.clone())
}

/// Nome del pacchetto italiano di TinyASR (inglese, spagnolo, italiano, portoghese).
pub const TINYASR_PACK: &str = "en-es-it-pt";
/// File del modello ASR decompresso.
pub const TINYASR_MODEL_FILE: &str = "en-es-it-pt.tzf";
/// File del VAD decompresso.
pub const TINYASR_VAD_FILE: &str = "silero_vad.onnx";
/// URL del modello compresso su Hugging Face.
pub const TINYASR_MODEL_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-es-it-pt.tzf.gz";
/// URL del VAD compresso su Hugging Face.
pub const TINYASR_VAD_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz";

/// Cartella dei dati della dock che contiene il modello TinyASR.
pub fn tinyasr_dir() -> PathBuf {
    let config = crate::api::config_path();
    config
        .parent()
        .map(|parent| parent.join("tinyasr"))
        .unwrap_or_else(|| PathBuf::from("tinyasr"))
}

/// Percorso del modello ASR.
pub fn tinyasr_model_path(dir: &Path) -> PathBuf {
    dir.join(TINYASR_MODEL_FILE)
}

/// Percorso del VAD.
pub fn tinyasr_vad_path(dir: &Path) -> PathBuf {
    dir.join(TINYASR_VAD_FILE)
}

/// Vero se entrambi i file esistono e non sono vuoti.
pub fn tinyasr_ready(dir: &Path) -> bool {
    let model = tinyasr_model_path(dir);
    let vad = tinyasr_vad_path(dir);
    file_nonempty(&model) && file_nonempty(&vad)
}

fn file_nonempty(path: &Path) -> bool {
    fs::metadata(path).map(|meta| meta.is_file() && meta.len() > 0).unwrap_or(false)
}

/// Scarica e decomprime un file `.gz` in `target`, segnalando l'avanzamento.
/// Scrive su file temporaneo e rinomina solo a download completo; logga
/// URL, byte scaricati ed errori in `last_tinyasr_download_*`.
pub fn download_gz(url: &str, target: &Path, on_progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    set_last_tinyasr_download_error(None);
    set_last_tinyasr_download_info(Some(format!("URL: {url}")));
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .new_agent();
    let response = match agent.get(url).call() {
        Ok(response) => response,
        Err(error) => {
            let message = format!("Download non riuscito: {error}");
            set_last_tinyasr_download_error(Some(message.clone()));
            return Err(message);
        }
    };
    let status = response.status().as_u16();
    if status >= 400 {
        let message = format!("Download non riuscito (HTTP {status}).");
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = response.into_body().into_reader();
    let mut compressed = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) => {
                let message = format!("Download non riuscito: {error}");
                set_last_tinyasr_download_error(Some(message.clone()));
                return Err(message);
            }
        };
        compressed.extend_from_slice(&buffer[..read]);
        downloaded += read as u64;
        set_last_tinyasr_download_info(Some(format!("URL: {url} · byte: {downloaded}/{total}")));
        on_progress(downloaded, total);
    }
    if downloaded == 0 {
        let message = "Download non riuscito: nessun byte ricevuto.".to_owned();
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut decompressed = Vec::new();
    if let Err(error) = decoder.read_to_end(&mut decompressed) {
        let message = format!("File scaricato non valido: {error}");
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    if decompressed.is_empty() {
        let message = "File scaricato non valido: contenuto vuoto.".to_owned();
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    if let Some(parent) = target.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            let message = format!("Cartella non creabile: {error}");
            set_last_tinyasr_download_error(Some(message.clone()));
            return Err(message);
        }
    }
    // Scrittura atomica: file temporaneo, poi rename solo a download completo.
    let tmp = target.with_extension("tmp");
    if let Err(error) = fs::write(&tmp, &decompressed) {
        let message = format!("Salvataggio non riuscito: {error}");
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    if let Err(error) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        let message = format!("Salvataggio non riuscito: {error}");
        set_last_tinyasr_download_error(Some(message.clone()));
        return Err(message);
    }
    set_last_tinyasr_download_info(Some(format!("URL: {url} · byte: {downloaded}/{total} · pronto")));
    on_progress(downloaded, total.max(downloaded));
    Ok(())
}

/// Scrive i file del modello in modo atomico e verificabile (usato dai test).
pub fn write_tinyasr_files(dir: &Path, model_bytes: &[u8], vad_bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("Cartella non creabile: {error}"))?;
    if model_bytes.is_empty() || vad_bytes.is_empty() {
        return Err("File vuoto.".to_owned());
    }
    let model_target = tinyasr_model_path(dir);
    let vad_target = tinyasr_vad_path(dir);
    let tmp_model = model_target.with_extension("tmp");
    let tmp_vad = vad_target.with_extension("tmp");
    fs::write(&tmp_model, model_bytes).map_err(|e| format!("Salvataggio non riuscito: {e}"))?;
    fs::write(&tmp_vad, vad_bytes).map_err(|e| format!("Salvataggio non riuscito: {e}"))?;
    fs::rename(&tmp_model, &model_target).map_err(|e| format!("Salvataggio non riuscito: {e}"))?;
    fs::rename(&tmp_vad, &vad_target).map_err(|e| format!("Salvataggio non riuscito: {e}"))?;
    Ok(())
}

/// Scarica entrambi i file TinyASR nella cartella indicata.
pub fn download_tinyasr(dir: &Path, on_progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("Cartella non creabile: {error}"))?;
    let model_target = tinyasr_model_path(dir);
    let vad_target = tinyasr_vad_path(dir);
    download_gz(TINYASR_MODEL_URL, &model_target, on_progress)?;
    download_gz(TINYASR_VAD_URL, &vad_target, on_progress)?;
    Ok(())
}

/// Normalizza il nome del motore del parlato.
pub fn speech_engine_from(root: &serde_json::Value) -> String {
    let value = root
        .get("voice")
        .and_then(|voice| voice.get("speech_engine"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default")
        .trim()
        .to_lowercase();
    if value == "tinyasr" { "tinyasr".to_owned() } else { "default".to_owned() }
}

/// Trascrive un WAV con TinyASR, se il modello è disponibile.
pub fn transcribe_with_tinyasr(wav: &[u8], dir: &Path) -> Result<String, String> {
    if !tinyasr_ready(dir) {
        return Err("Modello TinyASR non disponibile.".to_owned());
    }
    let model_bytes = fs::read(tinyasr_model_path(dir)).map_err(|error| format!("Modello non leggibile: {error}"))?;
    let vad_bytes = fs::read(tinyasr_vad_path(dir)).map_err(|error| format!("VAD non leggibile: {error}"))?;
    let models = tinyasr::Models::load(tinyasr::Files {
        asr: &model_bytes,
        vad: &vad_bytes,
    })
    .map_err(|error| format!("Modello TinyASR non valido: {error}"))?;
    let audio = pcm_from_wav(wav)?;
    let mut transcription = tinyasr::Transcription::new(&models, &audio, &["it"], tinyasr::DEFAULT_BEAM);
    let mut pieces = Vec::new();
    for words in &mut transcription {
        let text = words
            .into_iter()
            .map(|word| word.text)
            .collect::<Vec<_>>()
            .join(" ");
        if !text.trim().is_empty() {
            pieces.push(text.trim().to_owned());
        }
    }
    Ok(pieces.join(" ").trim().to_owned())
}

fn pcm_from_wav(wav: &[u8]) -> Result<Vec<f32>, String> {
    // Trova il blocco "data" dell'intestazione WAV (non sempre è a 44 byte).
    let mut offset = 12usize;
    let mut data_offset = None;
    while offset + 8 <= wav.len() {
        let tag = &wav[offset..offset + 4];
        let size = u32::from_le_bytes([wav[offset + 4], wav[offset + 5], wav[offset + 6], wav[offset + 7]]) as usize;
        if tag == b"data" {
            data_offset = Some(offset + 8);
            break;
        }
        offset += 8 + size;
        if size == 0 {
            break;
        }
    }
    let Some(data_offset) = data_offset else {
        return Err("WAV non valido: blocco audio mancante.".to_owned());
    };
    let pcm = &wav[data_offset..];
    let mut audio = Vec::with_capacity(pcm.len() / 2);
    for pair in pcm.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0;
        audio.push(sample);
    }
    if audio.is_empty() {
        return Err("WAV non valido: nessun campione audio.".to_owned());
    }
    Ok(audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tinyasr_pack_name_is_stable() {
        assert_eq!(TINYASR_PACK, "en-es-it-pt");
        assert_eq!(TINYASR_MODEL_FILE, "en-es-it-pt.tzf");
    }

    #[test]
    fn missing_model_is_not_ready() {
        let dir = std::env::temp_dir().join("nokk-tinyasr-missing");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!tinyasr_ready(&dir));
    }

    #[test]
    fn speech_engine_defaults_to_default() {
        assert_eq!(speech_engine_from(&serde_json::json!({})), "default");
        assert_eq!(
            speech_engine_from(&serde_json::json!({ "voice": { "speech_engine": "tinyasr" } })),
            "tinyasr"
        );
        assert_eq!(
            speech_engine_from(&serde_json::json!({ "voice": { "speech_engine": "sconosciuto" } })),
            "default"
        );
    }

    #[test]
    fn completed_download_is_recognized() {
        let dir = std::env::temp_dir().join("nokk-tinyasr-complete");
        let _ = std::fs::remove_dir_all(&dir);
        write_tinyasr_files(&dir, b"model", b"vad").unwrap();
        assert!(tinyasr_ready(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interrupted_download_leaves_no_valid_file() {
        let dir = std::env::temp_dir().join("nokk-tinyasr-interrupted");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // File temporaneo incompleto: non deve essere riconosciuto.
        std::fs::write(dir.join("en-es-it-pt.tzf.tmp"), b"partial").unwrap();
        assert!(!tinyasr_ready(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_paths_are_next_to_config() {
        let dir = std::path::Path::new("/tmp/dock");
        assert_eq!(tinyasr_model_path(dir), dir.join("en-es-it-pt.tzf"));
        assert_eq!(tinyasr_vad_path(dir), dir.join("silero_vad.onnx"));
    }
}
