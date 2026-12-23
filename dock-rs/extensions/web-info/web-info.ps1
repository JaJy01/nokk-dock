$ErrorActionPreference = "Stop"

$query = "$env:NOKK_LAUNCHER_QUERY".Trim()
if ([string]::IsNullOrEmpty($query)) {
    Write-Output "Scrivi un argomento dopo il comando, per esempio: cerca su wikipedia Roma"
    exit 0
}

try {
    $encoded = [uri]::EscapeDataString($query)
    $url = "https://it.wikipedia.org/w/api.php?action=opensearch&search=$encoded&limit=8&format=json&utf8=1"
    $response = Invoke-RestMethod -Uri $url -Headers @{ "User-Agent" = "NOKKDock/1.0" } -TimeoutSec 15
} catch {
    [Console]::Error.WriteLine("Wikipedia non risponde: $($_.Exception.Message)")
    exit 1
}

$titles = @($response[1])
if ($titles.Count -eq 0) {
    Write-Output "Nessun risultato su Wikipedia per: $query"
    exit 0
}
$descriptions = @($response[2])
$links = @($response[3])
for ($i = 0; $i -lt $titles.Count; $i++) {
    $description = ""
    if ($i -lt $descriptions.Count) { $description = "$($descriptions[$i])" }
    if ([string]::IsNullOrWhiteSpace($description) -and $i -lt $links.Count) { $description = "$($links[$i])" }
    $link = "https://it.wikipedia.org/wiki/$([uri]::EscapeDataString($titles[$i]))"
    if ($i -lt $links.Count -and -not [string]::IsNullOrWhiteSpace("$($links[$i])")) { $link = "$($links[$i])" }
    @{
        title = "$($titles[$i])"
        subtitle = $description
        icon = "W"
        action = @{ url = $link }
    } | ConvertTo-Json -Compress -Depth 4
}
