# Dock di NOKK — Rust

La barra in stile notch, il launcher in stile Raycast con le estensioni e la
finestra «Chiedi a NOKK», scritti in Rust con `egui`/`eframe`, senza Python:
leggono `dock.json`, interrogano l'API di NOKK e disegnano tutto da sole.

Il dock ha il proprio repository (`nokk-dock`): qui c'è solo questa versione
Rust, senza il server NOKK.

**Versione corrente:** 0.5.10 — wake word Phonlet apre la schedina, beep e stato «Ti ascolto…», dock visibile durante l'ascolto
su Windows: la dock si nasconde quando una finestra copre la sua zona e resta
visibile sul desktop e quando il mouse è sulla dock.

**Stato:** barra e finestra funzionano per intero: pillola compatta con la
copertina del brano, pannello a schede (musica, meteo, sistema, ora, appunti,
NOKK), cattura dello schermo con lo scatto già allegato alla domanda. La barra
si ritira quando un'altra finestra è a schermo intero, può partire con Windows e
si ricarica dalle impostazioni senza chiudere il programma.

![Barra compatta](screenshot-compact.png)

![Barra aperta sulla scheda Musica](screenshot-dock.png)

## Perché Rust

Tk disegna bordi, chip e angoli a pixel interi: la barra sembrava «pixelata» e
il pannello restava squadrato. Con `egui` forme, bordi e testo passano da un
renderer con antialiasing, gli angoli sono arrotondati davvero e la finestra non
ha barra del titolo: lo sfondo è trasparente e dentro ci stanno la pillola e il
pannello con raggio 22.

## Requisiti

- toolchain Rust (`rustc` 1.100, `eframe` 0.37, `ureq` 3.5);
- Linux con X11 e OpenGL (va bene anche software: `LIBGL_ALWAYS_SOFTWARE=1`);
- per la voce su Windows: Python 3.10 o successivo, `pip install -r voice/requirements.txt`
  in `voice/.venv`, circa 0,6 GB di disco per i modelli e nessuna GPU dedicata
  (vedi [Voce e PC modesti](#voce-e-pc-modesti));
- comandi di sistema, se ci sono si usano, altrimenti la scheda lo dice:

| Comando | Serve per | Scheda |
| --- | --- | --- |
| `playerctl` | brano, artista, stato, durata, controlli | Musica |
| `xclip` | testo negli appunti su X11 | Appunti |
| `wl-paste` | testo negli appunti su Wayland | Appunti |
| `grim` | scatto su Wayland | Cattura |
| `scrot`, `gnome-screenshot`, `spectacle` o ImageMagick (`import`) | scatto su X11 | Cattura |

Il meteo non usa comandi: parla direttamente con Open-Meteo (`ureq`), geocodifica
della città e previsione oraria. La batteria si legge da `/sys/class/power_supply`.

Su Windows `playerctl` non esiste: la scheda Musica legge i **controlli media di
sistema** (SMTC), gli stessi dei tasti multimediali. Se ne occupa `src/media_windows.rs`,
che scrive in `%TEMP%` uno script PowerShell e lo tiene **vivo**: un solo processo
manda una riga JSON ogni 700 ms (avviarne uno a ogni lettura costava secondi di
`Add-Type` e WinRT, ed è per questo che il brano arrivava con molto ritardo). Se
il processo muore, il thread lo riavvia e nel frattempo fa una lettura singola.

Da lì arrivano brano, artista, album, stato, posizione e anche la copertina,
salvata una volta sola in `%TEMP%\nokk-art-<hash>.png` e letta come qualsiasi
altra immagine (PNG, JPEG o BMP). Il flusso WinRT va **convertito con un cast
esplicito** all'interfaccia (`IRandomAccessStreamWithContentType`): l'oggetto che
torna da `Await` è un `__ComObject` senza `Size` né `GetInputStreamAt` finché non
lo si casta. Poi i byte si leggono con `WindowsRuntimeStreamExtensions` e, se
non basta, a blocchi con `DataReader`. Se resta vuoto viene riscritto al
tentativo dopo, e se la copertina non arriva il motivo compare scritto sotto il
brano nella scheda Musica (oltre che con `NOKK_DOCK_DEBUG=1`).

Se il player non offre una copertina leggibile il dock la **cerca per artista e
titolo** su un thread suo: prima Deezer (`api.deezer.com/search`, copertina a
500 px, trova anche il catalogo italiano che iTunes non ha), poi iTunes
(`itunes.apple.com/search`, 600 px). Così la copertina arriva anche quando il
flusso WinRT non si lascia convertire. La ricerca parte una volta per brano,
non blocca né la barra né i dati, e se nessuna delle due trova niente la scheda
lo dice (“copertina non trovata per questo brano”).

Il risultato viene usato **solo se artista e titolo combaciano** (maiuscole,
punteggiatura e code tipo `(feat. …)` o ` - Inedito` non contano): meglio il
riquadro con la nota che la copertina di un'altra canzone. La ricerca prova il
titolo intero, poi la versione ripulita, poi il solo titolo con l'artista
ancora da verificare. La copertina tonda negli angoli: raggio 14 nel pannello,
8 nella pillola. I pulsanti indietro/play-pausa/avanti chiamano gli
stessi controlli, quindi funzionano con Spotify, VLC, i browser e così via.

## Voce e PC modesti

Il dock ascolta in sottofondo la parola di attivazione e trascrive le domande
con un servizio locale (`voice/voice_server.py`, `127.0.0.1:8010`). Su Windows
il dock lo avvia da solo se non è già acceso. Per prepararlo una volta sola:

```bash
cd dock-rs/voice
python -m venv .venv
.venv\Scripts\pip install -r requirements.txt
```

Al primo uso il servizio scarica da solo i modelli vocali (circa 0,6 GB in
tutto, serve internet solo quella volta).

L'audio resta sul PC. Nessun audio viene salvato. Prima di «hey nokk» non
viene registrato nulla: il microfono ascolta solo in memoria per riconoscere
la frase di attivazione. Anche la domanda successiva viene trascritta in
memoria e arriva a NOKK solo come testo.

### Motori vocali opzionali (0.5.0)

Entrambi restano disattivati di base: chi non cambia le impostazioni non
si accorge di nulla. Le scelte si fanno in Impostazioni → Voce.

- **TinyASR (Rust)** — motore di trascrizione on-device (GPL-3.0-or-later).
  Impostazioni → «Motore del parlato»: «Predefinito (servizio Python)» o
  «TinyASR (Rust)». Con TinyASR scelto, il parlato si trascrive dentro il
  dock e al servizio Python si chiede solo la wake word (o niente); la
  trascrizione arriva a NOKK come testo, esattamente come oggi, senza audio
  salvato o inviato. Per scaricare il modello si preme «Scarica modello
  (~35 MB)»: nessun download automatico. I file finiscono accanto agli altri
  dati del dock, in `<config>/tinyasr/`: `en-es-it-pt.tzf` e
  `silero_vad.onnx` (il pacchetto `en-es-it-pt` copre anche l'italiano).
  Sorgente: https://huggingface.co/TelegramMessenger/TinyASR e
  https://github.com/dkaraush/tinyasr. Se il modello manca o è rotto, il dock
  usa il predefinito e lo dice in una riga.
  **Licenza:** TinyASR è GPL-3.0. Attivandolo valgono i termini GPL-3.0:
  https://github.com/dkaraush/tinyasr

- **Phonlet Wake** — rilevamento della wake word per qualsiasi frase
  (PolyForm Noncommercial, uso personale gratuito).
  Impostazioni → «Motore della wake word»: «Predefinito» o «Phonlet Wake».
  Con Phonlet Wake scelto si scelgono il file `keywords.json` (generato una
  volta su https://phonletai.com/generator) e il modello (file `.pwake`), e
  si regola la sensibilità con lo slider. Se i file mancano, resta il
  predefinito con una riga di spiegazione. Niente account e niente chiavi.
  Su Windows serve `kws_engine.dll` sul percorso di ricerca (stessa cartella
  del modello o del dock): il collegamento è dinamico a runtime, la build non
  dipende da file nativi. Sorgente: https://github.com/phonlet-ai/wake

**Come tornare indietro:** rimetti «Predefinito (servizio Python)» e
«Predefinito» nelle due tendine, oppure cancella le chiavi `speech_engine`,
`wake_engine`, `phonlet_model_path` e `phonlet_keywords_path` da `dock.json`.
Il modello TinyASR si può cancellare dalla cartella `tinyasr/`.

## Calendario: rotte NOKK usate

- `GET /api/v1/calendar/events?from=YYYY-MM-DD&to=YYYY-MM-DD` con header
  `X-API-Key`: restituisce `{ "events": [ { "id", "title", "start"
  (ISO, con o senza ora), "end", "location", "all_day" } ] }`. Il dock accetta
  anche le chiavi `items` o `data`, e `summary`/`name` al posto di `title`.
- `POST /api/v1/calendar/events` con header `X-API-Key` e corpo JSON
  `{ "title", "start", "end", "location", "all_day" }`: crea un evento. Se la
  rotta non esiste (404/405), il dock salva l'evento in locale
  (`calendar-local.json`) e lo dice chiaramente.

Il dock legge anche calendari pubblici ICS (HTTPS, Google/Apple) incollando il
link in Impostazioni → Calendario ICS; gestisce ricorrenze giornaliere e
settimanali (RRULE DAILY/WEEKLY con BYDAY, INTERVAL, COUNT, UNTIL) ed EXDATE.

## Task: rotte NOKK usate

- `GET /api/v1/tasks` → `{ "tasks": [ { "id", "title", "done", "due"
  (ISO, opzionale), "priority" (0/1/2), "updated_at" } ] }`
- `POST /api/v1/tasks` con corpo `{ "title", "due", "priority" }` →
  `{ "id", "updated_at" }`
- `PATCH /api/v1/tasks/{id}` con corpo `{ "title", "done", "due",
  "priority", "updated_at" }`
- `DELETE /api/v1/tasks/{id}`

Se il server non è configurato o non risponde, le task restano in locale
(`tasks.json`) e si allineano quando il server torna raggiungibile (vince la
modifica più recente per `updated_at`). Il timer Pomodoro (default 25/5 min,
configurabili in Impostazioni) gira anche con la dock ridotta. Nelle impostazioni, **Ascolto** spegne
e riaccende la wake word (spento, il microfono viene rilasciato): il segno del
microfono nella barra e nell'intestazione del pannello indica che l'ascolto è
attivo; a schermo intero resta solo un piccolo segno in alto a destra.

Requisiti minimi per la voce: CPU con 4 core e 8 GB di RAM (circa 0,5 GB con
la wake word e il parlato caricati insieme); nessuna GPU dedicata. Il
comportamento cambia così:

| | Con GPU CUDA | Senza GPU dedicata |
| --- | --- | --- |
| Parola di attivazione («hey nock») | `base` su CPU | `base` su CPU |
| Parlato (domanda, slang) | large-v3-turbo su GPU | `small` int8 su CPU |
| Memoria della voce a riposo | nessun modello caricato | nessun modello caricato |

La parola di attivazione usa sempre il modello leggero `base` (circa 0,3–0,4 s
a caldo; 0,7–1 s se deve prima caricarlo). Il parlato su CPU usa `small` int8
(circa 1 s a caldo; circa 2 s a freddo compreso il caricamento) con un prompt di
frasi comuni e nomi («che ore sono», «che tempo fa», «accendi la luce»,
«Franz», «Vivaldi»…) e hotwords per slang e nomi: così le frasi corte e i nomi
restano fedeli anche con voce bassa o rumore di fondo. Di base il servizio voce
non tiene caricato nessun modello e non consuma CPU (~0% medio): wake e parlato
si caricano solo quando servono.

### Uso lungo, chiamate brevi e gioco

- **Uso diretto lungo** (finestra «Chiedi a NOKK» aperta, compresi i 10 secondi
  di conversazione continuata, pannello impostazioni del dock aperto o pagina
  web di NOKK in primo piano): il dock manda `POST /power` con `warm: true` e i
  modelli vocali e il modello AI restano caricati.
- **Chiamata breve**: quando la finestra si chiude, o alla fine dei 10 secondi,
  il permesso viene rilasciato e parlato, wake word e modello AI vengono
  scaricati subito (Ollama entro circa 2 s).
- **Gioco a schermo intero**: il dock lo riconosce da solo (finestra in primo
  piano che copre lo schermo, nessuna configurazione) e manda `game: true`.
  Resta attivo solo il listener della wake word: il parlato e il modello AI
  vengono liberati, la priorità di dock, NOKK e servizio voce scende sotto la
  norma e gli scheduler di NOKK restano in pausa. La wake word funziona lo
  stesso (0,7–1 s a freddo, 0,3 s a caldo) e il resto si ricarica quando
  serve. Alla chiusura del gioco tutto torna normale e la wake word si
  scarica.
- Senza richieste la wake word si scarica dopo 60 secondi
  (`NOKK_STT_IDLE_SECONDS`), il parlato dopo 20
  (`NOKK_STT_SPEECH_IDLE_SECONDS`).
- Il permesso ha una scadenza (45 s per `warm`, 15 s per `game`, rinnovata dal
  dock): se un processo si chiude all'improvviso, i modelli si liberano da soli.

Variabili d'ambiente utili (tutte facoltative):

| Variabile | Default | Effetto |
| --- | --- | --- |
| `NOKK_STT_MODEL_WAKE` | `base` | modello faster-whisper per la parola di attivazione (`NOKK_STT_MODEL` è il nome storico) |
| `NOKK_STT_MODEL_SPEECH` | `small` | modello per il parlato quando non c'è CUDA |
| `NOKK_STT_MODEL_ACCURATE` | vuoto | forza un modello preciso per il parlato (su CPU, int8) |
| `NOKK_STT_DEVICE` | automatico | `cpu` esclude CUDA, `cuda` lo forza |
| `NOKK_STT_IDLE_SECONDS` | `60` | secondi di inattività prima di scaricare la wake word (0 = mai) |
| `NOKK_STT_SPEECH_IDLE_SECONDS` | `20` | secondi di inattività prima di scaricare il parlato (0 = mai) |
| `NOKK_STT_PORT` | `8010` | porta locale del servizio voce |
| `NOKK_STT_LANGUAGE` | `it` | lingua della trascrizione |

## Compilazione e avvio

```bash
cd dock-rs
cargo build --release          # binario in target/release/dock-rs (.exe su Windows)
./target/release/dock-rs        # barra
./target/release/dock-rs --ask-window   # solo la finestra «Chiedi a NOKK»
```

Opzioni della riga di comando:

| Argomento | Valore | Effetto |
| --- | --- | --- |
| `--ask-window` | — | apre la finestra di richiesta invece della barra |
| `--question` | testo | precompila il campo della barra (solo ask) |
| `--image` | percorso di un'immagine | allega lo screenshot (solo ask) |
| `--ask` | — | invia subito la domanda iniziale all'avvio (solo ask) |
| `--capture` | — | apre la finestra con lo schermo già catturato e allegato |
| `--config` | percorso | usa un `dock.json` diverso da quello di sistema |
| `--opaque` | — | finestra senza trasparenza: serve su server senza compositor (Xvfb) |
| `--launcher` | — | apre solo il launcher in stile Raycast (con `--toggle` lo chiude se è già aperto) |

Esempio: `cargo run --release -- --ask-window --image shot.png --question "Che vedi?" --ask`

## La barra

La finestra nasce come **pillola compatta** di 376×46, ancorata in alto al centro
dello schermo, senza bordi e sempre sopra le altre. Mostra un'icona, una riga
riassuntiva (brano in ascolto oppure «Nessuna traccia»), il livello di rete o
batteria e l'ora.

- Quando il puntatore entra nella pillola la finestra si **espande** a 560×306 e
  mostra il pannello: intestazione con la scheda attiva, riga di chip per
  cambiare scheda, contenuto.
- L'apertura e la chiusura sono **animate**: il pannello cresce (o si ritira)
  in 220 ms con una curva morbida in entrata e in uscita, mentre il contenuto
  della pillola si spegne e quello del pannello compare in dissolvenza. Anche
  il passaggio del mouse su chip e pulsanti si accende in 120 ms.
- La finestra passa alla misura piena **una volta sola**, all'inizio
dell'animazione, e ci resta finché è finita: il disegno cresce dentro di lei,
che nei 220 ms in più è solo trasparente. Ridimensionare la finestra a ogni
fotogramma era la causa degli scatti su Windows.
- Quando il puntatore esce la finestra si **richiude** dopo 450 ms, così il
  pannello non sparisce mentre lo si attraversa.
- La finestra si sposta da sola tenendosi agganciata in alto, dove dice
  `layout.anchor`. Se il sistema non applica subito la misura chiesta, il dock
  se ne accorge e la richiede: la pillola non resta mai tagliata.
- Su Windows il binario non apre nessuna finestra di console, né in release né
  in debug (il crate è compilato come programma con interfaccia,
  `windows_subsystem = "windows"`; solo i test restano su console) e
  il dock **non compare nella barra delle applicazioni né in Alt+Tab** (è una
  finestra strumento, `WS_EX_TOOLWINDOW`): sta nell'area vicino
  all'orologio (tray), con l'icona bianca e nera della N. Clic sinistro
  sull'icona apre o chiude il pannello; clic destro apre il menu con «Apri o
  chiudi il pannello», «Chiedi a NOKK» ed «Esci». Il pulsante «Esci» nelle
  impostazioni chiude il dock e toglie l'icona dalla tray. Anche la finestra
  «Chiedi a NOKK» viene lanciata senza console.
- Attorno alla pillola resta un margine trasparente di 6 px (`layout.margin`, da
  0 a 24): serve agli angoli arrotondati. È spazio **in più**, non tolto al
  disegno: la finestra è pillola + 2× margine, quindi cambiare il margine non
  cambia più la misura né i bordi della barra. Su Windows quel margine faceva vedere la cornice che il sistema
  disegna attorno a ogni finestra, come un secondo rettangolo semitrasparente
  attorno al notch. Il dock la toglie alla radice (`src/native.rs`): la finestra
  dichiara di non avere area non-client, quindi il sistema non ha cornice da
  disegnare né ombra da proiettare, e il bordo chiaro di Windows 11 viene spento
  di nuovo ogni 2 secondi (`DWMWA_BORDER_COLOR` = nessun colore): winit lo
  rimette solo quando cambia attivazione o tema, e chiederlo a DWM a ogni
  fotogramma faceva scattare le animazioni. Inoltre la finestra è ritagliata
  sulla forma arrotondata con `SetWindowRgn`: sugli schermi o driver che
  ignorano l'alpha del contenuto OpenGL, fuori dal pannello non resta un
  rettangolo nero.
- La scorciatoia globale del **launcher** (di base **Ctrl+Alt+Spazio**,
  modificabile in Impostazioni → Launcher) apre e chiude il launcher da
  qualunque programma. Impostazioni → Launcher mostra se è attiva o no e il
  motivo (combinazione non valida, già usata da un altro programma, ecc.) e ha
  il pulsante «Prova scorciatoia». Se un altro programma la occupa il dock
  continua senza e riprova ogni 2 secondi: quando i tasti si liberano la
  scorciatoia torna attiva da sola. La tray continua ad aprire «Chiedi a NOKK».

L'**ingranaggio** in fondo al rail apre le impostazioni (sotto).

Schede (l'ordine segue `widgets` in `dock.json`):

| Scheda | Cosa mostra |
| --- | --- |
| Musica | copertina del player, brano, artista, album, barra di avanzamento con i tempi (`2:03 / 5:37`) **cliccabile e trascinabile** per saltare nel brano, indietro/play-pausa/avanti via `playerctl` |
| Meteo | icona disegnata a mano, temperatura, condizione, città, min/max e ora dell'aggiornamento |
| Sistema | CPU, memoria, disco libero, rete in entrata/uscita e temperatura quando il sistema la espone (letti con `sysinfo`, nessun processo esterno) |
| Ora | orologio grande, data in italiano, batteria e stato di rete |
| Appunti | anteprima del testo negli appunti (con `xclip`/`wl-paste`), lunghezza, righe |
| NOKK | riepilogo della configurazione API, «Apri la finestra» e «Cattura schermo» (lancia `dock-rs --ask-window --capture`) |
| Novità | release e ultimi commit di `MrFranz2010/nokk-dock` letti da GitHub, con data, testo breve e link; in cima c'è lo stato rispetto alla versione in esecuzione («Nuova versione disponibile: vX.Y.Z (hai vA.B.C)», «Sei aggiornato») e il pulsante **Aggiorna**. Un pallino sulla scheda segnala una versione nuova. La cache vale 30 minuti e senza rete resta l'ultima lista salvata |
| Ricevuti | note, link e file mandati dagli altri utenti NOKK con il bot Telegram (`ricevuti.json`): mittente, data e tipo. Clic su una voce: i file si aprono con il programma predefinito (se sono salvati su questo PC), i link nel browser, le note si copiano. In cima ci sono **Segna come letti** (riscrive `ricevuti-visti.json`) e **Aggiorna**. Una voce nuova fa comparire un avviso nella dock (clic per aprire questa scheda) e un avviso di sistema; un pallino sulla scheda segnala le voci non ancora segnate come lette |

Le icone (nota, sole, luna, nuvola, pioggia, neve, lampo, nebbia, batteria,
appunti, NOKK) sono disegnate con le forme di `egui`: niente file, niente font
di icone, quindi non c'è rischio di glifi mancanti sui sistemi senza font giusti.

## Launcher in stile Raycast

La scorciatoia globale (di base **Ctrl+Alt+Spazio**, modificabile in Impostazioni
→ Launcher) apre il launcher al posto della vecchia finestra vocale: un secondo
tocco la apre se è chiusa e la chiude se è aperta. È una finestra senza cornice,
centrata in alto (circa 20% dall'alto), larga 720 px (regolabile), scura e
arrotondata con ombra, con il campo di ricerca in cima, i risultati raggruppati
per sezione e in fondo i tasti **Invio Esegui**, **Tab Azioni**, **Esc Chiudi**.
Si apre in primo piano con il cursore nella ricerca, si chiude con Esc o con un
clic fuori, si può trascinare; la barra notch/dock, le sue schede e la tray
restano come prima.

| Tasto | Cosa fa |
| --- | --- |
| Frecce su/giù | cambiano il comando (o l'azione) scelto |
| Invio | esegue il comando scelto; per spegnimento, riavvio e conferme chiede una seconda Invio |
| Tab o Ctrl+Invio | apre il pannello azioni del comando scelto (Copia, Apri cartella, Esegui come amministratore, azioni secondarie); Tab o Esc torna ai risultati |
| Esc | chiude prima le azioni, poi il launcher; dentro un elenco (estensioni, processi, file, aiuto) torna alla lista precedente |

La ricerca è **fuzzy** su titolo, sottotitolo e parole chiave: evidenzia le
lettere trovate, ordina per qualità del match più uso recente (gli id usati
stanno in `launcher.recent` di `dock.json`) e mostra al massimo 12 risultati in
sezioni. I comandi stanno in un registro generico (`src/launcher.rs`: id, titolo,
sottotitolo, icona, categoria, parole chiave, azione, azioni secondarie), così
se ne aggiungono senza toccare l'interfaccia.

Comandi del primo giro:

- **Chiedi a NOKK**: apre la chat di sempre; con «chiedi <testo>» la precompila.
- **App del menu Start**: le scorciatoie `.lnk` di Windows si leggono all'avvio e
  si mettono in cache in `launcher-apps.json`; Invio le lancia, nel pannello
  azioni c'è «Apri cartella» e «Esegui come amministratore».
- **Ricerca web**: Google, YouTube, Wikipedia, GitHub con «g», «yt», «wiki»,
  «gh», «google», «youtube»… oppure «cerca su google <testo>»; con testo libero
  il launcher propone anche «Cerca su Google» e «Chiedi a NOKK».
- **Calcolatrice**: «12*(3+4)» mostra 84 e Invio copia il risultato; «15% di 80»
  calcola la percentuale. Il parser è scritto a mano (nessun eval di script) e
  rifiuta input strani.
- **Sistema**: blocca schermo, sospendi, spegni, riavvia (spegnimento e riavvio
  chiedono conferma), Gestione attività, Impostazioni Windows, cattura schermo.
- **Musica**: play/pausa, successivo, precedente, apri Spotify e «riproduci la
  playlist <nome> su spotify» con la logica del controllo del desktop.
- **Appunti**: mostra il testo copiato, Invio lo copia, nel pannello azioni
  «Apri come testo» lo apre in un file temporaneo.
- **Controllo del desktop** (se acceso in Impostazioni): leggi schermo (OCR),
  apri Blocco note, elenca finestre, scrivi testo, ferma l'azione.
- **Novità**: «Novità» o «Aggiornamenti» apre l'elenco di release e ultimi
  commit di `MrFranz2010/nokk-dock` letti da GitHub. In cima c'è «Aggiorna»,
  poi lo stato («Nuova versione disponibile: vX.Y.Z (hai vA.B.C)» oppure «Sei
  aggiornato»), le release e i commit di `main`; Invio su una voce apre il link
  nel browser. La cache sta in `novita-cache.json` accanto a `dock.json` e vale
  30 minuti: GitHub non si chiama a ogni apertura. Senza rete si mostra
  l'ultima lista salvata con il messaggio dell'errore. La voce del launcher
  prende un pallino quando c'è una versione nuova. Il token è facoltativo
  (`github.token` in `dock.json`, oppure la variabile `GITHUB_TOKEN`): senza
  token le chiamate sono pubbliche.
- **Ricevuti**: «Ricevuti» apre l'elenco di note, link e file mandati dagli
  altri utenti NOKK con il bot Telegram. In cima c'è «Segna come letti»; le
  voci sono dalla più recente, con tipo, mittente e data. Invio su una voce
  apre il file con il programma predefinito (se è salvato su questo PC), apre
  il link nel browser o copia il testo. La voce del launcher prende un pallino
  quando ci sono voci non ancora viste.
- **Estensioni**: i comandi delle estensioni installate compaiono nella sezione
  «Estensioni» (vedi sotto).

## Comandi in più

Oltre ai comandi del primo giro, il launcher riconosce dal testo scritto (o da
una voce del registro) i comandi seguenti. La guida completa con tutte le
scorciatoie e le parole chiave è nel launcher: scrivi **`?`** oppure scegli
**Aiuto** (Invio apre l'elenco navigabile; Esc torna indietro).

- **Calendario**: «calendario», «eventi», «evento» aprono il calendario dentro il launcher con la stessa interfaccia del widget (mese, giorno scelto a sinistra con numero grande ed eventi, griglia a destra con oggi in un cerchio); clic su un giorno aggiorna gli eventi. Dal pannello azioni (Tab) si può aprire la scheda Calendario nella dock. Lettura eventi dal server NOKK, locali e ICS, con aggiornamento dopo le modifiche fatte nella dock.
- **Task**: «task», «attività», «da fare» aprono il task manager dentro il launcher: elenco delle attività con casella per completarle, aggiunta, modifica e cancellazione. Funziona anche senza server, salvando in locale; si sincronizza con `/api/v1/tasks` quando NOKK è raggiungibile. Dal pannello azioni (Tab) si può aprire la scheda Task nella dock.
- **Timer e sveglie**: «timer 5 min», «timer 90s», «timer 2 ore», «timer 1 h 30 min»,
  «t 5m»; «sveglia 7:30», «a 07:30», «alarm 7:30» (suona oggi se l'ora è ancora
  avanti, altrimenti domani). I promemoria stanno in `reminders.json` accanto a
  `dock.json`; un thread del processo NOKK Dock controlla ogni mezzo secondo,
  anche con la barra nascosta o il launcher chiuso, e alla scadenza manda un
  avviso di sistema (fumetto nella tray su Windows, `notify-send` su Linux).
  Prima di mostrare l'avviso toglie il timer da `reminders.json` (con il
  lucchetto `reminders.lock`), così avvisa una sola volta. Se il processo è
  chiuso del tutto, i timer restano nel file: quelli scaduti avvisano una volta
  alla riapertura. I timer attivi compaiono come risultati (sezione «Timer»,
  anche a ricerca vuota): Invio li annulla. Annulla anche la sveglia già
  scaduta? No: se non c'è più vuol dire che è già suonata.
- **Conversioni di unità**: «10 km in miglia», «25 gradi in fahrenheit», «2 ore in minuti», «72 f in c», «1 gb in mb»,
  «100 km/h in mph», «1 h in min», «-40 f in c», «1,5 km in m», con le forme
  brevi «u 10km mi», «converti 5 kg in lb». Lunghezze, pesi, temperature,
  velocità, dati (1 KB = 1024 byte, come Windows) e tempo; Invio copia il
  risultato. Le unità sconosciute o di categorie diverse non danno risultato.
- **Hash**: «md5 testo», «sha1 testo», «sha256 testo», «hash testo» (mostra
  tutti e tre), «hash file <percorso>», «md5 file <percorso>»… MD5, SHA-1 e
  SHA-256 sono implementati in `src/tools.rs` (nessun servizio esterno); il
  file si legge a blocchi in un thread (streaming: va bene anche per file da
  GB) e l'hash finisce negli appunti.
- **UUID**: «uuid» (o «uuid v4», «genera uuid») genera un UUID versione 4 e
  Invio lo copia.
- **Password**: «password» (16 caratteri, maiuscole e numeri), «password 20
  simboli», «password 24», «password 32 solo minuscole», «password 12 senza
  simboli», «genera password 32 maiuscole numeri simboli». Lunghezza 4–128;
  c'è sempre almeno un carattere per ogni gruppo scelto.
- **JSON**: «json {"a":1}», «formatta json …» (indentato), «minifica json …»,
  «json min …»; un JSON rotto compare come «JSON non valido» con l'errore e si
  può copiare.
- **Ora e data**: «ora», «che ore sono», «data», «oggi»; «che giorno era il
  12/03/2020» (anche «2020-03-12» o una data da sola) dice il giorno della
  settimana in italiano; «da 12/03/2020 a 23/12/2026» (o «12/03/2020 -
  23/12/2026») conta giorni, settimane e giorni; «timestamp 1700000000» o un
  numero di 10 cifre dà data locale e UTC, «timestamp 23/12/2026 14:30» dà il
  timestamp Unix.
- **Processi**: «processi» (o «task manager», «gestione attività») apre
  l'elenco dei processi per CPU e memoria; «processo chrome» o «processi chrome»
  filtra per nome; «termina notepad» (o «termina processo notepad») apre
  l'elenco dei processi trovati e Invio, dopo una seconda conferma, li termina.
  L'elenco si legge in un thread con `sysinfo`.
- **File**: «file recenti» apre i file modificati di recente, «file relazione»
  o «cerca file relazione» cerca per nome (senza distinzione di maiuscole)
  nelle cartelle scelte; Invio apre il file, Tab → «Apri cartella» apre la
  cartella che lo contiene. Le cartelle si scelgono in Impostazioni → Launcher
  («Cartelle per i file») e finiscono in `files.folders` di `dock.json`; se
  vuoto si usano Documenti, Download e Scrivania della cartella utente.
- **Appunti**: «copia negli appunti <testo>» (anche «scrivi negli appunti …»)
  scrive il testo negli appunti; il comando «Appunti» di sempre legge quello
  che c'è.
- **Aiuto**: «?», «aiuto», «help» apre l'elenco di tutti i comandi, le
  scorciatoie e le parole chiave.

Titoli e sottotitoli dei risultati stanno su una riga sola e i testi lunghi
(hash, JSON, password, elenchi di processi, file, estensioni, aiuto) si
accorciano con «…»; il testo intero resta sempre in Tab → «Copia». Gli elenchi
oltre 50 voci finiscono con una riga «… e altri N risultati» invece di mostrarle
tutte. L'output degli script resta limitato a 4 MiB.

I lavori lunghi (esecuzione delle estensioni, hash di file, elenchi di
processi, ricerca file) girano in un thread separato: l'interfaccia resta
reattiva e mostra «Elaboro…» o «Eseguo il comando dell'estensione…». La ricerca
fuzzy è la stessa per app, comandi ed estensioni: con 500 app di prova il test
unitario controlla che resti ben sotto il secondo.

## Estensioni

Le estensioni aggiungono comandi al launcher. Ognuna è una cartella in
`%APPDATA%\NOKK\extensions\<nome>\` (su Linux `~/.config/nokk/extensions/`)
con `extension.json` (nome, titolo, descrizione, versione, icona e comandi con
nome, titolo, descrizione, parole chiave, icona, conferma) e uno script tra
`.ps1`, `.bat`, `.cmd`, `.exe`, `.py`. Anche «Chiedi a NOKK» (testo o voce)
esegue in locale i comandi delle estensioni installate quando la frase comincia
con il nome dell'estensione («accordatore aiuto», «accordatore la») o con il
nome di un suo comando unico («accorda il violino»): l'output compare nella
finestra e non serve il server NOKK. Il launcher legge la cartella all'avvio,
la controlla ogni secondo (con cache `extensions-cache.json`) e si aggiorna da
solo quando cambia; in Impostazioni → Estensioni ci sono «Apri cartella»,
«Ricarica», abilita/disabilita, «Rimuovi» e «Apri README». Una cartella rotta
(manifest non valido, script mancante, errore nello script) non ferma il
launcher: l'errore compare come risultato e si può copiare.

Lo script parte con `NOKK_EXTENSION_DIR`, `NOKK_EXTENSION_COMMAND` e
`NOKK_LAUNCHER_QUERY`; scrive il risultato su `stdout` e gli errori su `stderr`.
Il timeout è configurabile (comando, estensione o `extensions.timeout` in
`dock.json`, default 15 secondi) e allo scadere il processo viene terminato.

- **Testo semplice**: tutto `stdout` diventa un risultato unico (Invio lo copia).
- **Elenco navigabile**: una riga JSON per voce con `title`, `subtitle`, `icon` e
  `action` (`command` per eseguire un altro comando dell'estensione, `url`, `open`
  per file/cartelle, `copy`). Il launcher mostra le voci come risultati da
tastiera; Esc torna alla lista precedente.

Tutti i dettagli (manifest, protocollo, come scrivere un'estensione) sono in
[`extensions/README.md`](extensions/README.md). Nel repository ci sono tre
esempi in `extensions/`: `recent-downloads` (file scaricati di recente),
`web-info` (Wikipedia, servizio web pubblico) e `quick-links` (elenco
navigabile con cartelle, siti, copia testo e comando successivo).

### Store delle estensioni

Nel launcher, **Store estensioni** (anche `store estensioni` o `store`) legge
l'elenco da `https://raw.githubusercontent.com/JaJy01/nokk-extensions/main/index.json`
(l'indirizzo si cambia con `extensions.store_index_url` in `dock.json`) e mostra
le estensioni disponibili con titolo, descrizione, versione e stato
(«Installata» o «Non installata»). Invio su una voce la scarica in
`%APPDATA%\NOKK\extensions\<nome>\`; se è già installata chiede conferma prima
di sostituirla. **Ricarica elenco** rilegge l'elenco, e l'elenco viene ricaricato
da solo dopo un'installazione. Nomi, percorsi, numero e dimensione dei file
vengono controllati prima di scrivere qualsiasi cosa; lo scaricamento gira in un
thread a parte, così la finestra resta reattiva. Senza rete l'elenco mostra
«Store non raggiungibile» con il motivo.

## Impostazioni

L'ingranaggio in fondo al rail apre il pannello delle impostazioni: è un po'
più alto degli altri, cresce con la stessa animazione e ogni modifica si vede
subito e finisce in `dock.json`.

![Impostazioni](screenshot-settings.png)

| Voce | Cosa scrive in `dock.json` |
| --- | --- |
| Tema | `theme.preset`: `nokk`, `midnight`, `graphite`, `mint`, `sand` |
| Accento | `theme.accent`: bianco, blu, ambra, menta, arancio o rosa; «automatico» toglie la chiave e torna al colore del preset |
| Voce | `voice.sensitivity` (levetta 1–10, 5 = normale) e `voice.mic` (microfono scelto, vuoto = predefinito del sistema); si salvano e si applicano subito a wake word e parlato. «Prova wake word» ascolta «hey nokk» (accetta anche il suono «nock»), mostra il livello del suono e l'esito; «Controlla livello» mostra se il microfono scelto riceve suono. Se il microfono salvato non c'è più si torna al predefinito senza errori |
| Ascolto | `voice.enabled`: interruttore dell'ascolto della wake word (acceso se manca). Spento, «hey nokk» non apre il pannello e il microfono si libera; riacceso, riparte subito. Il segno del microfono nella barra e nell'intestazione del pannello indica che l'ascolto è attivo; a schermo intero resta solo un piccolo segno in alto a destra |
| Controllo del desktop | `nokk.desktop`: `off` (spento, predefinito), `ask` (chiede conferma nel pannello «Chiedi a NOKK» prima di ogni azione) o `on` (acceso). Vive nella dock e funziona senza server NOKK: screenshot e OCR, mouse, tastiera, app, finestre e WhatsApp. Insieme ci sono il pulsante «Ferma» (arresto immediato) e l'elenco delle ultime azioni (`desktop-log.json`); vale subito, anche a finestra «Chiedi a NOKK» già aperta |
| Launcher | `launcher.hotkey` (si rileva premendo i tasti, come per «Rileva scorciatoia»; sotto ci sono lo stato della scorciatoia e «Prova scorciatoia»), `launcher.width` (larghezza della finestra, 520–980), `launcher.animate` e `launcher.transparent`, `files.folders` (cartelle per «file recenti» e «file <nome>», separate da «;» nel campo, vuoto = Documenti, Download, Scrivania); sotto c'è la spiegazione di Tab (azioni) ed Esc (chiude prima le azioni, poi il launcher) |
| Estensioni | `extensions.disabled` (id delle estensioni disabilitate), `extensions.timeout` (secondi massimi, 3–120) e `extensions.store_index_url` (indirizzo dell'elenco dello store); «Apri cartella», «Ricarica», «Apri README», elenco con abilita/disabilita, «Rimuovi» (chiede conferma) e stato di errore visibile |
| Forma | `layout.notch`: pillola staccata o notch attaccato al bordo superiore; sotto, lo slider `layout.top_gap`, la spaziatura dal bordo dello schermo (solo pillola) |
| Posizione | `layout.anchor`: sinistra, centro o destra |
| Dimensioni | `theme.radius` e `layout.*`: angoli, larghezza e altezza della pillola e del pannello, margine trasparente |
| Comportamento | `layout.auto_hide` (si nasconde a schermo intero) e, su Windows, l'avvio automatico (`HKCU\…\Run`, valore `NOKK Dock`) |
| Versione | versione del crate e commit del binario, «Controlla aggiornamenti» (ultimo commit del ramo), «Ricarica dock.json» ed «Esci» |
| Schede | l'elenco `widgets`: una scheda spenta sparisce dal rail e dalla pillola, l'ultima non si può spegnere |
| Città del meteo | `weather.city`; latitudine e longitudine vengono azzerate e ricalcolate |

Il **modello AI** non si sceglie dal dock: apri la pagina web di NOKK
(<http://127.0.0.1:8000>) → **Impostazioni → Modello AI**, scegli il modello e
premi **Salva modello**. Vale subito per NOKK e per la pagina web (un solo
valore nel `config.json` del server); al primo avvio NOKK propone
`gemma4:e2b-8k` con GPU dedicata o `qwen3.5:2b-8k` senza GPU e lo si può
cambiare quando vuoi. Il dock usa il modello del server e non ha una chiave
`model` in `dock.json`.

Il file viene riscritto in JSON leggibile e con tutte le altre chiavi intatte
(API, timeout, tema: niente va perso). La città cambiata arriva al thread del
meteo, che riparte dal geocodice senza riavviare il dock.

## Cattura dello schermo

Nella finestra «Chiedi a NOKK», sotto la barra della domanda, c'è la scheda
**Allegati** con il pulsante **Cattura schermo**: premuto, la finestra sparisce
per un attimo (così lo scatto non la contiene), cattura tutti i monitor e torna
con l'anteprima allegata al posto del pulsante, più **Riprendi** e **Rimuovi**.
La scheda NOKK della barra fa lo stesso con «Cattura schermo», e anche lì la
barra si nasconde durante lo scatto.

La cattura usa gli strumenti del sistema, senza librerie Rust in più:

| Sistema | Comando |
| --- | --- |
| Wayland | `grim` |
| X11 | `gnome-screenshot`, `spectacle`, `scrot`, `import` (ImageMagick), in quest'ordine |
| Windows | PowerShell con `System.Drawing` (tutti i monitor) |
| macOS | `screencapture -x` |

Lo scatto viaggia come PNG in base64 nel campo `attachments` della richiesta;
se supera i 4 MB viene ridotto a passi del 25% e ricodificato, così resta sotto
il tetto accettato da NOKK. Se nessuno strumento è disponibile la finestra dice
quale installare invece di fallire in silenzio.

## Configurazione

I segreti restano fuori dal repository: le impostazioni si leggono dal file di
configurazione del dock.

| Sistema | Percorso |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/nokk/dock.json` (di solito `~/.config/nokk/dock.json`) |
| Windows | `%APPDATA%\nokk\dock.json` |
| override | variabile `NOKK_DOCK_CONFIG`, oppure `--config /percorso/file.json` |

```json
{
  "nokk": {
    "base_url": "http://127.0.0.1:8000",
    "api_key": "nokk_…",
    "main_api_key": "nokk_…",
    "mode": "",
    "timeout": 240,
    "desktop": "off",
    "ricevuti_path": ""
  },
  "fallback": {
    "enabled": true,
    "api_key_protected": "AQAAANCMnd8…",
    "provider_url": "https://openrouter.ai/api/v1/chat/completions",
    "model": "openrouter/free"
  },
  "weather": {
    "city": "Roma",
    "latitude": null,
    "longitude": null,
    "units": "metric",
    "refresh_minutes": 20
  },
  "theme": {
    "preset": "nokk"
  },
  "layout": {
    "compact_width": 376,
    "compact_height": 46,
    "panel_width": 560,
    "panel_height": 306,
    "anchor": "center",
    "margin": 6,
    "top_gap": 0,
    "auto_hide": false,
    "notch": false
  },
  "launcher": {
    "hotkey": "Ctrl+Alt+Space",
    "width": 720,
    "animate": true,
    "transparent": true
  },
  "extensions": {
    "disabled": [],
    "timeout": 15
  },
  "files": {
    "folders": []
  },
  "github": {
    "token": ""
  },
  "widgets": ["music", "weather", "system", "clock", "clipboard", "nokk", "news", "received"]
}
```

| Chiave | Default | Uso |
| --- | --- | --- |
| `nokk.base_url` | `http://127.0.0.1:8000` | indirizzo di NOKK di ripiego (di solito il server locale), usato come secondo server quando manca `nokk.servers` (slash finali tolti) |
| `nokk.servers` | `https://nokk.dpdns.org`, poi `nokk.base_url` | server NOKK in ordine di priorità, dal preferito al ripiego; niente doppioni. Ogni voce è un indirizzo (stringa) oppure un oggetto `{"url": "…", "api_key": "…"}` con la propria chiave. Una voce stringa del server principale usa `nokk.main_api_key`; una del server in `base_url` usa `nokk.api_key`; ogni altro server senza chiave propria viene saltato. Prima di ogni domanda in «Chiedi a NOKK» si controlla `GET {server}/api/health` con attesa breve (2 s): si usa il primo server con una chiave che risponde e si torna al primo appena torna raggiungibile. Se un server non si raggiunge o non risponde, si passa al successivo; su 401/403 (chiave rifiutata) si passa al successivo con la sua chiave; un altro errore HTTP (per esempio 502/503) non fa cambiare server |
| `nokk.api_key` | vuoto | chiave del server locale in `nokk.base_url`, inviata solo a quel server nell'header `X-API-Key`; senza chiave per nessun server la finestra lo dice e non invia |
| `nokk.main_api_key` | vuoto | chiave separata per il server principale `https://nokk.dpdns.org` (creata sul sito in NOKK → Impostazioni → API). Si imposta da Impostazioni → Server principale NOKK → Chiave API principale; resta in chiaro in `dock.json` e non viene mai mandata al server locale. Se manca, il server principale viene saltato |
| `nokk.mode` | vuoto | modalità passata nel payload (`codice`, `studio`, `analista`) |
| `nokk.timeout` | `240` | secondi massimi di attesa per l'intera richiesta (30–900) |
| `nokk.ricevuti_path` | `ricevuti.json` accanto a `dock.json` | dove sta il file delle cose ricevute (modulo `telegram_transfer.py` del server NOKK: `ricevuti.json` accanto alla sua configurazione oppure `users/<nome>/ricevuti.json`). Può essere il percorso di un file o di una cartella (allora si usa `<cartella>/ricevuti.json`); un percorso relativo parte dalla cartella di `dock.json`, `~` vale la cartella utente. Se il file manca o è rotto non succede niente: nessuna notifica |
| `nokk.desktop` | `off` | controllo del desktop nella dock, senza server NOKK: `off` (spento, nessuna azione), `ask` (chiede conferma prima di ogni azione nel pannello «Chiedi a NOKK») o `on` (acceso). Si cambia da Impostazioni → Controllo del desktop e vale subito. Le ultime 20 azioni finiscono in `desktop-log.json` accanto a `dock.json`; «Ferma» scrive `desktop-stop` e interrompe l'azione in corso |
| `fallback.enabled` | `true` | usa NOKK di riserva quando il server NOKK non si raggiunge o non risponde in 8 secondi |
| `fallback.api_key_protected` | vuoto | chiave OpenRouter per NOKK di riserva (header `Authorization: Bearer`), protetta con DPAPI di Windows (utente corrente, base64). Si salva da sola da Impostazioni → NOKK di riserva; senza chiave resta il percorso normale. Non compare mai fuori dal campo mascherato, né nei log né negli errori |
| `fallback.api_key` | vuoto | ripiego in chiaro della chiave: si legge se presente (file già esistenti) e si scrive solo fuori da Windows o se DPAPI non riesce. Non compare mai fuori dal campo mascherato, né nei log né negli errori |
| `fallback.provider_url` | `https://openrouter.ai/api/v1/chat/completions` | indirizzo del provider di riserva (deve finire con `/chat/completions`) |
| `fallback.model` | `openrouter/free` | modello del provider di riserva; sono ammessi solo modelli gratuiti di OpenRouter: id che finisce con `:free` oppure il router `openrouter/free`. Un modello a pagamento viene rifiutato senza chiamare OpenRouter |
| `weather.city` | `Roma` | città geocodificata da Open-Meteo |
| `weather.latitude` / `longitude` | vuoti | se presenti saltano la geocodifica |
| `weather.units` | `metric` | `metric` o `imperial` (°C/°F, km/h/mph) |
| `weather.refresh_minutes` | `20` | ogni quanto rileggere la previsione (minimo 5) |
| `voice.enabled` | `true` | ascolto della wake word: spento, «hey nokk» non apre il pannello e il microfono viene rilasciato; riacceso, riparte subito. Si cambia da Impostazioni → Ascolto |
| `voice.sensitivity` | `5` | sensibilità della wake word da 1 a 10 (5 = normale); più alta = soglia del suono più bassa. Si regola dalla scheda Impostazioni → Voce e vale subito |
| `voice.mic` | vuoto | nome del microfono scelto (vuoto = predefinito del sistema); se il dispositivo non c'è più si usa il predefinito senza errori |
| `theme.preset` | `nokk` | `nokk` (nero), `midnight`, `graphite`, `mint`, `sand` (chiaro) |
| `theme.radius` | `23` | raggio degli angoli della barra e del pannello (8–34) |
| `theme.background` / `panel` / `border` / `text` / `muted` / `accent` | dal preset | colori `#rrggbb` che sovrascrivono il preset |
| `layout.compact_width` / `compact_height` | `376` / `46` | misura della pillola chiusa (280–620 × 34–72) |
| `layout.panel_width` / `panel_height` | `560` / `306` | misura del pannello aperto (420–960 × 240–640; mai più piccolo della pillola) |
| `layout.anchor` | `center` | dove sta la barra in cima: `left`, `center` o `right` |
| `layout.margin` | `6` | px trasparenti attorno al disegno (0–24); la finestra cresce di 2× margine, la pillola resta della misura scelta |
| `layout.top_gap` | `0` | distanza in px dal bordo superiore dello schermo, **solo in forma pillola** (0–64); a 0 la pillola tocca il bordo |
| `layout.notch` | `false` | forma a notch: la barra nasce dal bordo superiore (`top_gap` ignorato), angoli in alto squadrati e niente margine lì, invece della pillola staccata |
| `layout.auto_hide` | `false` | la barra si ritira mentre un'altra finestra è a schermo intero (giochi, video) e torna appena si esce |

L'accento viene corretto da solo se non si legge: se è quasi dello stesso
colore del pannello (per esempio nero su pannello nero) viene schiarito verso il
colore del testo, e il testo sopra l'accento (la scheda scelta, il pulsante
play) prende il colore — fra testo e sfondo — che contrasta di più.
| `launcher.hotkey` | `Ctrl+Alt+Space` | scorciatoia globale che apre e chiude il launcher (serve almeno Ctrl, Alt o Shift più un tasto) |
| `launcher.width` | `720` | larghezza della finestra del launcher, 520–980 |
| `launcher.animate` | `true` | animazione di apertura del launcher |
| `launcher.transparent` | `true` | finestra trasparente con angoli arrotondati e ombra: spenta, resta un rettangolo pieno |
| `launcher.recent` | vuoto | id dei comandi usati di recente (massimo 12), scritti dal launcher per far salire i più usati |
| `extensions.disabled` | vuoto | id (nomi delle cartelle) delle estensioni disabilitate |
| `extensions.timeout` | `15` | secondi massimi di attesa per uno script di estensione (1–120); un manifest o un comando può indicare il suo `timeout` |
| `files.folders` | vuoto | elenco di cartelle in cui cercare i file («file recenti», «file <nome>»); vuoto = Documenti, Download e Scrivania della cartella utente. Accetta `~/…` |
| `github.token` | vuoto | token GitHub facoltativo per la sezione «Novità» (header `Authorization: Bearer`); vale anche la variabile d'ambiente `GITHUB_TOKEN`. Senza token le chiamate restano non autenticate e rispettano il limite pubblico di GitHub |
| `widgets` | schede tutte | quali schede mostrare e in che ordine (`music`, `weather`, `system`, `clock`, `clipboard`, `nokk`, `news`, `received`; `settings` non è elencabile) |

Se il file manca o è corrotto si usano i default e la finestra mostra «Chiave API
mancante» nel footer. La chiave non finisce mai nei log.

## Come funziona la richiesta

0. Prima della domanda si provano i server di `nokk.servers` (se manca:
   `https://nokk.dpdns.org` e poi `nokk.base_url`) in ordine di priorità con
   `GET {server}/api/health` e attesa breve (2 s), saltando i server senza
   chiave. Ogni server riceve solo la propria chiave (`nokk.main_api_key`,
   `nokk.api_key` per `base_url`, oppure `api_key` della voce oggetto). Si usa
   il primo che risponde; se durante la richiesta diventa irraggiungibile, o
   risponde 401/403 (chiave rifiutata), si prova il successivo. Un altro errore
   HTTP (per esempio 502/503) non fa cambiare server. Ogni nuova domanda
   ricomincia dal primo server, così si torna al principale appena torna
   raggiungibile. Non ci sono controlli in sottofondo: nessun rallentamento
   durante i giochi.
1. `POST {base_url}/api/v1/chat` con `{"messages": […], "mode": …}` e l'header
   `X-API-Key` del server scelto; la cronologia (ultimi 6 scambi) precede la
   nuova domanda, e l'allegato viaggia come
   `attachments: [{kind, name, mime_type, data(base64)}]`.
2. Se la risposta contiene `reply` si mostra subito; se contiene `job_id` si
   interroga `GET {base_url}/api/v1/jobs/{id}` ogni 700 ms.
3. Durante il polling `partial_reply` aggiorna il testo parziale sotto «NOKK»;
   `complete` mostra la risposta, `failed`/`cancelled`/`awaiting_approval`
   diventano messaggi leggibili.
4. Ogni errore HTTP è tradotto come nel dock Python: 401 «Chiave API non
   valida…», 429 «Troppe richieste…», 5xx errore interno.

## NOKK di riserva

Se nessun server NOKK della lista si raggiunge, non risponde entro 8 secondi
all'avvio della richiesta (o l'attesa breve del controllo di salute), e la
sezione `fallback` ha una chiave, la finestra «Chiedi a NOKK» risponde con
OpenRouter e mostra l'etichetta «NOKK di riserva». Se un server risponde con
un errore HTTP diverso da 401/403 (per esempio 502/503) non si passa al server
successivo né alla riserva; su 401/403 si prova il server successivo con la sua
chiave e, se nessuno funziona, non si passa alla riserva. La riserva manda solo testo (`POST
{provider_url}` con `Authorization: Bearer`, `max_tokens: 800`): niente
screenshot, niente comandi desktop e niente approvazioni; le domande a voce
funzionano in riserva solo se il server vocale locale (`voice.stt_url`,
`voice_server.py`) trascrive la domanda. La domanda viene accorciata a 4.000
caratteri (con la cronologia più recente che entra nello spazio rimasto) e
sono consentite 30 richieste all'ora, contate in memoria dal dock.

Solo modelli gratuiti: il modello predefinito è `openrouter/free` (il router
dei modelli gratuiti di OpenRouter, verificato su `https://openrouter.ai/api/v1/models`).
Un modello è accettato solo se l'id finisce con `:free` o è `openrouter/free`;
un modello a pagamento non viene chiamato: la finestra e «Prova chiave»
mostrano l'errore «Sono ammessi solo modelli gratuiti di OpenRouter…». La
risposta chiede al massimo 800 token; l'errore 429 di OpenRouter (troppe
richieste ai modelli gratuiti) è spiegato in italiano.

Errori
leggibili per chiave mancante, chiave non valida (401/403), credito esaurito
(402), troppe richieste (429), modello non gratuito e provider irraggiungibile;
la chiave non compare mai nei messaggi. La chiave si scrive nel campo di
Impostazioni → NOKK di riserva oppure si incolla con Ctrl+V (la finestra usa
gli appunti di Windows: feature `clipboard` di eframe). Su Windows si salva
protetta con DPAPI (utente corrente) in `fallback.api_key_protected`; fuori da
Windows, o se DPAPI non riesce, resta in chiaro in `fallback.api_key`, sempre
solo nel file e nel campo mascherato. Una chiave già presente in
`fallback.api_key` si legge ancora. «Prova chiave» salva i campi e controlla la
chiave su `/key` di OpenRouter, senza spendere token; su altri provider manda
una richiesta di prova con 1 token a un modello gratuito. Anche `nokk.api_key`
resta in chiaro in `dock.json`: è la chiave del server NOKK locale e non è
stata toccata.

## Come arrivano i dati della barra

Ogni fonte ha il suo thread e uno `Snapshot` viene composto ogni 250 ms: una
lettura lenta non ferma le altre e l'interfaccia non blocca mai il disegno.

- musica (Linux): `playerctl metadata --format` con separatore `\x1f` (stato, titolo,
  artista, album, posizione, durata, copertina) e `playerctl
  play-pause/next/previous`; la copertina si scarica solo quando cambia indirizzo
  (`file://` o `http(s)://`), viene ridotta a 128 px e diventa una texture. Il
  player si rilegge ogni 2 secondi (su Windows è PowerShell), ma la posizione
  avanza col tempo a ogni fotogramma: la barra dei tempi scorre liscia anche tra
  due letture;
- appunti: `xclip -selection clipboard -o` oppure `wl-paste --no-newline` su
  Linux; su Windows si legge direttamente con l'API degli appunti (niente
  PowerShell a ogni lettura: la sua partenza spezzava le animazioni);
- batteria: capacità e stato da `/sys/class/power_supply/BAT*`;
- sistema: CPU, memoria, dischi e rete con `sysinfo` ogni 2 secondi, senza
  avviare processi; i sensori (temperatura via WMI su Windows) ogni 15 secondi,
  perché è la lettura più lenta;
- meteo: Open-Meteo, con cache nei `refresh_minutes` configurati.

## Se qualcosa non va

- **Il timer non avvisa**: l'avviso lo manda il processo NOKK Dock con un
  thread suo, anche con la barra nascosta o il launcher chiuso. Se chiudi del
  tutto NOKK Dock (tray → Esci, o Esc sulla barra), il processo finisce e i
  timer scaduti avvisano una volta alla riapertura. Su Windows compare un
  fumetto della tray: se le notifiche sono disattivate o «Non disturbare» è
  acceso, non si vede. I timer attivi sono in `reminders.json` accanto a
  `dock.json`: puoi cancellarli da lì, a processo chiuso.
- **La sveglia suona nel giorno sbagliato**: parte dall'ora locale del PC e
  sceglie oggi se l'ora è ancora avanti, altrimenti domani. Controlla l'ora e il
  fuso del sistema.
- **«file recenti» o «file <nome>» non trovano niente**: apri Impostazioni →
  Launcher e controlla «Cartelle per i file» (in `dock.json` è `files.folders`).
  Senza voci si usano Documenti, Download e Scrivania; la ricerca guarda fino a
  4 livelli di sottocartelle e salta le cartelle nascoste, `node_modules` e
  `AppData`. La prima ricerca può metterci qualche secondo: gira in un thread e
  il launcher non si blocca.
- **«termina <nome>» non riesce**: se il processo è di sistema o di un altro
  utente servono i permessi di amministratore; Windows può chiedere conferma.
  Un processo già chiuso dà «non trovato».
- **Un hash di file non torna**: controlla che il percorso sia completo e che il
  file si possa leggere; il risultato si copia dagli appunti o dal messaggio in
  basso. MD5, SHA-1 e SHA-256 sono calcolati in locale, senza rete.
- **Le conversioni non riconoscono l'unità**: si usano sigle o nomi italiani
  (`km`, `miglia`, `lb`/`libbre`, `c`/`f`/`k`, `km/h`, `mph`, `gb`, `min`,
  `ore`…); «1 KB = 1024 byte». «10 km in kg» non dà risultato perché sono
  categorie diverse.
- **L'URL dei file non si apre**: i percorsi con spazi si possono scrivere tra
  virgolette («hash file \"C:\\Documenti\\la mia relazione.pdf\"»).
- **Una notifica o un'apertura non parte**: `powershell` deve essere nel PATH
  (su Windows c'è sempre); su Linux serve `notify-send` per gli avvisi.
- **Il launcher non si apre**: in Impostazioni → Launcher si legge lo stato
  della scorciatoia (attiva, oppure non attiva con il motivo: combinazione non
  valida, già in uso da un altro programma, errore di Windows). La scorciatoia
  si cambia con «Rileva scorciatoia» (deve avere Ctrl, Alt o Shift più un tasto)
  e «Prova scorciatoia» apre e chiude il launcher come farebbe la scorciatoia.
  «Riattiva scorciatoia» chiede al dock di registrare di nuovo i tasti (utile
  dopo un riavvio o se un'altra app li aveva presi); le combinazioni comuni del
  sistema (Ctrl+C, Alt+F4, …) vengono rifiutate già mentre si scelgono.
- **«Ricevuti» non mostra niente o non arriva la notifica**: la dock guarda la
  data di modifica del file (di base `ricevuti.json` accanto a `dock.json`,
  vedi `nokk.ricevuti_path`) ogni 5 secondi e lo legge solo quando cambia. Se
  il file di NOKK è altrove, in `dock.json` metti il suo percorso o la sua
  cartella (per esempio `"ricevuti_path": "C:/nokk"`). Una voce avvisa una
  volta sola: la chiave resta in `ricevuti-visti.json` accanto a `dock.json`.
  Per rivedere l'avviso di una voce cancella `ricevuti-visti.json` a dock
  chiusa. Un file si apre con il programma predefinito solo se è salvato su
  questo PC (`path` nella voce, oppure accanto a `ricevuti.json` o in
  `ricevuti/`/`files/`); altrimenti il clic copia il nome del file. L'avviso
  di sistema su Windows è un fumetto della tray; quello dentro la dock si apre
  con un clic. Se cambi `nokk.ricevuti_path`, riapri la dock.
- **«Novità» non si aggiorna o dice che GitHub non risponde**: la lista si
  legge da `novita-cache.json` accanto a `dock.json` e vale 30 minuti; «Aggiorna»
  forza una nuova richiesta. Senza rete resta l'ultima lista salvata. Se GitHub
  risponde 403/429 il limite pubblico di richieste è stato raggiunto: basta
  aspettare, oppure metti `github.token` in `dock.json` (o `GITHUB_TOKEN`).
  Cancellare `novita-cache.json` a dock chiuso non fa danni: si rigenera.
- **Altri problemi di launcher o estensioni**: `extensions-cache.json` e
  `launcher-apps.json` accanto a `dock.json` si possono cancellare a dock
  chiusa (si rigenerano); per le estensioni vedi `extensions/README.md`.

## Cosa manca

- il pacchetto `.exe`: richiede `cargo build --release` su Windows.

Su Windows l'icona nella tray c'è (dipendenza `tray-icon`); l'avvio automatico
si accende da `Comportamento → Avvio con Windows`.

## Struttura

| File | Contenuto |
| --- | --- |
| `src/main.rs` | scelta fra barra e finestra di richiesta (`--ask-window`) |
| `src/dock.rs` | barra: pillola compatta, pannello a schede, icone, tema |
| `src/launcher.rs` | launcher in stile Raycast: fuzzy, registro comandi, calcolatrice, app Start Menu, comandi di sistema, azioni con Tab |
| `src/extensions.rs` | estensioni: manifest `extension.json`, scoperta e cache, esecuzione con ambiente dedicato e timeout, protocollo di output |
| `src/tools.rs` | comandi in più: timer e sveglie, conversioni di unità, hash MD5/SHA-1/SHA-256, UUID, password, JSON, date e timestamp, processi, file, appunti, aiuto |
| `extensions/` | README delle estensioni e tre esempi pronti (`recent-downloads`, `web-info`, `quick-links`) |
| `src/extension_store.rs` | store delle estensioni: legge `index.json` da GitHub, valida nomi, percorsi e file, scarica nella cartella delle estensioni e prepara le voci del launcher |
| `src/data.rs` | snapshot periodico: musica, meteo, appunti, batteria, formati italiani |
| `src/ask.rs` | finestra egui: barra della domanda, allegati, cattura, conversazione, footer |
| `src/capture.rs` | cattura dello schermo con gli strumenti di sistema e riduzione dello scatto |
| `src/media_windows.rs` | musica su Windows: script PowerShell sui controlli media di sistema (SMTC) |
| `src/native.rs` | ritocco alla finestra nativa (cornice e ombra), scorciatoia globale e priorità del processo |
| `src/power.rs` | risparmio di RAM e CPU: permessi di uso lungo, rilevamento gioco, priorità |
| `src/api.rs` | lettura di `dock.json`, client HTTP, polling dei job, traduzione errori |
| `src/fallback.rs` | NOKK di riserva: client OpenRouter, solo modelli gratuiti (`:free` o `openrouter/free`), chiave protetta con DPAPI su Windows, limite di 30 richieste all'ora, prova chiave, errori senza la chiave |
| `src/news.rs` | sezione «Novità»: release e commit di `MrFranz2010/nokk-dock` da GitHub, confronto versioni, cache di 30 minuti in `novita-cache.json`, token facoltativo |
| `src/received.rs` | sezione «Ricevuti»: lettura di `ricevuti.json` (Telegram), voci nuove contro `ricevuti-visti.json`, controllo della data di modifica ogni 5 secondi, notifiche e azioni per file, link e note |
| `build.rs` | scrive il commit git nel binario, per la versione nelle impostazioni |

## Test

```bash
cargo test
```

Duecentonovanta test coprono la parte senza interfaccia: ritaglio arrotondato della finestra, priorità dei server NOKK, controllo di salute e chiavi separate (server principale preferito, ripiego sul locale, ritorno automatico al principale, chiavi per server, chiave principale mancante, 401 con ripiego sul locale, errore HTTP senza cambio server, tutti i server giù per la riserva), store delle
estensioni (voci, download controllati, installazione e sostituzione con
conferma, «Ricarica elenco», errori), ricevuti (parsing di
`ricevuti.json` con tutti i tipi, file assente o rotto, percorso configurabile,
voci nuove contro vecchie anche dopo un riavvio, visti e «Segna come letti»,
azioni per file, link e note, testo delle notifiche), novità (confronto
versioni, messaggi «Nuova versione disponibile» e «Sei aggiornato», parsing
delle risposte di release e commit, cache di 30 minuti, token e richieste a
GitHub contro un server locale), comandi in più
(timer e sveglie, conversioni con casi limite, hash con vettori noti e a
blocchi, UUID v4,
password e opzioni, JSON, date, giorni della settimana, differenze, timestamp,
processi filtrati e ordinati, ricerca file, appunti, elenco di aiuto, risultati
dinamici del launcher, conferma prima di terminare un processo, ricerca fuzzy
con 500 app), indirizzi di `/power` e
permesso del pannello impostazioni, launcher (fuzzy con ordine, punteggio ed
evidenziazione; parsing di «chiedi», ricerca web, playlist e «apri app»;
calcolatrice che accetta espressioni valide e rifiuta input strani; comandi di
sistema isolati e provati anche per Windows; app `.lnk` con cache; recenti in
`dock.json`; pannello azioni; scorciatoia; comandi e errori delle estensioni),
estensioni (parsing del manifest, scoperta con estensioni rotte, cache e
impronta, ambiente e stdout/stderr, protocollo JSON e testo, timeout che termina
il processo, README), lettura del file di
configurazione (compresi microfono e sensibilità della voce, `voice.enabled`,
`nokk.desktop`, i livelli di soglia, il ritorno al microfono predefinito
quando quello scelto non c'è e il riconoscimento di «hey nokk» anche come
«nock»), controllo del desktop locale (spento/chiedi/acceso, arresto «Ferma»,
log breve, parse dei comandi, articoli italiani davanti alle app, playlist Spotify
(riga dei risultati scelta per nome, controllo della pagina aperta, pulsante
«Riproduci» trovato con OCR e conferma che il lettore sia Spotify), nomi
dei contatti), nessun `desktop_mode`
nella richiesta di chat, chiusura a 10
secondi sospesa mentre si scrive, risposta diretta senza job, polling fino a
`complete` con `X-API-Key` e cronologia, 401 tradotto, chiave mancante,
allegato in base64,
cronologia nell'ordine giusto, attesa iniziale di 8 secondi e distinzione fra
server irraggiungibile ed errore HTTP, NOKK di riserva (lettura di `fallback`,
chiave mancante, `Authorization: Bearer`, modello e `max_tokens`, risposta,
401/403/429 tradotti con messaggio chiaro sui modelli gratuiti, chiave mai
negli errori, sola allowlist dei modelli gratuiti (`:free` e `openrouter/free`),
modello a pagamento rifiutato senza chiamare il provider, lettura di
`api_key_protected` o di `api_key` in chiaro, salvataggio protetto o di
ripiego, limite di 30 richieste all'ora,
taglio a 4.000 caratteri con cronologia, solo testo, prova chiave su `/key`),
default quando il file non c'è, parse di
`playerctl`, codici meteo con icona ed etichetta, formati di ora e data in
italiano, metadati incompleti, posizione/durata che diventano progresso e
«2:03 / 5:37», traccia senza durata, decodifica dei `file://` con `%20`,
copertina letta davvero da un PNG, percorso temporaneo unico della cattura,
ordine degli strumenti di scatto per la sessione grafica. Girano contro un server HTTP usa-e-getta su
`127.0.0.1`, quindi non serve né rete né NOKK.

Barra e finestra si verificano guardandole: `cargo run --release` con un
`dock.json` valido, e le due schermate in cima sono prese così (Xvfb, OpenGL
software).

## Bacheche di gruppo (v0.4.0)

La dock legge le card della bacheca scelta dal server NOKK (repo `ai`).

Campi nuovi in `dock.json`, sezione `nokk`:
- `board_id`: identificativo della bacheca.
- `board_token`: gettone di accesso (header `X-Board-Token`).

Rotte usate:
- `GET /api/v1/boards` (con `X-API-Key`) — elenco bacheche per «Prova connessione».
- `GET /api/v1/boards/{id}` (con `X-Board-Token`) — dettaglio bacheca.
- `GET /api/v1/boards/{id}/cards?member=&label=&due=&q=` — card della bacheca.
- `GET /api/v1/boards/{id}/my-cards?member=<nome>&view=todo|today|overdue` — le mie card.
- `GET /api/v1/boards/{id}/activity` — attività recente.
- `PATCH /api/v1/cards/{id}` con `{ "done": true }` — chiude una card.
- `POST /api/v1/cards/{id}/move` con `{ "list_id": ... }` — sposta una card.

Le scadenze delle card compaiono nel calendario con il prefisso `[board_id]`.
Se la bacheca non è configurata o il server non risponde, la dock continua a
lavorare in locale e mostra «Bacheche non collegate».
