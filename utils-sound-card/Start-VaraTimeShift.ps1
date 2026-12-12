<#
.SYNOPSIS
    GUI launcher that starts VARA with a simulated date and time.

.DESCRIPTION
    Pick a VARA folder, a date and a time, then click "Launch VARA". VARA is
    started through NirSoft RunAsDate, so only VARA sees the chosen date/time.
    The Windows clock is not changed. Sound devices (e.g. VB-Audio Voicemeeter)
    and VARA's TCP ports for VarAC work as normal.

    Start VARA with this tool BEFORE starting VarAC, and turn off VarAC's
    option to launch VARA itself (otherwise VarAC starts VARA with the real date).

.NOTES
    Author : K3JSJ
    Credit : Date/time simulation is provided by RunAsDate, freeware by
             Nir Sofer (NirSoft) - https://www.nirsoft.net/utils/run_as_date.html
             RunAsDate is used unmodified from the RunAsDate subfolder.
#>

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

# Render crisply on high-DPI displays.
try {
    Add-Type -Namespace Native -Name Dpi -ErrorAction Stop -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
'@
    [void][Native.Dpi]::SetProcessDPIAware()
} catch { }

[System.Windows.Forms.Application]::EnableVisualStyles()

# ---------------------------------------------------------------- settings ---
$ScriptDir     = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$RunAsDatePath = Join-Path $ScriptDir 'RunAsDate\RunAsDate.exe'
$AvatarPath    = Join-Path $ScriptDir 'images\K3JSJ_avatar_256_by_256.png'
$DefaultFolder = 'C:\VARA_v4.9.1'
$DefaultDate   = [datetime]::new(2027, 1, 1, 0, 1, 0)
$VaraExeNames  = @('VARA.exe', 'VARAFM.exe', 'VARASAT.exe')
$RunAsDateUrl  = 'https://www.nirsoft.net/utils/run_as_date.html'

# Unicode characters built from code points so the file stays plain ASCII.
$chCheck = [char]0x2713; $chPlay = [char]0x25B6; $chCopy = [char]0x00A9; $chDash = [char]0x2014

# ------------------------------------------------------------------ theme ---
function New-Color([string]$hex) { [System.Drawing.ColorTranslator]::FromHtml($hex) }
$Theme = @{
    Header      = New-Color '#1F2937'
    HeaderText  = New-Color '#FFFFFF'
    HeaderSub   = New-Color '#D1D5DB'
    Gold        = New-Color '#F2A900'
    Accent      = New-Color '#B91C1C'
    AccentHover = New-Color '#991B1B'
    AccentDown  = New-Color '#7F1D1D'
    AccentSoft  = New-Color '#FEF2F2'
    Body        = New-Color '#FFFFFF'
    Text        = New-Color '#111827'
    Muted       = New-Color '#6B7280'
    Ok          = New-Color '#15803D'
    Error       = New-Color '#B91C1C'
    Footer      = New-Color '#F3F4F6'
    Border      = New-Color '#E5E7EB'
    Disabled    = New-Color '#9CA3AF'
}
$FontBase    = New-Object System.Drawing.Font('Segoe UI', 9.75)
$FontSection = New-Object System.Drawing.Font('Segoe UI Semibold', 8.25)
$FontTitle   = New-Object System.Drawing.Font('Segoe UI Semibold', 18)
$FontSub     = New-Object System.Drawing.Font('Segoe UI', 9.75)
$FontPreview = New-Object System.Drawing.Font('Segoe UI Semibold', 11)
$FontButton  = New-Object System.Drawing.Font('Segoe UI Semibold', 11.25)
$FontSmall   = New-Object System.Drawing.Font('Segoe UI', 8.25)

# ---------------------------------------------------------------- helpers ---
function Get-VaraExe([string]$folder) {
    if ([string]::IsNullOrWhiteSpace($folder)) { return $null }
    foreach ($name in $VaraExeNames) {
        try {
            $p = Join-Path $folder.Trim() $name
            if (Test-Path -LiteralPath $p -PathType Leaf) { return $p }
        } catch { }
    }
    return $null
}

function New-Label($text, $x, $y, $font, $color) {
    $l = New-Object System.Windows.Forms.Label
    $l.Text = $text; $l.AutoSize = $true
    $l.Location = New-Object System.Drawing.Point($x, $y)
    $l.Font = $font; $l.ForeColor = $color; $l.BackColor = [System.Drawing.Color]::Transparent
    return $l
}

function Set-Status([string]$text, $color) {
    $statusLabel.ForeColor = $color
    $statusLabel.Text = $text
}

# Load the avatar into memory so the PNG file is not kept locked.
$avatar = $null
if (Test-Path -LiteralPath $AvatarPath) {
    try {
        $tmp = [System.Drawing.Image]::FromFile($AvatarPath)
        $avatar = New-Object System.Drawing.Bitmap($tmp)
        $tmp.Dispose()
    } catch { $avatar = $null }
}

# ------------------------------------------------------------------- form ---
$form = New-Object System.Windows.Forms.Form
$form.SuspendLayout()
$form.AutoScaleDimensions = New-Object System.Drawing.SizeF(96, 96)
$form.AutoScaleMode   = [System.Windows.Forms.AutoScaleMode]::Dpi
$form.Text            = 'VARA Time Shift'
$form.ClientSize      = New-Object System.Drawing.Size(560, 596)
$form.StartPosition   = 'CenterScreen'
$form.FormBorderStyle = 'FixedSingle'
$form.MaximizeBox     = $false
$form.BackColor       = $Theme.Body
$form.ForeColor       = $Theme.Text
$form.Font            = $FontBase
if ($avatar) {
    try { $form.Icon = [System.Drawing.Icon]::FromHandle((New-Object System.Drawing.Bitmap($avatar, 64, 64)).GetHicon()) } catch { }
}

$tips = New-Object System.Windows.Forms.ToolTip
$tips.AutoPopDelay = 15000

# --- header ---
$header = New-Object System.Windows.Forms.Panel
$header.Dock = 'Top'; $header.Height = 120; $header.BackColor = $Theme.Header

$goldBar = New-Object System.Windows.Forms.Panel
$goldBar.Dock = 'Bottom'; $goldBar.Height = 4; $goldBar.BackColor = $Theme.Gold
$header.Controls.Add($goldBar)

$pic = New-Object System.Windows.Forms.PictureBox
$pic.Location = New-Object System.Drawing.Point(24, 16)
$pic.Size     = New-Object System.Drawing.Size(84, 84)
$pic.SizeMode = 'Zoom'
$pic.BackColor = [System.Drawing.Color]::Transparent
$pic.Image    = $avatar
$tips.SetToolTip($pic, 'K3JSJ')
$header.Controls.Add($pic)

$header.Controls.Add((New-Label 'VARA Time Shift' 124 20 $FontTitle $Theme.HeaderText))
$sub = New-Label "Launch VARA with a simulated date and time.`nYour Windows clock is not changed." 127 62 $FontSub $Theme.HeaderSub
$header.Controls.Add($sub)

# --- footer ---
$footer = New-Object System.Windows.Forms.Panel
$footer.Dock = 'Bottom'; $footer.Height = 62; $footer.BackColor = $Theme.Footer

$footerLine = New-Object System.Windows.Forms.Panel
$footerLine.Dock = 'Top'; $footerLine.Height = 1; $footerLine.BackColor = $Theme.Border
$footer.Controls.Add($footerLine)

$footer.Controls.Add((New-Label "Date/time simulation by RunAsDate $chCopy Nir Sofer, NirSoft (freeware)" 22 12 $FontSmall $Theme.Muted))

$link = New-Object System.Windows.Forms.LinkLabel
$link.Text = 'www.nirsoft.net/utils/run_as_date.html'
$link.AutoSize = $true
$link.Location = New-Object System.Drawing.Point(22, 32)
$link.Font = $FontSmall
$link.LinkColor = $Theme.Accent; $link.ActiveLinkColor = $Theme.AccentDown; $link.VisitedLinkColor = $Theme.Accent
$link.LinkBehavior = 'HoverUnderline'
$link.Add_LinkClicked({ Start-Process $RunAsDateUrl })
$footer.Controls.Add($link)

$byLabel = New-Label 'Script by K3JSJ' 0 22 $FontSmall $Theme.Muted
$byLabel.AutoSize = $false
$byLabel.Size = New-Object System.Drawing.Size(140, 18)
$byLabel.Location = New-Object System.Drawing.Point(398, 22)
$byLabel.TextAlign = 'MiddleRight'
$footer.Controls.Add($byLabel)

# --- VARA folder ---
$form.Controls.Add((New-Label 'VARA FOLDER' 24 140 $FontSection $Theme.Muted))

$folderBox = New-Object System.Windows.Forms.ComboBox
$folderBox.DropDownStyle = 'DropDown'
$folderBox.Location = New-Object System.Drawing.Point(24, 162)
$folderBox.Size     = New-Object System.Drawing.Size(408, 26)
$folderBox.FlatStyle = 'System'
$found = @(Get-ChildItem -LiteralPath 'C:\' -Directory -Filter 'VARA*' -ErrorAction SilentlyContinue |
           Where-Object { Get-VaraExe $_.FullName } | ForEach-Object { $_.FullName } | Sort-Object)
foreach ($f in $found) { [void]$folderBox.Items.Add($f) }
$folderBox.Text = $DefaultFolder
$form.Controls.Add($folderBox)

$browseBtn = New-Object System.Windows.Forms.Button
$browseBtn.Text = 'Browse...'
$browseBtn.Location = New-Object System.Drawing.Point(442, 161)
$browseBtn.Size     = New-Object System.Drawing.Size(94, 28)
$browseBtn.FlatStyle = 'Flat'
$browseBtn.FlatAppearance.BorderColor = $Theme.Border
$browseBtn.BackColor = $Theme.Body
$browseBtn.Cursor = 'Hand'
$form.Controls.Add($browseBtn)

$folderStatus = New-Label '' 24 194 $FontSmall $Theme.Muted
$form.Controls.Add($folderStatus)

# --- date and time ---
$form.Controls.Add((New-Label 'SIMULATED DATE AND TIME' 24 226 $FontSection $Theme.Muted))

$datePicker = New-Object System.Windows.Forms.DateTimePicker
$datePicker.Format = 'Custom'
$datePicker.CustomFormat = 'MM/dd/yyyy'
$datePicker.Location = New-Object System.Drawing.Point(24, 248)
$datePicker.Size     = New-Object System.Drawing.Size(300, 26)
$datePicker.Value    = $DefaultDate
$form.Controls.Add($datePicker)

$timePicker = New-Object System.Windows.Forms.DateTimePicker
$timePicker.Format = 'Custom'
$timePicker.CustomFormat = 'h:mm:ss tt'
$timePicker.ShowUpDown = $true
$timePicker.Location = New-Object System.Drawing.Point(336, 248)
$timePicker.Size     = New-Object System.Drawing.Size(200, 26)
$timePicker.Value    = $DefaultDate
$form.Controls.Add($timePicker)

$preview = New-Object System.Windows.Forms.Panel
$preview.Location  = New-Object System.Drawing.Point(24, 288)
$preview.Size      = New-Object System.Drawing.Size(512, 58)
$preview.BackColor = $Theme.AccentSoft
$previewBar = New-Object System.Windows.Forms.Panel
$previewBar.Dock = 'Left'; $previewBar.Width = 4; $previewBar.BackColor = $Theme.Accent
$preview.Controls.Add($previewBar)
$preview.Controls.Add((New-Label 'VARA WILL SEE THE DATE AS' 16 8 $FontSection $Theme.Muted))
$previewValue = New-Label '' 15 26 $FontPreview $Theme.Accent
$preview.Controls.Add($previewValue)
$form.Controls.Add($preview)

# --- options ---
$form.Controls.Add((New-Label 'OPTIONS' 24 362 $FontSection $Theme.Muted))

$cbMove = New-Object System.Windows.Forms.CheckBox
$cbMove.Text = 'Keep the clock running from the chosen time (recommended)'
$cbMove.Location = New-Object System.Drawing.Point(26, 384)
$cbMove.AutoSize = $true
$cbMove.Checked = $true
$tips.SetToolTip($cbMove, "RunAsDate /movetime`nWhen off, VARA's clock stays frozen at the chosen time, which can upset normal operation.")
$form.Controls.Add($cbMove)

$cbImmediate = New-Object System.Windows.Forms.CheckBox
$cbImmediate.Text = 'Immediate mode: apply the date as soon as VARA starts'
$cbImmediate.Location = New-Object System.Drawing.Point(26, 410)
$cbImmediate.AutoSize = $true
$cbImmediate.Checked = $true
$tips.SetToolTip($cbImmediate, "RunAsDate /immediate`nTurn this off if VARA crashes on startup.")
$form.Controls.Add($cbImmediate)

# --- launch ---
$runBtn = New-Object System.Windows.Forms.Button
$runBtn.Text = "$chPlay   Launch VARA"
$runBtn.Location = New-Object System.Drawing.Point(24, 448)
$runBtn.Size     = New-Object System.Drawing.Size(512, 46)
$runBtn.FlatStyle = 'Flat'
$runBtn.FlatAppearance.BorderSize = 0
$runBtn.FlatAppearance.MouseOverBackColor = $Theme.AccentHover
$runBtn.FlatAppearance.MouseDownBackColor = $Theme.AccentDown
$runBtn.BackColor = $Theme.Accent
$runBtn.ForeColor = [System.Drawing.Color]::White
$runBtn.Font = $FontButton
$runBtn.Cursor = 'Hand'
$runBtn.Add_EnabledChanged({
    $this.BackColor = if ($this.Enabled) { $Theme.Accent } else { $Theme.Disabled }
})
$form.Controls.Add($runBtn)

$statusLabel = New-Object System.Windows.Forms.Label
$statusLabel.AutoSize = $false
$statusLabel.Location = New-Object System.Drawing.Point(24, 502)
$statusLabel.Size     = New-Object System.Drawing.Size(512, 28)
$statusLabel.TextAlign = 'MiddleCenter'
$statusLabel.Font = $FontSmall
$statusLabel.ForeColor = $Theme.Muted
$statusLabel.Text = 'Start VARA here first, then open VarAC.'
$form.Controls.Add($statusLabel)

$form.Controls.Add($header)
$form.Controls.Add($footer)

# ----------------------------------------------------------------- logic ---
$runAsDateOk = Test-Path -LiteralPath $RunAsDatePath -PathType Leaf

function Get-TargetDate {
    $t = $timePicker.Value
    return $datePicker.Value.Date.Add([timespan]::new($t.Hour, $t.Minute, $t.Second))
}

function Update-Preview {
    $previewValue.Text = (Get-TargetDate).ToString("dddd, MMMM d, yyyy  '$chDash'  h:mm:ss tt")
}

function Update-FolderStatus {
    $exe = Get-VaraExe $folderBox.Text
    if ($exe) {
        $folderStatus.ForeColor = $Theme.Ok
        $folderStatus.Text = "$chCheck  Found $(Split-Path -Leaf $exe)"
    } else {
        $folderStatus.ForeColor = $Theme.Error
        $folderStatus.Text = 'No VARA.exe or VARAFM.exe in this folder'
    }
    $runBtn.Enabled = [bool]$exe -and $runAsDateOk
}

$folderBox.Add_TextChanged({ Update-FolderStatus })
$folderBox.Add_SelectedIndexChanged({ Update-FolderStatus })
$datePicker.Add_ValueChanged({ Update-Preview })
$timePicker.Add_ValueChanged({ Update-Preview })

$browseBtn.Add_Click({
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    $dlg.Description = 'Select the VARA folder (the one containing VARA.exe)'
    if (Test-Path -LiteralPath $folderBox.Text) { $dlg.SelectedPath = $folderBox.Text }
    if ($dlg.ShowDialog($form) -eq 'OK') { $folderBox.Text = $dlg.SelectedPath }
    $dlg.Dispose()
})

$runBtn.Add_Click({
    $folder = $folderBox.Text.Trim().TrimEnd('\')
    $exe = Get-VaraExe $folder
    if (-not $exe) { return }

    # Two copies from the same folder would fight over the same TCP ports.
    $procName = [System.IO.Path]::GetFileNameWithoutExtension($exe)
    $already = @(Get-Process -Name $procName -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
    if ($already.Count -gt 0) {
        $answer = [System.Windows.Forms.MessageBox]::Show($form,
            "This copy of VARA is already running:`n$exe`n`nA second copy from the same folder will clash on its TCP ports. Close it first.`n`nLaunch anyway?",
            'VARA is already running', 'YesNo', 'Warning', 'Button2')
        if ($answer -ne 'Yes') { return }
    }

    $target = Get-TargetDate
    $inv = [System.Globalization.CultureInfo]::InvariantCulture
    # RunAsDate expects dd\mm\yyyy hh:mm:ss
    $dateArg = '{0}\{1}\{2}' -f $target.ToString('dd', $inv), $target.ToString('MM', $inv), $target.ToString('yyyy', $inv)
    $timeArg = $target.ToString('HH:mm:ss', $inv)

    $argList = @()
    if ($cbImmediate.Checked) { $argList += '/immediate' }
    if ($cbMove.Checked)      { $argList += '/movetime' }
    $argList += '/startin', "`"$folder`"", $dateArg, $timeArg, "`"$exe`""

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $RunAsDatePath
    $psi.Arguments = $argList -join ' '
    $psi.WorkingDirectory = $folder
    $psi.UseShellExecute = $true
    try {
        [void][System.Diagnostics.Process]::Start($psi)
        Set-Status "$chCheck  Started $(Split-Path -Leaf $exe) at $($target.ToString('MMM d, yyyy h:mm:ss tt')). You can open VarAC now." $Theme.Ok
    } catch {
        Set-Status "Could not start RunAsDate: $($_.Exception.Message)" $Theme.Error
    }
})

# ------------------------------------------------------------------ start ---
Update-Preview
Update-FolderStatus
if (-not $runAsDateOk) {
    Set-Status "RunAsDate.exe not found at $RunAsDatePath" $Theme.Error
}

$form.ResumeLayout($false)
$form.Add_Shown({ $runBtn.Focus() })
[void]$form.ShowDialog()

$form.Dispose()
if ($avatar) { $avatar.Dispose() }
