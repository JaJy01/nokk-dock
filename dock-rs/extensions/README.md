# Estensioni del launcher di NOKK

Le estensioni aggiungono comandi al launcher in stile Raycast. Ognuna è una
cartella dentro:

```
%APPDATA%\NOKK\extensions\<nome>\
```

(Su Linux: `~/.config/nokk/extensions/<nome>/`.)

Nella cartella ci sono `extension.json` (il manifest) e uno script tra `.ps1`,
`.bat`, `.cmd`, `.exe`, `.py`. Il launcher legge la cartella all'avvio, la
controlla ogni secondo e si aggiorna da solo quando cambia; in Impostazioni →
Estensioni ci sono «Ricarica», abilita/disabilita, «Rimuovi» e «Apri README».

Una cartella rotta (manifest non valido, script mancante, errore nello script)
non ferma il launcher: l'errore compare come risultato e si può copiare.

## Manifest: `extension.json`

```json
{
  "name": "recent-downloads",
  "title": "Download recenti",
  "description": "Elenca i file scaricati di recente",
  "version": "1.0.0",
  "icon": "DL",
  "script": "recent-downloads.ps1",
  "timeout": 15,
  "commands": [
    {
      "name": "recent",
      "title": "File scaricati di recente",
      "description": "Apre l'elenco dei file più nuovi",
      "keywords": ["download", "file", "recenti"],
      "icon": "DL",
      "confirm": false,
      "timeout": 10
    }
  ]
}
```

| Campo | Obbligatorio | Uso |
| --- | --- | --- |
| `name` | no | id dell'estensione; se manca vale il nome della cartella |
| `title` | sì | titolo mostrato nel launcher |
| `description` | no | descrizione dell'estensione |
| `version` | no | versione (default `1.0.0`) |
| `icon` | no | emoji o sigla (1–2 lettere), default `EX` |
| `script` | no | nome dello script nella cartella; se manca si usa l'unico script `.ps1`, `.bat`, `.cmd`, `.exe` o `.py` presente (con più script va indicato) |
| `timeout` | no | secondi massimi di attesa per lo script, 1–120 (default 15) |
| `commands` | sì | elenco dei comandi, almeno uno |
| `commands[].name` | sì | nome del comando, passato in `NOKK_EXTENSION_COMMAND` |
| `commands[].title` | sì | titolo del comando nel launcher |
| `commands[].description` | no | sottotitolo del comando |
| `commands[].keywords` | no | parole chiave per la ricerca |
| `commands[].icon` | no | icona del comando (default quella dell'estensione) |
| `commands[].confirm` | no | `true` per chiedere una seconda conferma prima di eseguire |
| `commands[].timeout` | no | secondi massimi solo per questo comando |

## Cosa riceve lo script

Lo script parte con tre variabili d'ambiente:

| Variabile | Valore |
| --- | --- |
| `NOKK_EXTENSION_DIR` | cartella dell'estensione |
| `NOKK_EXTENSION_COMMAND` | `name` del comando scelto |
| `NOKK_LAUNCHER_QUERY` | testo scritto nel launcher (o `query` dell'azione che ha lanciato il comando) |

`stdout` è il risultato, `stderr` l'errore. Se lo script supera il timeout
(comando, estensione o `extensions.timeout` in `dock.json`) il processo viene
terminato e l'errore compare come risultato. Su Windows gli script `.ps1`
partono con `powershell -NoProfile -ExecutionPolicy Bypass -File`, `.bat` e
`.cmd` con `cmd /C`, `.py` con `python`, `.exe` direttamente.

## Protocollo di output

### Testo semplice

Tutto quello che lo script stampa senza righe JSON diventa un risultato unico:
si vede nel launcher e Invio lo copia negli appunti. Per esempio:

```powershell
Write-Output "Ciao dal mio script!"
```

### Elenco navigabile (una riga JSON per voce)

Se lo script stampa oggetti JSON, uno per riga, il launcher li mostra come
risultati navigabili con le frecce; Invio esegue l'azione della voce, Esc torna
alla lista precedente. Campi di una voce:

| Campo | Uso |
| --- | --- |
| `title` | titolo della voce (obbligatorio) |
| `subtitle` | sottotitolo |
| `icon` | emoji o sigla |
| `action` | azione di Invio (oggetto) |

Azioni supportate in `action`:

| Azione | Cosa fa |
| --- | --- |
| `{"command": "nome", "query": "testo"}` | esegue un altro comando della stessa estensione (Esc torna alla lista precedente) |
| `{"url": "https://…"}` | apre l'indirizzo nel browser |
| `{"open": "C:\\percorso"}` | apre un file o una cartella |
| `{"copy": "testo"}` | copia il testo negli appunti |

Esempio (una riga per voce, senza a capo dentro il JSON):

```json
{"title": "Documenti", "subtitle": "C:\\Users\\Franz\\Documents", "icon": "D", "action": {"open": "C:\\Users\\Franz\\Documents"}}
{"title": "Cerca su Wikipedia", "icon": "W", "action": {"url": "https://it.wikipedia.org"}}
{"title": "Copia data e ora", "icon": "C", "action": {"copy": "23/12/2026 18:00"}}
{"title": "Dettagli di uno", "action": {"command": "dettagli", "query": "uno"}}
```

Una riga `{"error": "messaggio"}` ferma l'elenco e mostra l'errore; una riga
JSON non valida è un errore leggibile. Righe vuote sono ignorate.

## Come scrivere un'estensione

1. Crea una cartella dentro `%APPDATA%\NOKK\extensions\`, per esempio `mia-estensione`.
2. Scrivi `extension.json` con titolo e almeno un comando.
3. Aggiungi lo script (`.ps1` va bene su Windows) e stampa su `stdout` il testo o
   le righe JSON.
4. Nel launcher scrivi il titolo o una parola chiave del comando: Invio lo
   esegue. In Impostazioni → Estensioni premi «Ricarica» se non vuoi aspettare
   il controllo automatico; da lì puoi anche disabilitarla o rimuoverla.

Esempio minimo in PowerShell (`ciao.ps1`):

```powershell
param()
if ($env:NOKK_EXTENSION_COMMAND -eq "ciao") {
    Write-Output "Ciao! Hai scritto: $env:NOKK_LAUNCHER_QUERY"
}
```

Attenzione: `stdout` deve contenere solo il risultato. Per i messaggi di
diagnostica usa `stderr` (`Write-Error ...` oppure `[Console]::Error.WriteLine(...)`):
PowerShell può scrivere avvisi sul canale di output, quindi evita comandi che
stampano intestazioni come `Format-Table`.

## Estensioni di esempio nel repository

In `dock-rs/extensions/` ci sono tre esempi pronti da copiare in
`%APPDATA%\NOKK\extensions\`:

| Cartella | Cosa fa |
| --- | --- |
| `recent-downloads` | elenca i file più recenti in Download e apre la cartella |
| `web-info` | interroga Wikipedia (servizio pubblico) con il testo scritto nel launcher |
| `quick-links` | elenco navigabile con azioni: apre cartelle, apre siti, copia testo e lancia un comando successivo |

Per usarli: copia le cartelle dentro `%APPDATA%\NOKK\extensions\` e premi
«Ricarica» in Impostazioni → Estensioni.
