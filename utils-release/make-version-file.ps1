<#
.SYNOPSIS
    Makes dist\version.asc: what running multiplexers read to learn of a new version.

.DESCRIPTION
    JSON (product, version, download_url, release_notes, release_date), signed as clear text with
    GnuPG, for https://downloads.k3jsj.net/modem-multiplexer/version.asc. make-release.ps1 runs
    this at the end of a release. Run it by itself to change the notes: the zip stays as it is.

    The signature is checked twice: with gpg --verify, and with the program's own check
    (src/update.rs, the key built into it), so a file it would refuse never leaves this PC.

    It doesn't upload anything. Upload version.asc LAST, after the zip its link points to.

.PARAMETER NotesFile
    A UTF-8 text file with the release notes, shown as plain text. Without it there are none.

.PARAMETER ZipName
    The zip's file name: by default modem-mux-<version in Cargo.toml>.zip.

.PARAMETER OutDir
    Where to write it: by default dist.

.PARAMETER Gpg
    gpg.exe: by default Gpg4win's, else the one on PATH.

.PARAMETER NoSign
    Write only version.json, unsigned (to look at it).

.PARAMETER NoProgramCheck
    Leave out the program's own check (for a trial with another key only).

.EXAMPLE
    .\utils-release\make-version-file.ps1 -NotesFile notes.txt
#>
[CmdletBinding()]
param(
    [string]$NotesFile = '',
    [string]$ZipName = '',
    [string]$OutDir = '',
    [string]$SignKey = '821AC5446D1B881F285D2FF6A65148C15EA5530E',
    [string]$Gpg = '',
    [switch]$NoSign,
    [switch]$NoProgramCheck
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot

function Fail([string]$Message) {
    Write-Host ''
    Write-Host "make-version-file: $Message" -ForegroundColor Red
    exit 1
}

# The version the program itself reports, which it compares with this file's.
$cargo = Get-Content -LiteralPath (Join-Path $Root 'Cargo.toml') -Raw
if ($cargo -notmatch '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"') { Fail 'no version in Cargo.toml [package].' }
$Version = $Matches[1]
if (-not $ZipName) { $ZipName = "modem-mux-$Version.zip" }
if ($ZipName -notmatch '^[A-Za-z0-9._-]+\.zip$') { Fail "'$ZipName' isn't a plain zip file name." }

$notes = ''
if ($NotesFile) {
    if (-not (Test-Path -LiteralPath $NotesFile -PathType Leaf)) { Fail "$NotesFile was not found." }
    $notes = [string](Get-Content -LiteralPath $NotesFile -Raw -Encoding UTF8)
    $notes = ($notes -replace "`r`n", "`n").Trim()
}
if (-not $notes) { Write-Warning 'No release notes (-NotesFile): the status page will show only the version.' }

if (-not $OutDir) { $OutDir = Join-Path $Root 'dist' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$json = Join-Path $OutDir 'version.json'
$asc = Join-Path $OutDir 'version.asc'
# It gets its real name only after every check.
$new = "$asc.unchecked"
if (Test-Path -LiteralPath $asc) { Remove-Item -LiteralPath $asc -Force }   # an older one must not be uploaded by mistake

$text = [ordered]@{
    product       = 'modem-multiplexer'
    version       = $Version
    download_url  = "https://downloads.k3jsj.net/modem-multiplexer/$ZipName"
    release_notes = $notes
    release_date  = (Get-Date -Format 'yyyy-MM-dd')
} | ConvertTo-Json
# UTF-8 without a byte-order mark, which Set-Content can't write in Windows PowerShell.
[IO.File]::WriteAllText($json, $text + "`n", (New-Object Text.UTF8Encoding $false))
if ($NoSign) {
    Write-Host "Made $json (not signed)"
    exit 0
}

if (-not $Gpg) {
    $Gpg = @("$env:ProgramFiles\GnuPG\bin\gpg.exe", "${env:ProgramFiles(x86)}\GnuPG\bin\gpg.exe") |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $Gpg) { $Gpg = (Get-Command gpg -ErrorAction SilentlyContinue).Source }
    if (-not $Gpg) { Fail 'GnuPG (gpg.exe) was not found: install Gpg4win.' }
}
& $Gpg --yes --local-user $SignKey --clearsign --output $new $json
if ($LASTEXITCODE -ne 0) { Fail "gpg (signing version.asc) failed (exit code $LASTEXITCODE)." }
Remove-Item -LiteralPath $json -Force   # only the signed one is wanted
& $Gpg --verify $new
if ($LASTEXITCODE -ne 0) { Fail "gpg --verify (version.asc) failed (exit code $LASTEXITCODE)." }

if (-not $NoProgramCheck) {
    Push-Location $Root
    $env:MUX_VERSION_FILE = $new
    try { $out = @(cargo test --quiet a_release_version_file -- --ignored) }
    finally { Remove-Item Env:\MUX_VERSION_FILE; Pop-Location }
    $out | Write-Host
    # "1 passed": cargo is also content when it finds no such test.
    if ($LASTEXITCODE -ne 0 -or -not ($out -match '\b1 passed')) {
        Remove-Item -LiteralPath $new -Force
        Fail "the multiplexer would refuse this version.asc (see above), so it was deleted. If it was signed with a new subkey, put the new public key in src\update_key.asc."
    }
}
Move-Item -LiteralPath $new -Destination $asc -Force
Write-Host "Made $asc"
exit 0
