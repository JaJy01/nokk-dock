# NOKK Dock

Dock da scrivania per NOKK: una barra in stile notch con musica, meteo, sistema,
ora, appunti e una finestra «Chiedi a NOKK», scritta in Rust con `egui`/`eframe`.

Ha il proprio repository e non fa parte del repository web di NOKK
(<https://github.com/MrFranz2010/ai>): si collega al server NOKK locale o
all'hosting, come gli altri client.

## Avvio

```bash
cd dock-rs
cargo run --release
```

La barra legge `dock.json` (accanto all'eseguibile o in `%APPDATA%\NOKK`), si
ritira quando un'altra finestra è a schermo intero e può partire con Windows.
Su Windows non apre nessuna finestra di console e non si vede nella barra delle
applicazioni: sta nella tray vicino all'orologio, dove il clic destro apre il
menu con «Chiedi a NOKK» ed «Esci». Il primo avvio chiede l'indirizzo del server
NOKK, la chiave API e le sezioni da mostrare.

## Requisiti

- Windows 10 o 11 per la copertina dei brani e la cattura dello schermo.
- Toolchain Rust stabile (`rustc` 1.85 o successivo).
- Un server NOKK raggiungibile.

## Documentazione

Dettagli, schermate e tasti sono in [`dock-rs/README.md`](dock-rs/README.md).
