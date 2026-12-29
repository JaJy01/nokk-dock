//! NOKK in Rust: la barra in alto (notch) e la finestra «Chiedi a NOKK».
//!
//!     dock-rs                     barra compatta, si apre al passaggio del mouse
//!     dock-rs --ask-window        finestra di richiesta
//!     dock-rs --ask-window --voice  pannello vocale (registra e chiede a voce)
//!     dock-rs --small-window      finestra piccola in basso (wake word)
//!     dock-rs --opaque            senza trasparenza (server senza compositor)
//!
//! La configurazione è `dock.json` (XDG su Linux, APPDATA su Windows).

// Su Windows niente finestra di console, né in release né in debug: il
// programma è solo interfaccia. I test restano su console così si vede l'esito.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod api;
mod assistant;
mod ask;
mod boards;
mod calendar;
mod capture;
mod ics;
mod data;
mod desktop;
mod dock;
mod fallback;
mod extensions;
mod extension_store;
mod tools;
mod launcher;
mod native;
mod news;
mod received;
mod phonlet;
mod power;
mod small;
mod speech;
mod tasks;
mod voice;

/// Su Windows i controlli media passano da PowerShell e WinRT.
#[cfg(windows)]
mod media_windows;

fn main() -> eframe::Result {
    #[cfg(windows)]
    crate::native::enable_dpi_awareness();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--small-window" || arg == "--ask-window") {
        return ask::run();
    }
    if args.iter().any(|arg| arg == "--launcher") {
        return launcher::run(args.iter().any(|arg| arg == "--toggle"));
    }
    dock::run(args.iter().any(|arg| arg == "--opaque"))
}
