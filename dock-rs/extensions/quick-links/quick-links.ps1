$ErrorActionPreference = "Stop"

$documents = Join-Path $env:USERPROFILE "Documents"
$downloads = Join-Path $env:USERPROFILE "Downloads"
$now = Get-Date -Format "dd/MM/yyyy HH:mm"

if ($env:NOKK_EXTENSION_COMMAND -eq "dettagli") {
    Write-Output "Oggi è $now - utente $env:USERNAME"
    exit 0
}

@{ title = "Apri Documenti"; subtitle = $documents; icon = "D"; action = @{ open = $documents } } |
    ConvertTo-Json -Compress -Depth 4
@{ title = "Apri Download"; subtitle = $downloads; icon = "DL"; action = @{ open = $downloads } } |
    ConvertTo-Json -Compress -Depth 4
@{ title = "NOKK Dock su GitHub"; subtitle = "https://github.com/MrFranz2010/nokk-dock"; icon = "GH"; action = @{ url = "https://github.com/MrFranz2010/nokk-dock" } } |
    ConvertTo-Json -Compress -Depth 4
@{ title = "Cerca su Google"; subtitle = "https://www.google.com"; icon = "G"; action = @{ url = "https://www.google.com" } } |
    ConvertTo-Json -Compress -Depth 4
@{ title = "Copia data e ora"; subtitle = $now; icon = "C"; action = @{ copy = $now } } |
    ConvertTo-Json -Compress -Depth 4
@{ title = "Dettagli di oggi"; subtitle = "Esegue un altro comando dell'estensione"; icon = "QL"; action = @{ command = "dettagli"; query = "" } } |
    ConvertTo-Json -Compress -Depth 4
