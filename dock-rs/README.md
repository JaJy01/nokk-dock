# Dock di NOKK — Rust

La barra in stile notch e la finestra «Chiedi a NOKK», scritte in Rust con
`egui`/`eframe`, senza Python: leggono `dock.json`, interrogano l'API di NOKK e
disegnano tutto da sole.

Il dock ha il proprio repository (`nokk-dock`): qui c'è solo questa versione
Rust, senza il server NOKK.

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
  fotogramma faceva scattare le animazioni.
- **Ctrl+Alt+Spazio** apre la finestra delle domande da qualunque programma
  (scorciatoia globale registrata all'avvio; se un altro programma la occupa il
  dock continua senza).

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

Le icone (nota, sole, luna, nuvola, pioggia, neve, lampo, nebbia, batteria,
appunti, NOKK) sono disegnate con le forme di `egui`: niente file, niente font
di icone, quindi non c'è rischio di glifi mancanti sui sistemi senza font giusti.

## Impostazioni

L'ingranaggio in fondo al rail apre il pannello delle impostazioni: è un po'
più alto degli altri, cresce con la stessa animazione e ogni modifica si vede
subito e finisce in `dock.json`.

![Impostazioni](screenshot-settings.png)

| Voce | Cosa scrive in `dock.json` |
| --- | --- |
| Tema | `theme.preset`: `nokk`, `midnight`, `graphite`, `mint`, `sand` |
| Accento | `theme.accent`: bianco, blu, ambra, menta, arancio o rosa; «automatico» toglie la chiave e torna al colore del preset |
| Forma | `layout.notch`: pillola staccata o notch attaccato al bordo superiore; sotto, lo slider `layout.top_gap`, la spaziatura dal bordo dello schermo (solo pillola) |
| Posizione | `layout.anchor`: sinistra, centro o destra |
| Dimensioni | `theme.radius` e `layout.*`: angoli, larghezza e altezza della pillola e del pannello, margine trasparente |
| Comportamento | `layout.auto_hide` (si nasconde a schermo intero) e, su Windows, l'avvio automatico (`HKCU\…\Run`, valore `NOKK Dock`) |
| Versione | versione del crate e commit del binario, «Controlla aggiornamenti» (ultimo commit del ramo), «Ricarica dock.json» ed «Esci» |
| Schede | l'elenco `widgets`: una scheda spenta sparisce dal rail e dalla pillola, l'ultima non si può spegnere |
| Città del meteo | `weather.city`; latitudine e longitudine vengono azzerate e ricalcolate |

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
    "mode": "",
    "timeout": 240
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
  "widgets": ["music", "weather", "system", "clock", "clipboard", "nokk"]
}
```

| Chiave | Default | Uso |
| --- | --- | --- |
| `nokk.base_url` | `http://127.0.0.1:8000` | indirizzo di NOKK (slash finali tolti) |
| `nokk.api_key` | vuoto | header `X-API-Key`; senza chiave la finestra lo dice e non invia |
| `nokk.mode` | vuoto | modalità passata nel payload (`codice`, `studio`, `analista`) |
| `nokk.timeout` | `240` | secondi massimi di attesa per l'intera richiesta (30–900) |
| `weather.city` | `Roma` | città geocodificata da Open-Meteo |
| `weather.latitude` / `longitude` | vuoti | se presenti saltano la geocodifica |
| `weather.units` | `metric` | `metric` o `imperial` (°C/°F, km/h/mph) |
| `weather.refresh_minutes` | `20` | ogni quanto rileggere la previsione (minimo 5) |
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
| `widgets` | schede tutte | quali schede mostrare e in che ordine (`music`, `weather`, `system`, `clock`, `clipboard`, `nokk`; `settings` non è elencabile) |

Se il file manca o è corrotto si usano i default e la finestra mostra «Chiave API
mancante» nel footer. La chiave non finisce mai nei log.

## Come funziona la richiesta

1. `POST {base_url}/api/v1/chat` con `{"messages": […], "mode": …}` e l'header
   `X-API-Key`; la cronologia (ultimi 6 scambi) precede la nuova domanda, e
   l'allegato viaggia come `attachments: [{kind, name, mime_type, data(base64)}]`.
2. Se la risposta contiene `reply` si mostra subito; se contiene `job_id` si
   interroga `GET {base_url}/api/v1/jobs/{id}` ogni 700 ms.
3. Durante il polling `partial_reply` aggiorna il testo parziale sotto «NOKK»;
   `complete` mostra la risposta, `failed`/`cancelled`/`awaiting_approval`
   diventano messaggi leggibili.
4. Ogni errore HTTP è tradotto come nel dock Python: 401 «Chiave API non
   valida…», 429 «Troppe richieste…», 5xx errore interno.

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

## Cosa manca

- il pacchetto `.exe`: richiede `cargo build --release` su Windows.

Su Windows l'icona nella tray c'è (dipendenza `tray-icon`); l'avvio automatico
si accende da `Comportamento → Avvio con Windows`.

## Struttura

| File | Contenuto |
| --- | --- |
| `src/main.rs` | scelta fra barra e finestra di richiesta (`--ask-window`) |
| `src/dock.rs` | barra: pillola compatta, pannello a schede, icone, tema |
| `src/data.rs` | snapshot periodico: musica, meteo, appunti, batteria, formati italiani |
| `src/ask.rs` | finestra egui: barra della domanda, allegati, cattura, conversazione, footer |
| `src/capture.rs` | cattura dello schermo con gli strumenti di sistema e riduzione dello scatto |
| `src/media_windows.rs` | musica su Windows: script PowerShell sui controlli media di sistema (SMTC) |
| `src/native.rs` | ritocco alla finestra nativa (cornice e ombra) e scorciatoia globale |
| `src/api.rs` | lettura di `dock.json`, client HTTP, polling dei job, traduzione errori |
| `build.rs` | scrive il commit git nel binario, per la versione nelle impostazioni |

## Test

```bash
cargo test
```

Quarantotto test coprono la parte senza interfaccia: lettura del file di
configurazione, risposta diretta senza job, polling fino a `complete` con
`X-API-Key` e cronologia, 401 tradotto, chiave mancante, allegato in base64,
cronologia nell'ordine giusto, default quando il file non c'è, parse di
`playerctl`, codici meteo con icona ed etichetta, formati di ora e data in
italiano, metadati incompleti, posizione/durata che diventano progresso e
«2:03 / 5:37», traccia senza durata, decodifica dei `file://` con `%20`,
copertina letta davvero da un PNG, percorso temporaneo unico della cattura,
ordine degli strumenti di scatto per la sessione grafica. Girano contro un server HTTP usa-e-getta su
`127.0.0.1`, quindi non serve né rete né NOKK.

Barra e finestra si verificano guardandole: `cargo run --release` con un
`dock.json` valido, e le due schermate in cima sono prese così (Xvfb, OpenGL
software).
