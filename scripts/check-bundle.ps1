# Same check as scripts/check-bundle.sh, for Windows without Git Bash: every
# file that "bundle.resources" lists in src-tauri/tauri.conf.json must be in the
# install folder, and not empty.
#
# Usage: powershell -ExecutionPolicy Bypass -File scripts\check-bundle.ps1 <folder>
#   folder: the one that holds Siphon.exe, for example "$env:LOCALAPPDATA\Siphon"

param(
    [Parameter(Position = 0)]
    [string]$Path
)

$ErrorActionPreference = "Stop"

if (-not $Path) {
    [Console]::Error.WriteLine("indiquez le dossier qui contient Siphon.exe : scripts\check-bundle.ps1 <dossier>")
    exit 1
}

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$configPath = [IO.Path]::Combine($root, "src-tauri", "tauri.conf.json")
$resources = (Get-Content -LiteralPath $configPath -Raw -Encoding UTF8 | ConvertFrom-Json).bundle.resources

# A map gives the destinations as values; a list gives the paths themselves.
$destinations = if ($resources -is [System.Management.Automation.PSCustomObject]) {
    $resources.PSObject.Properties | ForEach-Object { $_.Value }
} else {
    $resources
}
$files = @($destinations | Where-Object { $_ })

if ($files.Count -eq 0) {
    [Console]::Error.WriteLine("""bundle.resources"" ne liste aucun fichier dans $configPath")
    exit 1
}

"==> paquet : $Path"
$missing = 0
foreach ($file in $files) {
    $item = Get-Item -LiteralPath ([IO.Path]::Combine($Path, $file)) -ErrorAction SilentlyContinue
    if ($item -and $item.Length -gt 0) {
        "ok : $file ($([math]::Floor($item.Length / 1KB)) Ko)"
    } else {
        [Console]::Error.WriteLine("MANQUE ou vide : $file")
        $missing = 1
    }
}

if ($missing -ne 0) {
    [Console]::Error.WriteLine("échec : le paquet ne contient pas les fichiers de licence")
    exit 1
}
"==> paquet conforme ($($files.Count) fichiers)"
