//! La musica su Windows non passa da `playerctl`: si legge dai *controlli media
//! di sistema* (SMTC), gli stessi che mostrano i tasti multimediali e il popup
//! del volume. WinRT non è raggiungibile dal binario senza una dipendenza
//! grossa, quindi lo script giusto — piccolo e senza console — gira con il
//! PowerShell che c'è già su Windows.
//!
//! Un solo processo resta vivo e scrive una riga JSON ogni 700 ms: avviare
//! PowerShell a ogni lettura costava secondi (Add-Type, WinRT, antivirus),
//! quindi il brano arrivava con parecchio ritardo. Se il processo muore, il
//! thread lo riavvia; se non riesce, fa almeno una lettura singola.

use std::io::BufRead as _;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// Preambolo comune: carica WinRT, permette di aspettare le operazioni
/// asincrone e prepara il gestore delle sessioni media.
const PRELUDE: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($operation, $type) {
  $task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
  $task.Wait(-1) | Out-Null
  return $task.Result
}
# Se il dock chiude il tubo, scrivere fallisce: meglio uscire che restare qui.
function Emit($text) {
  try { [Console]::Out.WriteLine($text); [Console]::Out.Flush() } catch { exit 0 }
}
$manager = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
"#;

/// Stato del brano in corso, con la copertina salvata in `%TEMP%`. Presuppone
/// `$session` già impostato e scrive una riga JSON.
const METADATA: &str = r#"
if ($null -eq $session) {
  Emit '{}'
} else {
  $null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties, Windows.Media.Control, ContentType = WindowsRuntime]
  $props = Await ($session.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
  $timeline = $session.GetTimelineProperties()
  $art = ''
  $artError = ''
  try {
    $thumb = $props.Thumbnail
    if ($null -ne $thumb) {
      $key = ($props.Artist, $props.Title, $props.AlbumTitle) -join '|'
      $sha = [System.Security.Cryptography.SHA1]::Create()
      $hash = [System.BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($key))).Replace('-', '')
      $file = Join-Path $env:TEMP ('nokk-art-' + $hash.Substring(0, 16) + '.png')
      # Un file rimasto vuoto da un tentativo precedente non vale come copertina.
      if ((Test-Path -LiteralPath $file) -and ((Get-Item -LiteralPath $file).Length -eq 0)) {
        Remove-Item -LiteralPath $file -Force
      }
      if (-not (Test-Path -LiteralPath $file)) {
        $raw = Await ($thumb.OpenReadAsync()) ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])
        $bytes = $null
        # Prima strada: conversione .NET del flusso, passando l'oggetto così
        # com'è (la conversione la fa il binding del metodo .NET).
        try {
          $source = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($raw)
          $memory = New-Object System.IO.MemoryStream
          $source.CopyTo($memory)
          $bytes = $memory.ToArray()
          $memory.Dispose()
          $source.Dispose()
        } catch {
          $artError = 'flusso: ' + $_.Exception.Message
        }
        # Seconda strada: cast all'interfaccia (che a volte riesce) e lettura a
        # blocchi con DataReader, senza chiedere Size.
        if ($null -eq $bytes) {
          try {
            $stream = [Windows.Storage.Streams.IRandomAccessStreamWithContentType]$raw
            $reader = [Windows.Storage.Streams.DataReader]::new($stream.GetInputStreamAt(0))
            $chunks = New-Object 'System.Collections.Generic.List[byte]'
            while ($true) {
              $loaded = Await ($reader.LoadAsync([uint32]65536)) ([uint32])
              if ($loaded -le 0) { break }
              $block = New-Object byte[] $loaded
              $reader.ReadBytes($block)
              $chunks.AddRange($block)
            }
            if ($chunks.Count -gt 0) { $bytes = $chunks.ToArray() }
          } catch {
            $artError = 'DataReader: ' + $_.Exception.Message
          }
        }
        if ($null -ne $bytes) {
          [System.IO.File]::WriteAllBytes($file, $bytes)
        }
      }
      if ((Test-Path -LiteralPath $file) -and ((Get-Item -LiteralPath $file).Length -gt 0)) {
        $art = 'file://' + ($file -replace '\\', '/')
      } elseif ($artError -eq '') {
        $artError = 'copertina vuota (0 byte)'
      }
    } else {
      $artError = 'il lettore non offre la copertina'
    }
  } catch {
    $artError = $_.Exception.Message
  }
  $json = [pscustomobject]@{
    status = $session.GetPlaybackInfo().PlaybackStatus.ToString()
    artist = $props.Artist
    title = $props.Title
    album = $props.AlbumTitle
    app = $session.SourceAppUserModelId
    position = [math]::Round($timeline.Position.TotalSeconds, 2)
    duration = [math]::Round($timeline.EndTime.TotalSeconds, 2)
    art = $art
    artError = $artError
  } | ConvertTo-Json -Compress
  Emit $json
}
"#;

/// Salto a un punto del brano: la posizione si dà in tick da 100 ns.
const SEEK: &str = r#"
if ($null -ne $session) {
  $ticks = [long]([TimeSpan]::FromSeconds({seconds}).Ticks)
  $null = Await ($session.TryChangePlaybackPositionAsync($ticks)) ([bool])
}
"#;

/// Comandi di riproduzione: `play-pause`, `next`, `previous`.
const COMMAND: &str = r#"
if ($null -ne $session) {
  switch ('{action}') {
    'play-pause' { $null = Await ($session.TryTogglePlayPauseAsync()) ([bool]) }
    'next' { $null = Await ($session.TrySkipNextAsync()) ([bool]) }
    'previous' { $null = Await ($session.TrySkipPreviousAsync()) ([bool]) }
  }
}
"#;

/// Lo script che resta vivo: rilegge la sessione a ogni giro, così seguire un
/// cambio di lettore non costa un nuovo processo.
fn stream_script() -> String {
    let mut script = String::from(PRELUDE);
    script.push_str(
        "while ($true) {\n  try { $session = $manager.GetCurrentSession() } catch { $session = $null }\n",
    );
    script.push_str(METADATA);
    script.push_str("  Start-Sleep -Milliseconds 700\n}\n");
    script
}

/// JSON con lo stato del lettore attivo, `{}` quando non c'è.
pub fn metadata() -> Result<String, String> {
    let mut script = String::from(PRELUDE);
    script.push_str("$session = $manager.GetCurrentSession()\n");
    script.push_str(METADATA);
    run("nokk-media-read", &script)
}

/// Preme il comando sul lettore attivo; se non c'è, non fa niente.
pub fn command(action: &str) {
    let mut script = String::from(PRELUDE);
    script.push_str("$session = $manager.GetCurrentSession()\n");
    script.push_str(&COMMAND.replace("{action}", action));
    let _ = run("nokk-media-cmd", &script);
}

/// Sposta la riproduzione al secondo indicato.
pub fn seek(seconds: f64) {
    let position = format!("{:.3}", seconds.max(0.0));
    let mut script = String::from(PRELUDE);
    script.push_str("$session = $manager.GetCurrentSession()\n");
    script.push_str(&SEEK.replace("{seconds}", &position));
    let _ = run("nokk-media-seek", &script);
}

/// Tiene un processo PowerShell vivo e manda ogni riga JSON che scrive. Se il
/// processo muore riparte, con una lettura singola nel frattempo.
pub fn spawn_reader(tx: Sender<String>) {
    std::thread::spawn(move || loop {
        if let Ok(path) = write_script("nokk-media-stream", &stream_script()) {
            let mut command = Command::new("powershell");
            command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&path)
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            if let Ok(mut child) = command.spawn() {
                if let Some(stdout) = child.stdout.take() {
                    let mut reader = std::io::BufReader::new(stdout);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let text = line.trim().trim_start_matches('\u{feff}').trim();
                        // Solo gli oggetti JSON: eventuali avvisi di PowerShell no.
                        if text.starts_with('{') && tx.send(text.to_owned()).is_err() {
                            let _ = child.kill();
                            return;
                        }
                        line.clear();
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        // Nessun flusso utilizzabile: almeno una lettura, poi si riprova.
        if let Ok(text) = metadata() {
            if tx.send(text).is_err() {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn write_script(name: &str, script: &str) -> Result<std::path::PathBuf, String> {
    let path = std::env::temp_dir().join(format!("{name}.ps1"));
    // Il BOM dice a PowerShell che lo script è UTF-8.
    let mut body = String::from("\u{feff}");
    body.push_str(script);
    std::fs::write(&path, body).map_err(|error| format!("Script non scrivibile ({error})"))?;
    Ok(path)
}

/// Esegue lo script una volta sola e restituisce l'uscita standard.
fn run(name: &str, script: &str) -> Result<String, String> {
    let path = write_script(name, script)?;
    let mut command = Command::new("powershell");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&path);
    // Nessuna finestra nera che lampeggia a ogni aggiornamento.
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .map_err(|error| format!("PowerShell non disponibile ({error})"))?;
    let text = String::from_utf8_lossy(&output.stdout)
        .trim_start_matches('\u{feff}')
        .trim()
        .to_owned();
    if output.status.success() {
        Ok(text)
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        let line = detail.lines().next().unwrap_or("").trim();
        Err(if line.is_empty() {
            format!("Controlli media non disponibili (uscita {})", output.status)
        } else {
            line.chars().take(160).collect()
        })
    }
}
