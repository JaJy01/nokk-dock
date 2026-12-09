//! Cattura dello schermo con gli strumenti del sistema.
//!
//! Nessuna libreria in più: si chiamano gli stessi programmi che usa la gente
//! (`grim` su Wayland, `scrot`/`gnome-screenshot`/`spectacle`/ImageMagick su
//! X11, PowerShell su Windows, `screencapture` su macOS). Lo scatto finisce in
//! un file temporaneo che viene letto e cancellato subito.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Oltre questo peso lo scatto viene ridotto: l'API di NOKK non accetta
/// immagini più grandi.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// Uno scatto pronto: i byte PNG da allegare e i pixel per l'anteprima.
pub struct Shot {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Cattura tutti i monitor e restituisce lo scatto in PNG.
pub fn capture() -> Result<Shot, String> {
    let path = temp_path();
    let mut attempts: Vec<String> = Vec::new();

    for (name, argv) in candidates(&path) {
        match run(&argv) {
            Ok(()) if usable(&path) => return read(&path),
            Ok(()) => attempts.push(format!("{name}: nessuna immagine")),
            Err(error) => attempts.push(format!("{name}: {error}")),
        }
    }

    let _ = std::fs::remove_file(&path);
    Err(help(&attempts))
}

fn temp_path() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!("nokk-dock-{}-{nanos}.png", std::process::id()))
}

fn usable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.len() > 512)
        .unwrap_or(false)
}

/// Comandi da provare, in ordine: prima la sessione grafica in uso.
fn candidates(path: &Path) -> Vec<(String, Vec<String>)> {
    let file = path.to_string_lossy().to_string();
    let mut list: Vec<(String, Vec<String>)> = Vec::new();

    if cfg!(target_os = "windows") {
        if let Some((name, argv)) = windows_command(path) {
            list.push((name, argv));
        }
        return list;
    }

    if cfg!(target_os = "macos") {
        list.push((
            "screencapture".to_owned(),
            vec!["screencapture".into(), "-x".into(), file],
        ));
        return list;
    }

    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    if wayland {
        list.push((
            "grim".to_owned(),
            vec!["grim".into(), file.clone()],
        ));
    }
    list.push((
        "gnome-screenshot".to_owned(),
        vec!["gnome-screenshot".into(), "-f".into(), file.clone()],
    ));
    list.push((
        "spectacle".to_owned(),
        vec![
            "spectacle".into(),
            "-b".into(),
            "-n".into(),
            "-o".into(),
            file.clone(),
        ],
    ));
    list.push((
        "scrot".to_owned(),
        vec!["scrot".into(), "-o".into(), file.clone()],
    ));
    list.push((
        "import".to_owned(),
        vec!["import".into(), "-window".into(), "root".into(), file],
    ));
    list
}

#[cfg(target_os = "windows")]
fn windows_command(path: &Path) -> Option<(String, Vec<String>)> {
    let script_path = path.with_extension("ps1");
    let target = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
         Add-Type -AssemblyName System.Windows.Forms\n\
         Add-Type -AssemblyName System.Drawing\n\
         $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen\n\
         $full = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height\n\
         $graphics = [System.Drawing.Graphics]::FromImage($full)\n\
         $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)\n\
         $full.Save('{target}', [System.Drawing.Imaging.ImageFormat]::Png)\n\
         $graphics.Dispose()\n\
         $full.Dispose()\n"
    );
    std::fs::write(&script_path, script).ok()?;
    Some((
        "PowerShell".to_owned(),
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            script_path.to_string_lossy().to_string(),
        ],
    ))
}

#[cfg(not(target_os = "windows"))]
fn windows_command(_path: &Path) -> Option<(String, Vec<String>)> {
    None
}

fn run(argv: &[String]) -> Result<(), String> {
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]);
    // Su Windows il processo non deve aprire una console.
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .output()
        .map_err(|error| format!("comando non disponibile ({error})"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        let line = detail.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            Err(format!("uscita {}", output.status))
        } else {
            Err(line.chars().take(120).collect())
        }
    }
}

fn read(path: &Path) -> Result<Shot, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("Scatto non leggibile ({error})."))?;
    let _ = std::fs::remove_file(path);
    if bytes.is_empty() {
        return Err("Lo scatto è vuoto.".to_owned());
    }
    let decoded =
        image::load_from_memory(&bytes).map_err(|error| format!("Scatto non leggibile ({error})."))?;
    let (mut width, mut height) = (decoded.width(), decoded.height());
    let mut rgba = decoded.to_rgba8().into_raw();
    let mut bytes = bytes;

    // Troppo pesante per NOKK: si riduce del 25% alla volta, il minimo per
    // stare sotto il tetto.
    let mut steps = 0;
    while bytes.len() > MAX_BYTES && steps < 5 && width > 320 {
        width = (width * 3) / 4;
        height = (height * 3) / 4;
        let resized = image::load_from_memory(&bytes)
            .map_err(|error| format!("Scatto non leggibile ({error})."))?
            .resize_exact(width, height, image::imageops::FilterType::Lanczos3);
        rgba = resized.to_rgba8().into_raw();
        let mut buffer = std::io::Cursor::new(Vec::new());
        resized
            .write_to(&mut buffer, image::ImageFormat::Png)
            .map_err(|error| format!("Scatto non ricodificato ({error})."))?;
        bytes = buffer.into_inner();
        steps += 1;
    }

    Ok(Shot {
        bytes,
        width,
        height,
        rgba,
    })
}

fn help(attempts: &[String]) -> String {
    let mut message = if cfg!(target_os = "windows") {
        "Cattura non riuscita: serve PowerShell.".to_owned()
    } else if cfg!(target_os = "macos") {
        "Cattura non riuscita: serve il comando screencapture.".to_owned()
    } else {
        "Cattura non riuscita: installa grim (Wayland) oppure scrot o gnome-screenshot (X11)."
            .to_owned()
    };
    if !attempts.is_empty() {
        let first: Vec<String> = attempts.iter().take(3).cloned().collect();
        message.push_str(&format!(" Tentativi: {}.", first.join("; ")));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_paths_are_unique_png_files() {
        let one = temp_path();
        let two = temp_path();
        assert!(one.to_string_lossy().ends_with(".png"));
        assert_ne!(one, two);
    }

    #[test]
    fn candidates_start_with_the_session_tool() {
        let list = candidates(Path::new("/tmp/nokk-test.png"));
        if cfg!(target_os = "windows") {
            assert!(list.is_empty() || list[0].0 == "PowerShell");
        } else if cfg!(target_os = "macos") {
            assert_eq!(list[0].0, "screencapture");
        } else {
            assert!(!list.is_empty());
            assert!(list.iter().any(|(name, _)| name == "import"));
        }
    }
}
