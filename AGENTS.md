# Istruzioni per chi lavora su NOKK Dock

Questo repository contiene **solo** il dock da scrivania di NOKK, in Rust. Il
server NOKK vive nel repository `ai` (<https://github.com/MrFranz2010/ai>): non
aggiungere qui file del server e non modificare l'API.

- Il codice sta in `dock-rs/src/`: `dock.rs` (barra e pannello), `data.rs`
  (musica, meteo, sistema), `ask.rs` (finestra «Chiedi a NOKK»), `desktop.rs`
  (controllo del desktop nella dock: screenshot, OCR, mouse, tastiera),
  `media_windows.rs` (copertina e stato del lettore su Windows), `native.rs`
  (autostart, tray).
- Configurazione: `dock.json`. Non inserire chiavi API o password nel repository.
- Build e prova: `cd dock-rs && cargo build --release`. Il dock usa la stessa API
  del server (`/api/chat`, `/api/jobs/{id}`, `/api/weather`, `/api/updates`).
