<#
.SYNOPSIS
    Builds a release zip of the Modem Multiplexer: dist\modem-mux-<version>.zip.

.DESCRIPTION
    Checks the source tree, runs the tests, builds modem-mux.exe and the companion app
    (companion-app\, mux-companion.exe) and copies ONLY the files in
    $Files below into one folder, then zips it. Nothing else can get in: not mux.toml or any
    other configuration with a callsign, nor logs or backups.

    Checks, in order (each stops the script with the reason):
      - git is clean (no changed tracked files), unless -AllowDirty;
      - the user guide PDF is not older than docs/06-user-guide.md (in git);
      - no modem-mux.exe is running from target\release (it would lock the file);
      - every listed file exists; mux.example.toml has only placeholder callsigns;
      - cargo test passes (it also checks THIRD-PARTY-NOTICES.txt against Cargo.toml),
        unless -SkipTests;
      - cargo build --release succeeds and the exe reports the version in Cargo.toml;
      - the GnuPG signing key is there and usable (unless -NoSign).

    Signing (GnuPG, as the author's other releases on k3jsj.net): modem-mux.exe.asc and
    mux-companion.exe.asc (armoured detached signatures) go in the zip beside the programs, and <name>.zip.sig (a binary detached
    signature) is made beside the zip. Both are checked with gpg --verify. GnuPG asks for the
    key's passphrase. This is not Windows code signing: SmartScreen still warns (user guide 10).

    Last, make-version-file.ps1 makes dist\version.asc, signed too: once uploaded, running
    multiplexers tell their users of this version. Upload it after everything else.

    It doesn't commit, tag or upload anything. It prints the git tag to make.

.PARAMETER Label
    Added to the version in the names: -Label beta1 makes modem-mux-0.1.0-beta1.zip.

.PARAMETER NotesFile
    A UTF-8 text file with the release notes for version.asc, shown on the status page of
    multiplexers that find this version.

.PARAMETER AllowDirty
    Build even with uncommitted changes (for a trial; the About page then shows
    "+ local changes"). Don't hand such a zip out.

.PARAMETER SkipTests
    Skip cargo test (for a trial run only).

.PARAMETER SignKey
    The GnuPG key to sign with: by default K3JSJ@arrl.net's, the key published on k3jsj.net.

.PARAMETER NoSign
    Don't sign (for a trial run only).

.EXAMPLE
    .\utils-release\make-release.ps1 -NotesFile notes.txt
.EXAMPLE
    .\utils-release\make-release.ps1 -Label beta1
.EXAMPLE
    .\utils-release\make-release.ps1 -AllowDirty -SkipTests     # a quick trial
#>
[CmdletBinding()]
param(
    [string]$Label = '',
    [string]$NotesFile = '',
    [switch]$AllowDirty,
    [switch]$SkipTests,
    [string]$SignKey = '821AC5446D1B881F285D2FF6A65148C15EA5530E',
    [switch]$NoSign
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot

# The companion app is built outside this folder, which may be in OneDrive.
$CompanionTarget = Join-Path $env:LOCALAPPDATA 'Temp\mux-companion-target'
$CompanionExe = Join-Path $CompanionTarget 'release\mux-companion.exe'

# The release: these files, flat in one folder. The launchers look for modem-mux.exe beside
# themselves, and the About page reads the text files and the PDF from next to the exe.
$Files = @(
    @{ From = 'target\release\modem-mux.exe'; As = 'modem-mux.exe' },
    @{ From = $CompanionExe; As = 'mux-companion.exe' },
    @{ From = 'Start-Mux-WebUI.bat' },
    @{ From = 'Start-Mux-WebUI.ps1' },     # Start-Mux-GUI.ps1 needs it
    @{ From = 'Start-Mux-GUI.bat' },
    @{ From = 'Start-Mux-GUI.ps1' },
    @{ From = 'mux.example.toml' },
    @{ From = 'docs\user-guide.pdf'; As = 'user-guide.pdf' },
    @{ From = 'DISCLAIMER.txt' },
    @{ From = 'LICENSE' },
    @{ From = 'THIRD-PARTY-NOTICES.txt' }
)

function Fail([string]$Message) {
    Write-Host ''
    Write-Host "make-release: $Message" -ForegroundColor Red
    exit 1
}

function Step([string]$Message) {
    Write-Host "== $Message" -ForegroundColor Cyan
}

function Invoke-Checked([string]$What, [scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { Fail "$What failed (exit code $LASTEXITCODE)." }
}

Push-Location $Root
try {
    foreach ($tool in 'git', 'cargo') {
        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { Fail "$tool was not found on PATH." }
    }

    # The version, from Cargo.toml's [package] section.
    $cargo = Get-Content -LiteralPath 'Cargo.toml' -Raw
    if ($cargo -notmatch '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"') { Fail 'no version in Cargo.toml [package].' }
    $Version = $Matches[1]
    if ($Label -and $Label -notmatch '^[A-Za-z0-9.]+$') { Fail "-Label may hold only letters, digits and dots (got '$Label')." }
    $Name = if ($Label) { "modem-mux-$Version-$Label" } else { "modem-mux-$Version" }
    $Tag = if ($Label) { "v$Version-$Label" } else { "v$Version" }
    Step "Release $Name"

    Step 'Checking the source tree'
    $dirty = @(git status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0) { Fail 'git status failed: is this the modem-multiplexer folder?' }
    if ($dirty.Count -gt 0) {
        if (-not $AllowDirty) {
            Fail ("uncommitted changes (commit them, or use -AllowDirty for a trial):`n  " + ($dirty -join "`n  "))
        }
        Write-Warning "Uncommitted changes: this zip is a trial, don't hand it out."
    }
    $commit = (git rev-parse --short HEAD).Trim()

    # The PDF is made by hand (utils-docs/make-user-guide-pdf.py): catch a stale one.
    $guideAt = [long](git log -1 --format=%ct -- docs/06-user-guide.md)
    $pdfAt = [long](git log -1 --format=%ct -- docs/user-guide.pdf)
    if ($pdfAt -eq 0) { Fail 'docs/user-guide.pdf is not committed: make it with python utils-docs/make-user-guide-pdf.py and commit it.' }
    if ($guideAt -gt $pdfAt) {
        Fail 'docs/06-user-guide.md was committed after docs/user-guide.pdf: remake the PDF with python utils-docs/make-user-guide-pdf.py and commit it.'
    }

    $exe = Join-Path $Root 'target\release\modem-mux.exe'
    $running = @(Get-Process -Name 'modem-mux' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
    if ($running.Count -gt 0) {
        Fail ("modem-mux.exe is running from target\release (process " + ($running.Id -join ', ') + "): shut it down from its status page first, so it can be rebuilt.")
    }

    foreach ($f in $Files) {
        if ($f.From -like 'target\*' -or $f.From -eq $CompanionExe) { continue }   # built below
        if (-not (Test-Path -LiteralPath $f.From -PathType Leaf)) { Fail "$($f.From) is missing." }
    }
    if ($NotesFile -and -not (Test-Path -LiteralPath $NotesFile -PathType Leaf)) { Fail "the release notes, $NotesFile, were not found." }
    # GnuPG: Gpg4win's (it holds the keys), else whatever is on PATH.
    $gpg = $null
    if (-not $NoSign) {
        $gpg = @("$env:ProgramFiles\GnuPG\bin\gpg.exe", "${env:ProgramFiles(x86)}\GnuPG\bin\gpg.exe") |
            Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $gpg) { $gpg = (Get-Command gpg -ErrorAction SilentlyContinue).Source }
        if (-not $gpg) { Fail 'GnuPG (gpg.exe) was not found: install Gpg4win, or use -NoSign for a trial.' }
        $sec = @(& $gpg --batch --list-secret-keys --with-colons $SignKey)
        if ($LASTEXITCODE -ne 0 -or -not ($sec -match '^sec:')) { Fail "no secret key $SignKey in $gpg's keyring." }
        $validity = (($sec -match '^sec:')[0] -split ':')[1]
        if ($validity -in 'e', 'r', 'd', 'i') { Fail "key $SignKey can't sign (validity '$validity': expired, revoked, disabled or invalid)." }
    } else {
        Write-Warning 'Not signed: this zip is a trial, don''t hand it out.'
    }

    $example = Get-Content -LiteralPath 'mux.example.toml' -Raw
    # Every quoted callsign-shaped word (prefix, a digit, 1-4 letters), wherever it is.
    $calls = [regex]::Matches($example, '"([A-Za-z0-9]{1,3}[0-9][A-Za-z]{1,4})"') | ForEach-Object { $_.Groups[1].Value.ToUpper() }
    $real = @($calls | Where-Object { $_ -notmatch '^N[0-9]CALL$' })
    if ($real.Count -gt 0) { Fail ("mux.example.toml names a real callsign (" + ($real -join ', ') + "): use N0CALL.") }

    if ($SkipTests) {
        Write-Warning 'Tests skipped: this zip is a trial, don''t hand it out.'
    } else {
        Step 'cargo test'
        Invoke-Checked 'cargo test' { cargo test --quiet }
    }

    Step 'cargo build --release'
    Invoke-Checked 'cargo build --release' { cargo build --release --quiet }
    $reported = (& $exe --version) -join ' '
    if ($reported -notmatch [regex]::Escape($Version)) { Fail "the exe reports '$reported', not version $Version." }

    # Its own folder for the build output: the mux's build must not change.
    $oldTarget = $env:CARGO_TARGET_DIR
    $env:CARGO_TARGET_DIR = $CompanionTarget
    Push-Location (Join-Path $Root 'companion-app')
    try {
        if (-not $SkipTests) {
            Step 'cargo test (companion app)'
            Invoke-Checked 'cargo test (companion app)' { cargo test --quiet --locked }
        }
        Step 'cargo build --release (companion app)'
        Invoke-Checked 'cargo build --release (companion app)' { cargo build --release --quiet --locked }
    }
    finally {
        Pop-Location
        $env:CARGO_TARGET_DIR = $oldTarget
    }

    Step 'Assembling'
    $dist = Join-Path $Root 'dist'
    $stage = Join-Path $dist $Name
    $zip = Join-Path $dist "$Name.zip"
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
    New-Item -ItemType Directory -Path $stage | Out-Null
    foreach ($f in $Files) {
        $as = if ($f.As) { $f.As } else { Split-Path -Leaf $f.From }
        $from = if ([IO.Path]::IsPathRooted($f.From)) { $f.From } else { Join-Path $Root $f.From }
        Copy-Item -LiteralPath $from -Destination (Join-Path $stage $as)
    }
    $expected = $Files.Count
    if ($gpg) {
        Step "Signing the programs with key $SignKey (GnuPG asks for the passphrase)"
        foreach ($n in 'modem-mux.exe', 'mux-companion.exe') {
            $exeIn = Join-Path $stage $n
            Invoke-Checked "gpg (signing $n)" { & $gpg --yes --local-user $SignKey --armor --detach-sign --output "$exeIn.asc" $exeIn }
            Invoke-Checked "gpg --verify ($n.asc)" { & $gpg --verify "$exeIn.asc" $exeIn }
            $expected++
        }
    }
    $got = @(Get-ChildItem -LiteralPath $stage -Recurse -File)
    if ($got.Count -ne $expected) { Fail "expected $expected files in $stage, found $($got.Count)." }

    # The zip holds the folder, so it unpacks into modem-mux-<version>\.
    Compress-Archive -LiteralPath $stage -DestinationPath $zip -CompressionLevel Optimal
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLower()
    $sig = "$zip.sig"
    if (Test-Path -LiteralPath $sig) { Remove-Item -LiteralPath $sig -Force }
    if ($gpg) {
        Step 'Signing the zip'
        Invoke-Checked 'gpg (signing the zip)' { & $gpg --yes --local-user $SignKey --detach-sign --output $sig $zip }
        Invoke-Checked 'gpg --verify (the zip)' { & $gpg --verify $sig $zip }
    }

    # What running multiplexers read. A trial's old one goes too, so it can't be uploaded by mistake.
    $versionFile = Join-Path $dist 'version.asc'
    if (Test-Path -LiteralPath $versionFile) { Remove-Item -LiteralPath $versionFile -Force }
    if ($gpg) {
        Step 'Making version.asc'
        $made = @{ ZipName = "$Name.zip"; NotesFile = $NotesFile; OutDir = $dist; SignKey = $SignKey; Gpg = $gpg }
        Invoke-Checked 'make-version-file.ps1' { & (Join-Path $PSScriptRoot 'make-version-file.ps1') @made }
    }

    Write-Host ''
    Write-Host "Made $zip" -ForegroundColor Green
    Write-Host ("  {0:N0} KB, from commit {1}{2}" -f ((Get-Item -LiteralPath $zip).Length / 1KB), $commit, $(if ($dirty.Count) { ' + local changes' } else { '' }))
    Write-Host "  SHA-256 $hash"
    if ($gpg) { Write-Host "  Signed: $sig, and an .asc for each program inside (key $SignKey)" }
    Write-Host ''
    $got | Sort-Object Name | ForEach-Object { Write-Host ("  {0,-26} {1,10:N0} bytes" -f $_.Name, $_.Length) }
    Write-Host ''
    if (-not $dirty.Count -and -not $SkipTests -and $gpg) {
        Write-Host "To mark this release in git:  git tag -a $Tag -m `"$Name`"  then  git push origin $Tag"
        Write-Host ''
        Write-Host 'To publish, upload to downloads.k3jsj.net/modem-multiplexer/ in this order:'
        Write-Host "  1. $Name.zip and $Name.zip.sig, and try the download"
        Write-Host '  2. the catalog files, if they changed (docs/08)'
        Write-Host '  3. version.asc, LAST: from then on, multiplexers tell their users of this version'
    }
}
finally {
    Pop-Location
}
