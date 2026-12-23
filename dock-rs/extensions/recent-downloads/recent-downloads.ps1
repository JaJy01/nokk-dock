$ErrorActionPreference = "Stop"

$dir = Join-Path $env:USERPROFILE "Downloads"
if (-not (Test-Path -LiteralPath $dir)) {
    [Console]::Error.WriteLine("Cartella Download non trovata: $dir")
    exit 1
}

if ($env:NOKK_EXTENSION_COMMAND -eq "folder") {
    @{ title = "Apri la cartella Download"; subtitle = $dir; icon = "DL"; action = @{ open = $dir } } |
        ConvertTo-Json -Compress -Depth 4
    exit 0
}

$files = Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 20

if (-not $files) {
    Write-Output "Nessun file recente nella cartella Download."
    exit 0
}

foreach ($file in $files) {
    $when = $file.LastWriteTime.ToString("dd/MM/yyyy HH:mm")
    if ($file.Length -ge 1MB) {
        $size = "{0:N1} MB" -f ($file.Length / 1MB)
    } else {
        $size = "{0:N0} KB" -f ([Math]::Max(1, $file.Length / 1KB))
    }
    @{
        title = $file.Name
        subtitle = "$when - $size"
        icon = "F"
        action = @{ open = $file.FullName }
    } | ConvertTo-Json -Compress -Depth 4
}
