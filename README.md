# NOKK Dock

Dock da scrivania per NOKK: una barra in stile notch con musica, meteo, sistema,
ora, appunti, il launcher in stile Raycast (ricerca fuzzy, app, comandi,
calcolatrice, timer e sveglie, conversioni, hash, UUID, password, JSON, date,
processi, file, azioni con Tab, estensioni con script e aiuto con «?») e una
finestra «Chiedi a NOKK», scritta in Rust con `egui`/`eframe`.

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
- Per la voce: Python 3.10 o successivo e l'ambiente in `dock-rs/voice`
  (`pip install -r voice/requirements.txt`). Nessuna GPU dedicata necessaria:
  senza CUDA il riconoscimento vocale gira su CPU. Il primo avvio scarica i
  modelli vocali (circa 0,6 GB).

Su PC modesti il dock resta leggero (circa 0,5% di un core e 220 MB di RAM a
riposo). La voce e il modello AI restano caricati solo durante un uso diretto
lungo (finestra di conversazione o impostazioni aperte); dopo una chiamata
breve si liberano da soli e durante un gioco a schermo intero resta attivo solo
il listener della wake word, con priorità abbassata. Dettagli in
[`dock-rs/README.md`](dock-rs/README.md).

## Come cambiare il modello di NOKK

Il modello AI si sceglie dalla pagina web di NOKK (<http://127.0.0.1:8000>):
**Impostazioni → Modello AI**. Lì vedi il modello in uso e l'elenco dei modelli
del server NOKK (da <https://nokk.dpdns.org/api/models>, oppure da Ollama locale
se il sito non risponde). Scegli, premi **Salva modello** e la scelta vale
subito per NOKK e per la pagina web: è una sola impostazione nel `config.json`
del server, non un valore separato nel dock. Al primo avvio NOKK propone un
modello adatto al PC (`gemma4:e2b-8k` con GPU dedicata, `qwen3.5:2b-8k` senza),
che puoi cambiare quando vuoi. Il dock usa il modello del server NOKK e non ha
un'impostazione sua.

## Privacy dell'audio

L'audio resta sul PC. Nessun audio viene salvato. Prima di «hey nokk» non
viene registrato nulla: il microfono ascolta solo in memoria per riconoscere
la frase di attivazione. Anche la domanda successiva viene trascritta in
memoria e arriva a NOKK solo come testo.

## Documentazione

Dettagli, schermate e tasti sono in [`dock-rs/README.md`](dock-rs/README.md).
