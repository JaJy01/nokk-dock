//! Motore della wake word opzionale Phonlet Wake.
//!
//! Phonlet Wake resta disattivato di base. La libreria C viene caricata a
//! runtime (link dinamico), così la build non dipende da file nativi.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Nome del motore wake word memorizzato in dock.json.
pub const DEFAULT_WAKE_ENGINE: &str = "default";

/// Vero se entrambi i file indicati esistono e non sono vuoti.
pub fn phonlet_ready(model_path: &str, keywords_path: &str) -> bool {
    !model_path.trim().is_empty()
        && !keywords_path.trim().is_empty()
        && file_nonempty(Path::new(model_path.trim()))
        && file_nonempty(Path::new(keywords_path.trim()))
}

fn file_nonempty(path: &Path) -> bool {
    fs::metadata(path).map(|meta| meta.is_file() && meta.len() > 0).unwrap_or(false)
}

/// Normalizza il nome del motore della wake word.
pub fn wake_engine_from(root: &serde_json::Value) -> String {
    let value = root
        .get("voice")
        .and_then(|voice| voice.get("wake_engine"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default")
        .trim()
        .to_lowercase();
    if value == "phonlet" { "phonlet".to_owned() } else { "default".to_owned() }
}

/// Legge il file keywords.json.
pub fn read_keywords(path: &str) -> Result<String, String> {
    fs::read_to_string(path.trim()).map_err(|error| format!("File keywords non leggibile: {error}"))
}

/// Conta le frasi in un file keywords (oggetto con "keywords" o array nudo).
pub fn keyword_count_from_json(json: &str) -> i32 {
    let value: serde_json::Value = match serde_json::from_str(json) {
        Ok(value) => value,
        Err(_) => return -1,
    };
    if let Some(array) = value.get("keywords").and_then(serde_json::Value::as_array) {
        return array.len() as i32;
    }
    if let Some(array) = value.as_array() {
        return array.len() as i32;
    }
    -1
}

/// Nome del file senza cartella.
pub fn file_name(path: &str) -> String {
    path.trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_owned()
}

/// Percorso della libreria nativa su Windows.
pub fn native_library_candidates(model_path: &str) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    candidates.push(PathBuf::from("kws_engine.dll"));
    if let Some(parent) = Path::new(model_path.trim()).parent() {
        candidates.push(parent.join("kws_engine.dll"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("kws_engine.dll"));
        }
    }
    candidates
}

/// Cartella dei dati della dock che contiene i file Phonlet Wake.
pub fn phonlet_dir() -> PathBuf {
    let config = crate::api::config_path();
    config
        .parent()
        .map(|parent| parent.join("phonlet"))
        .unwrap_or_else(|| PathBuf::from("phonlet"))
}

/// Vero se la libreria nativa `kws_engine.dll` è presente sul percorso di ricerca.
pub fn phonlet_engine_present(model_path: &str) -> bool {
    native_library_candidates(model_path)
        .iter()
        .any(|path| file_nonempty(path))
}

/// URL del pacchetto nativo di Phonlet Wake per Windows (release v0.1.0).
pub const PHONLET_NATIVE_URL: &str =
    "https://github.com/phonlet-ai/wake/releases/download/v0.1.0/wake-native-0.1.0-windows-x64.zip";
/// URL del modello `en-1` di Phonlet Wake.
pub const PHONLET_MODEL_URL: &str =
    "https://github.com/phonlet-ai/wake/releases/download/v0.1.0/phonlet-wake-en-1.pwake";
/// URL di un file keywords.json di esempio (frasi inglesi).
pub const PHONLET_KEYWORDS_URL: &str =
    "https://github.com/phonlet-ai/wake/releases/download/v0.1.0/phonlet-wake-en-1-keywords.json";

/// Scarica e installa il motore Phonlet Wake nella cartella indicata.
/// Restituisce i percorsi pronti (modello e keywords) tramite la cartella.
pub fn download_phonlet_engine(dir: &Path, on_progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    use std::process::Command;
    fs::create_dir_all(dir).map_err(|error| format!("Cartella non creabile: {error}"))?;
    let zip_path = dir.join("wake-native-0.1.0-windows-x64.zip");
    download_file(PHONLET_NATIVE_URL, &zip_path, on_progress)?;
    #[cfg(windows)]
    {
        let status = Command::new("tar")
            .args(["-xf", zip_path.to_str().unwrap_or_default(), "-C", dir.to_str().unwrap_or_default()])
            .status()
            .map_err(|error| format!("Estrazione non riuscita: {error}"))?;
        if !status.success() {
            return Err("Estrazione del motore Phonlet non riuscita.".to_owned());
        }
        let extracted = dir.join("wake-native-0.1.0").join("bin").join("kws_engine.dll");
        if extracted.is_file() {
            let _ = fs::copy(&extracted, dir.join("kws_engine.dll"));
        }
    }
    let _ = fs::remove_file(&zip_path);
    download_file(PHONLET_MODEL_URL, &dir.join("phonlet-wake-en-1.pwake"), on_progress)?;
    download_file(PHONLET_KEYWORDS_URL, &dir.join("phonlet-wake-en-1-keywords.json"), on_progress)?;
    Ok(())
}

fn download_file(url: &str, target: &Path, on_progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .new_agent();
    let response = agent.get(url).call().map_err(|error| format!("Download non riuscito: {error}"))?;
    if response.status().as_u16() >= 400 {
        return Err(format!("Download non riuscito (HTTP {}).", response.status().as_u16()));
    }
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = response.into_body().into_reader();
    let mut file_bytes = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    loop {
        let read = reader.read(&mut buffer).map_err(|error| format!("Download non riuscito: {error}"))?;
        if read == 0 {
            break;
        }
        file_bytes.extend_from_slice(&buffer[..read]);
        downloaded += read as u64;
        on_progress(downloaded, total);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("Cartella non creabile: {error}"))?;
    }
    fs::write(target, &file_bytes).map_err(|error| format!("Salvataggio non riuscito: {error}"))?;
    Ok(())
}

/// Inserisce la soglia dello slider in ogni frase del file keywords, così
/// il valore del file non sovrascrive la sensibilità scelta dall'utente.
pub fn inject_sensitivity(json: &str, value: f64) -> String {
    let mut parsed: serde_json::Value = match serde_json::from_str(json) {
        Ok(value) => value,
        Err(_) => return json.to_owned(),
    };
    let value = serde_json::json!(value);
    if let Some(keywords) = parsed.get_mut("keywords").and_then(|items| items.as_array_mut()) {
        for keyword in keywords.iter_mut() {
            if let Some(object) = keyword.as_object_mut() {
                object.insert("sensitivity".to_owned(), value.clone());
            }
        }
    } else if let Some(keywords) = parsed.as_array_mut() {
        for keyword in keywords.iter_mut() {
            if let Some(object) = keyword.as_object_mut() {
                object.insert("sensitivity".to_owned(), value.clone());
            }
        }
    }
    serde_json::to_string(&parsed).unwrap_or_else(|_| json.to_owned())
}

/// Rileva se la wake word è presente nel WAV usando Phonlet Wake.
pub fn phonlet_detects(
    model_path: &str,
    keywords_path: &str,
    sensitivity: u8,
    wav: &[u8],
) -> Result<bool, String> {
    #[cfg(windows)]
    {
        use std::ffi::{c_char, c_void, CStr, CString};

        type InitFn = unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const f64,
            i32,
            *mut *mut c_void,
        ) -> i32;
        type ProcessFn = unsafe extern "C" fn(*mut c_void, *const i16, i32, *mut i32) -> i32;
        type FinishFn = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
        type DeleteFn = unsafe extern "C" fn(*mut c_void);

        let raw_json = read_keywords(keywords_path)?;
        // La soglia dello slider (0..1, 0 = pochi falsi positivi,
        // 1 = più reattivo) viene imposta su ogni frase, così il valore
        // del file keywords.json non la sovrascrive.
        let sensitivity_value = (sensitivity.clamp(1, 10) as f64) / 10.0;
        let json = inject_sensitivity(&raw_json, sensitivity_value);
        let count = keyword_count_from_json(&json);
        if count <= 0 {
            return Err("File keywords non valido.".to_owned());
        }
        let sensitivity = (sensitivity.clamp(1, 10) as f64) / 10.0;
        let sensitivities = vec![sensitivity; count as usize];

        let mut library = None;
        let mut last_error = String::new();
        for candidate in native_library_candidates(model_path) {
            match unsafe { libloading::Library::new(&candidate) } {
                Ok(lib) => {
                    library = Some(lib);
                    break;
                }
                Err(error) => last_error = format!("{error}"),
            }
        }
        let lib = library.ok_or_else(|| {
            if last_error.is_empty() {
                "Libreria kws_engine.dll non trovata.".to_owned()
            } else {
                format!("Libreria kws_engine.dll non trovata: {last_error}")
            }
        })?;

        unsafe {
            let init: libloading::Symbol<InitFn> = lib
                .get(b"phonlet_wake_init\0")
                .map_err(|error| format!("Simbolo mancante: {error}"))?;
            let process: libloading::Symbol<ProcessFn> = lib
                .get(b"phonlet_wake_process\0")
                .map_err(|error| format!("Simbodo mancante: {error}"))?;
            let finish: libloading::Symbol<FinishFn> = lib
                .get(b"phonlet_wake_finish\0")
                .map_err(|error| format!("Simbodo mancante: {error}"))?;
            let delete: libloading::Symbol<DeleteFn> = lib
                .get(b"phonlet_wake_delete\0")
                .map_err(|error| format!("Simbodo mancante: {error}"))?;

            let model_c = CString::new(model_path.trim()).map_err(|_| "Percorso modello non valido.".to_owned())?;
            let keywords_c = CString::new(json.as_str()).map_err(|_| "JSON keywords non valido.".to_owned())?;
            let mut handle: *mut c_void = std::ptr::null_mut();
            let status = init(
                model_c.as_ptr(),
                keywords_c.as_ptr(),
                sensitivities.as_ptr(),
                count,
                &mut handle,
            );
            if status != 0 || handle.is_null() {
                let error = CStr::from_ptr(phonlet_error(&lib))
                    .to_string_lossy()
                    .into_owned();
                let message = if error.is_empty() {
                    format!("Inizializzazione Phonlet fallita (codice {status}).")
                } else {
                    format!("Inizializzazione Phonlet fallita: {error}")
                };
                return Err(message);
            }

            let pcm = pcm_from_wav(wav);
            let mut fired = -1i32;
            let status = process(handle, pcm.as_ptr(), pcm.len() as i32, &mut fired);
            let mut discarded = 0i32;
            let _ = finish(handle, &mut discarded);
            delete(handle);

            if status != 0 {
                return Err(format!("Elaborazione Phonlet fallita (codice {status})."));
            }
            Ok(fired >= 0)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (model_path, keywords_path, sensitivity, wav);
        Err("Phonlet Wake è disponibile solo su Windows.".to_owned())
    }
}

#[cfg(windows)]
unsafe fn phonlet_error(lib: &libloading::Library) -> *const std::ffi::c_char {
    if let Ok(symbol) = lib.get::<unsafe extern "C" fn() -> *const std::ffi::c_char>(b"phonlet_wake_error\0") {
        return symbol();
    }
    std::ptr::null()
}

fn pcm_from_wav(wav: &[u8]) -> Vec<i16> {
    if wav.len() < 44 {
        return Vec::new();
    }
    wav[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phonlet_ready_requires_both_files() {
        let dir = std::env::temp_dir().join("nokk-phonlet-ready");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.pwake");
        let keywords = dir.join("keywords.json");
        std::fs::write(&model, b"x").unwrap();
        std::fs::write(&keywords, b"{}").unwrap();
        assert!(phonlet_ready(model.to_str().unwrap(), keywords.to_str().unwrap()));
        assert!(!phonlet_ready("", keywords.to_str().unwrap()));
        assert!(!phonlet_ready(model.to_str().unwrap(), ""));
    }

    #[test]
    fn wake_engine_defaults_to_default() {
        assert_eq!(wake_engine_from(&serde_json::json!({})), "default");
        assert_eq!(
            wake_engine_from(&serde_json::json!({ "voice": { "wake_engine": "phonlet" } })),
            "phonlet"
        );
    }

    #[test]
    fn keyword_count_parses_both_forms() {
        assert_eq!(keyword_count_from_json(r#"{ "keywords": [1, 2, 3] }"#), 3);
        assert_eq!(keyword_count_from_json(r#"[1, 2]"#), 2);
        assert_eq!(keyword_count_from_json("not json"), -1);
    }

    #[test]
    fn phonlet_engine_present_is_false_for_missing_files() {
        assert!(!phonlet_engine_present("/tmp/does-not-exist/model.pwake"));
    }

    #[test]
    fn phonlet_dir_is_next_to_config() {
        // Non verifica il percorso assoluto: controlla solo il nome della cartella.
        assert!(phonlet_dir().ends_with("phonlet"));
    }

    #[test]
    fn file_name_parses_basename() {
        assert_eq!(file_name(r"C:\data\model.pwake"), "model.pwake");
        assert_eq!(file_name("/tmp/keywords.json"), "keywords.json");
    }

    #[test]
    fn inject_sensitivity_overrides_each_keyword() {
        let input = r#"{ "keywords": [ { "name": "hey nokk", "threshold_loose": -1.0, "threshold_strict": -0.5 }, { "name": "nock", "sensitivity": 0.1 } ] }"#;
        let output = inject_sensitivity(input, 0.7);
        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        for keyword in parsed["keywords"].as_array().unwrap() {
            assert_eq!(keyword["sensitivity"].as_f64().unwrap(), 0.7);
        }
        // Anche la forma array nuda viene gestita.
        let bare = r#"[ { "name": "a" }, { "name": "b" } ]"#;
        let out = inject_sensitivity(bare, 0.3);
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 2);
        for keyword in parsed.as_array().unwrap() {
            assert_eq!(keyword["sensitivity"].as_f64().unwrap(), 0.3);
        }
        // JSON non valido: si restituisce il testo originale.
        assert_eq!(inject_sensitivity("not json", 0.5), "not json");
    }
}
