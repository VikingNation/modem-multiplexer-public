<#
.SYNOPSIS
    Low-level white noise (AWGN) generator for VARA / Voicemeeter setups.

.DESCRIPTION
    Plays continuous Gaussian white noise into a chosen sound output, at a
    level you set in dBFS (RMS). Feeding a little noise into a purely digital
    Voicemeeter loopback gives VARA a real noise floor, so its waterfall stops
    showing the grainy "dithering" pattern of near-silence.

    Typical use: pick an unused Voicemeeter input (e.g. "VM IN 3"), then in
    Voicemeeter route that strip to the buses your VARA modems listen on
    (e.g. B1 and B2), with A1 turned off on that strip.

    Output format: 48000 Hz, 16-bit, stereo, with independent noise on each channel.

.PARAMETER List
    Print the output devices and exit (no window).

.PARAMETER Test
    Play noise on device index -Device for -Seconds, then exit (no window).

.PARAMETER Level
    Noise RMS level in dBFS for -Test (-90 to 0).

    Levels up to 0 dBFS are allowed for SNR threshold testing. Gaussian noise
    peaks run 3-4x above its RMS, so above roughly -12 dBFS some samples clip
    and the noise is no longer purely Gaussian. The window shows the clipped
    percentage live. For still more noise, raise the noise strip's fader in
    Voicemeeter (up to +12 dB) or lower the modems' TX level instead.

    Every start, stop and level change is appended with a timestamp to
    NoiseGenerator.log.csv next to this script, so levels can be lined up
    against packet captures (Mercury/VARA SN, CONNECTED, DISCONNECTED).

.NOTES
    Author : K3JSJ
#>
param(
    [switch]$List,
    [switch]$Test,
    [int]$Device = 0,
    [ValidateRange(-90, 0)][double]$Level = -50,
    [int]$Seconds = 2
)

# ------------------------------------------------------------ audio engine ---
if (-not ('AwgnNoiseGenerator' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;

public static class WinMM {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct WAVEOUTCAPS {
        public ushort wMid; public ushort wPid; public uint vDriverVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string szPname;
        public uint dwFormats; public ushort wChannels; public ushort wReserved1; public uint dwSupport;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct WAVEFORMATEX {
        public ushort wFormatTag; public ushort nChannels; public uint nSamplesPerSec;
        public uint nAvgBytesPerSec; public ushort nBlockAlign; public ushort wBitsPerSample; public ushort cbSize;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct WAVEHDR {
        public IntPtr lpData; public uint dwBufferLength; public uint dwBytesRecorded; public IntPtr dwUser;
        public uint dwFlags; public uint dwLoops; public IntPtr lpNext; public IntPtr reserved;
    }
    [DllImport("winmm.dll")] public static extern uint waveOutGetNumDevs();
    [DllImport("winmm.dll", CharSet = CharSet.Unicode)]
    public static extern uint waveOutGetDevCaps(UIntPtr id, ref WAVEOUTCAPS caps, uint size);
    [DllImport("winmm.dll")]
    public static extern uint waveOutOpen(out IntPtr h, UIntPtr id, ref WAVEFORMATEX fmt, IntPtr cb, IntPtr inst, uint flags);
    [DllImport("winmm.dll")] public static extern uint waveOutPrepareHeader(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveOutUnprepareHeader(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveOutWrite(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveOutReset(IntPtr h);
    [DllImport("winmm.dll")] public static extern uint waveOutClose(IntPtr h);
}

public class AwgnNoiseGenerator {
    const int SampleRate = 48000, Channels = 2, BufferMs = 40, BufferCount = 6;
    const uint CALLBACK_EVENT = 0x50000, WHDR_DONE = 1;

    IntPtr hWave = IntPtr.Zero;
    IntPtr[] headers, data;
    AutoResetEvent evt;
    Thread worker;
    volatile bool running;
    volatile float amplitude;
    double levelDb = -50;
    readonly int samplesPerBuffer = SampleRate * BufferMs / 1000 * Channels;
    readonly int hdrSize = Marshal.SizeOf(typeof(WinMM.WAVEHDR));
    readonly int flagsOffset = (int)Marshal.OffsetOf(typeof(WinMM.WAVEHDR), "dwFlags");
    readonly Random rng = new Random();
    short[] scratch;
    long clippedSamples, totalSamples;

    public AwgnNoiseGenerator() { LevelDbfs = -50; }

    public static string[] ListDevices() {
        uint n = WinMM.waveOutGetNumDevs();
        string[] names = new string[n];
        for (uint i = 0; i < n; i++) {
            WinMM.WAVEOUTCAPS caps = new WinMM.WAVEOUTCAPS();
            uint r = WinMM.waveOutGetDevCaps(new UIntPtr(i), ref caps, (uint)Marshal.SizeOf(caps));
            names[i] = r == 0 ? caps.szPname : ("(device " + i + ")");
        }
        return names;
    }

    // Noise RMS level in dBFS, relative to 16-bit full scale (32767).
    public double LevelDbfs {
        get { return levelDb; }
        set { levelDb = value; amplitude = (float)(32767.0 * Math.Pow(10.0, value / 20.0)); }
    }

    public bool IsRunning { get { return running; } }

    // Fraction of samples clipped since the last call (0..1), then resets the count.
    public double TakeClipFraction() {
        long c = Interlocked.Exchange(ref clippedSamples, 0);
        long t = Interlocked.Exchange(ref totalSamples, 0);
        return t == 0 ? 0.0 : (double)c / t;
    }

    public void Start(int deviceIndex) {
        if (running) Stop();
        WinMM.WAVEFORMATEX fmt = new WinMM.WAVEFORMATEX();
        fmt.wFormatTag = 1; fmt.nChannels = Channels; fmt.nSamplesPerSec = SampleRate;
        fmt.wBitsPerSample = 16; fmt.nBlockAlign = (ushort)(Channels * 2);
        fmt.nAvgBytesPerSec = (uint)(SampleRate * fmt.nBlockAlign); fmt.cbSize = 0;

        evt = new AutoResetEvent(false);
        uint r = WinMM.waveOutOpen(out hWave, new UIntPtr((uint)deviceIndex), ref fmt,
                                   evt.SafeWaitHandle.DangerousGetHandle(), IntPtr.Zero, CALLBACK_EVENT);
        if (r != 0) { evt.Dispose(); evt = null; hWave = IntPtr.Zero; throw new Exception("waveOutOpen failed, MMRESULT " + r); }

        scratch = new short[samplesPerBuffer];
        headers = new IntPtr[BufferCount];
        data = new IntPtr[BufferCount];
        int bytes = samplesPerBuffer * 2;
        for (int i = 0; i < BufferCount; i++) {
            data[i] = Marshal.AllocHGlobal(bytes);
            headers[i] = Marshal.AllocHGlobal(hdrSize);
            WinMM.WAVEHDR h = new WinMM.WAVEHDR();
            h.lpData = data[i]; h.dwBufferLength = (uint)bytes;
            Marshal.StructureToPtr(h, headers[i], false);
            WinMM.waveOutPrepareHeader(hWave, headers[i], (uint)hdrSize);
            Fill(data[i]);
            WinMM.waveOutWrite(hWave, headers[i], (uint)hdrSize);
        }
        running = true;
        worker = new Thread(Loop);
        worker.IsBackground = true;
        worker.Priority = ThreadPriority.AboveNormal;
        worker.Start();
    }

    void Loop() {
        while (running) {
            evt.WaitOne(100);
            for (int i = 0; i < BufferCount && running; i++) {
                uint flags = (uint)Marshal.ReadInt32(headers[i], flagsOffset);
                if ((flags & WHDR_DONE) != 0) {
                    Fill(data[i]);
                    WinMM.waveOutWrite(hWave, headers[i], (uint)hdrSize);
                }
            }
        }
    }

    // Gaussian white noise via Box-Muller, independent per channel.
    void Fill(IntPtr dest) {
        float a = amplitude;
        int clips = 0;
        for (int i = 0; i < samplesPerBuffer; i += 2) {
            double u1 = 1.0 - rng.NextDouble(), u2 = rng.NextDouble();
            double mag = Math.Sqrt(-2.0 * Math.Log(u1));
            scratch[i]     = Clip(mag * Math.Cos(2 * Math.PI * u2) * a, ref clips);
            scratch[i + 1] = Clip(mag * Math.Sin(2 * Math.PI * u2) * a, ref clips);
        }
        Marshal.Copy(scratch, 0, dest, samplesPerBuffer);
        Interlocked.Add(ref clippedSamples, clips);
        Interlocked.Add(ref totalSamples, samplesPerBuffer);
    }

    static short Clip(double v, ref int clips) {
        if (v > 32767) { clips++; return 32767; }
        if (v < -32768) { clips++; return -32768; }
        return (short)v;
    }

    public void Stop() {
        if (hWave == IntPtr.Zero) return;
        running = false;
        if (worker != null) { worker.Join(1000); worker = null; }
        WinMM.waveOutReset(hWave);
        for (int i = 0; i < BufferCount; i++) {
            WinMM.waveOutUnprepareHeader(hWave, headers[i], (uint)hdrSize);
            Marshal.FreeHGlobal(headers[i]);
            Marshal.FreeHGlobal(data[i]);
        }
        WinMM.waveOutClose(hWave);
        hWave = IntPtr.Zero;
        evt.Dispose(); evt = null;
    }
}
'@
}

# ------------------------------------------------------------ headless modes ---
if ($List) {
    $i = 0
    [AwgnNoiseGenerator]::ListDevices() | ForEach-Object { '{0,2}: {1}' -f $i++, $_ }
    return
}
if ($Test) {
    $gen = New-Object AwgnNoiseGenerator
    $gen.LevelDbfs = $Level
    $name = [AwgnNoiseGenerator]::ListDevices()[$Device]
    "Playing $Level dBFS noise on [$Device] $name for $Seconds s..."
    $gen.Start($Device)
    Start-Sleep -Seconds $Seconds
    "Running: $($gen.IsRunning)"
    "Clipped: {0:0.000}% of samples" -f (100 * $gen.TakeClipFraction())
    $gen.Stop()
    "Stopped cleanly."
    return
}

# ---------------------------------------------------------------------- UI ---
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
try {
    Add-Type -Namespace Native -Name NoiseDpi -ErrorAction Stop -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
'@
    [void][Native.NoiseDpi]::SetProcessDPIAware()
} catch { }
[System.Windows.Forms.Application]::EnableVisualStyles()

$ScriptDir    = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
$SettingsPath = Join-Path $ScriptDir 'NoiseGenerator.settings.json'
$LogPath      = Join-Path $ScriptDir 'NoiseGenerator.log.csv'
$MinDb = -90; $MaxDb = 0; $DefaultDb = -50
$ClipWarnDb = -12   # above this, Gaussian peaks start to clip at 16-bit full scale

$settings = @{ Device = ''; Level = [double]$DefaultDb }
try {
    if (Test-Path -LiteralPath $SettingsPath) {
        $s = Get-Content -LiteralPath $SettingsPath -Raw | ConvertFrom-Json
        if ($s.Device) { $settings.Device = [string]$s.Device }
        if ($null -ne $s.Level) { $settings.Level = [Math]::Round([Math]::Max($MinDb, [Math]::Min($MaxDb, [double]$s.Level)), 1) }
    }
} catch { }

function Save-Settings {
    try {
        @{ Device = [string]$cbDevice.SelectedItem; Level = [double]$nudLevel.Value } |
            ConvertTo-Json | Set-Content -LiteralPath $SettingsPath -Encoding UTF8
    } catch { }
}

# Timestamped CSV of start / stop / level changes, for lining up with packet captures.
function Write-NoiseLog([string]$what) {
    try {
        if (-not (Test-Path -LiteralPath $LogPath)) {
            Set-Content -LiteralPath $LogPath -Value 'timestamp,event,level_dbfs,device' -Encoding ASCII
        }
        $dev = ([string]$cbDevice.SelectedItem) -replace '"', "'"
        $line = '{0},{1},{2:0.0},"{3}"' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss.fff'), $what, [double]$nudLevel.Value, $dev
        Add-Content -LiteralPath $LogPath -Value $line -Encoding ASCII
    } catch { }
}

$gen = New-Object AwgnNoiseGenerator
$gen.LevelDbfs = $settings.Level

$fontUi   = New-Object System.Drawing.Font('Segoe UI', 10)
$fontBold = New-Object System.Drawing.Font('Segoe UI', 10, [System.Drawing.FontStyle]::Bold)
$fontBig  = New-Object System.Drawing.Font('Segoe UI', 16, [System.Drawing.FontStyle]::Bold)

$form = New-Object System.Windows.Forms.Form
$form.Text = 'AWGN Noise Generator'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.StartPosition = 'CenterScreen'
$form.ClientSize = New-Object System.Drawing.Size(460, 330)
$form.Font = $fontUi
$form.BackColor = [System.Drawing.Color]::White

$lblDev = New-Object System.Windows.Forms.Label
$lblDev.Text = 'Output device'
$lblDev.Font = $fontBold
$lblDev.Location = New-Object System.Drawing.Point(16, 16)
$lblDev.AutoSize = $true
$form.Controls.Add($lblDev)

$cbDevice = New-Object System.Windows.Forms.ComboBox
$cbDevice.DropDownStyle = 'DropDownList'
$cbDevice.Location = New-Object System.Drawing.Point(16, 42)
$cbDevice.Size = New-Object System.Drawing.Size(330, 28)
$form.Controls.Add($cbDevice)

$btnRefresh = New-Object System.Windows.Forms.Button
$btnRefresh.Text = 'Refresh'
$btnRefresh.Location = New-Object System.Drawing.Point(356, 41)
$btnRefresh.Size = New-Object System.Drawing.Size(88, 30)
$form.Controls.Add($btnRefresh)

$lblLvl = New-Object System.Windows.Forms.Label
$lblLvl.Text = 'Noise level (RMS)'
$lblLvl.Font = $fontBold
$lblLvl.Location = New-Object System.Drawing.Point(16, 88)
$lblLvl.AutoSize = $true
$form.Controls.Add($lblLvl)

# Fine level entry: type a value or use the arrows / mouse wheel (0.5 dB steps).
$nudLevel = New-Object System.Windows.Forms.NumericUpDown
$nudLevel.Font = $fontBig
$nudLevel.DecimalPlaces = 1
$nudLevel.Increment = 0.5
$nudLevel.Minimum = $MinDb
$nudLevel.Maximum = $MaxDb
$nudLevel.Value = [decimal]$settings.Level
$nudLevel.TextAlign = 'Right'
$nudLevel.Location = New-Object System.Drawing.Point(250, 78)
$nudLevel.Size = New-Object System.Drawing.Size(116, 36)
$form.Controls.Add($nudLevel)

$lblDb = New-Object System.Windows.Forms.Label
$lblDb.Text = 'dBFS'
$lblDb.Font = $fontBig
$lblDb.Location = New-Object System.Drawing.Point(370, 80)
$lblDb.Size = New-Object System.Drawing.Size(80, 32)
$form.Controls.Add($lblDb)

$tbLevel = New-Object System.Windows.Forms.TrackBar
$tbLevel.Minimum = $MinDb
$tbLevel.Maximum = $MaxDb
$tbLevel.TickFrequency = 10
$tbLevel.SmallChange = 1
$tbLevel.LargeChange = 5
$tbLevel.Value = [int][Math]::Round($settings.Level)
$tbLevel.Location = New-Object System.Drawing.Point(12, 116)
$tbLevel.Size = New-Object System.Drawing.Size(436, 45)
$form.Controls.Add($tbLevel)

$lblScale = New-Object System.Windows.Forms.Label
$lblScale.Text = "$MinDb dBFS (quieter)" + (' ' * 30) + "$MaxDb dBFS (louder)"
$lblScale.ForeColor = [System.Drawing.Color]::DimGray
$lblScale.Font = New-Object System.Drawing.Font('Segoe UI', 8)
$lblScale.Location = New-Object System.Drawing.Point(16, 160)
$lblScale.Size = New-Object System.Drawing.Size(430, 18)
$form.Controls.Add($lblScale)

$lblClip = New-Object System.Windows.Forms.Label
$lblClip.Font = New-Object System.Drawing.Font('Segoe UI', 9)
$lblClip.ForeColor = [System.Drawing.ColorTranslator]::FromHtml('#B45309')
$lblClip.Location = New-Object System.Drawing.Point(16, 182)
$lblClip.Size = New-Object System.Drawing.Size(430, 20)
$form.Controls.Add($lblClip)

$btnStart = New-Object System.Windows.Forms.Button
$btnStart.Text = 'Start noise'
$btnStart.Font = $fontBold
$btnStart.BackColor = [System.Drawing.ColorTranslator]::FromHtml('#15803D')
$btnStart.ForeColor = [System.Drawing.Color]::White
$btnStart.FlatStyle = 'Flat'
$btnStart.Location = New-Object System.Drawing.Point(16, 212)
$btnStart.Size = New-Object System.Drawing.Size(208, 44)
$form.Controls.Add($btnStart)

$btnStop = New-Object System.Windows.Forms.Button
$btnStop.Text = 'Stop noise'
$btnStop.Font = $fontBold
$btnStop.BackColor = [System.Drawing.ColorTranslator]::FromHtml('#B91C1C')
$btnStop.ForeColor = [System.Drawing.Color]::White
$btnStop.FlatStyle = 'Flat'
$btnStop.Location = New-Object System.Drawing.Point(236, 212)
$btnStop.Size = New-Object System.Drawing.Size(208, 44)
$form.Controls.Add($btnStop)

$lblStatus = New-Object System.Windows.Forms.Label
$lblStatus.Location = New-Object System.Drawing.Point(16, 272)
$lblStatus.Size = New-Object System.Drawing.Size(430, 40)
$form.Controls.Add($lblStatus)

$tips = New-Object System.Windows.Forms.ToolTip
$tips.SetToolTip($cbDevice, "Pick an unused Voicemeeter input (e.g. VM IN 3),`nthen route that strip to the buses VARA listens on (B1/B2) with A1 off.")
$tips.SetToolTip($tbLevel, "RMS level of the noise. -50 dBFS is a good start:`nenough to give VARA a noise floor, far below the modem signals.`nRaise it toward 0 dBFS to find where a link stops working.")
$tips.SetToolTip($nudLevel, "Type a level or use the arrows / mouse wheel (0.5 dB steps).`nChanges apply live and are logged to NoiseGenerator.log.csv.")

function Set-Status([string]$text, [string]$color) {
    $lblStatus.Text = $text
    $lblStatus.ForeColor = [System.Drawing.ColorTranslator]::FromHtml($color)
}

function Update-Buttons {
    $running = $gen.IsRunning
    $btnStart.Enabled = -not $running -and $cbDevice.SelectedIndex -ge 0
    $btnStop.Enabled = $running
    $cbDevice.Enabled = -not $running
    $btnRefresh.Enabled = -not $running
    $btnStart.BackColor = if ($btnStart.Enabled) { [System.Drawing.ColorTranslator]::FromHtml('#15803D') } else { [System.Drawing.Color]::Gainsboro }
    $btnStop.BackColor  = if ($btnStop.Enabled)  { [System.Drawing.ColorTranslator]::FromHtml('#B91C1C') } else { [System.Drawing.Color]::Gainsboro }
}

function Update-ClipLabel([double]$fraction = -1) {
    $lvl = [double]$nudLevel.Value
    if ($fraction -gt 0) {
        $lblClip.Text = 'Clipping {0:0.00}% of samples: noise is no longer pure Gaussian.' -f (100 * $fraction)
    } elseif ($lvl -gt $ClipWarnDb) {
        $lblClip.Text = "Above $ClipWarnDb dBFS the noise peaks will start to clip."
    } else {
        $lblClip.Text = ''
    }
}

function Load-Devices {
    $previous = if ($cbDevice.SelectedItem) { [string]$cbDevice.SelectedItem } else { $settings.Device }
    $cbDevice.Items.Clear()
    foreach ($n in [AwgnNoiseGenerator]::ListDevices()) { [void]$cbDevice.Items.Add($n) }
    $idx = if ($previous) { $cbDevice.Items.IndexOf($previous) } else { -1 }
    if ($idx -lt 0) {
        # Default to the first spare Voicemeeter input, if any.
        for ($i = 0; $i -lt $cbDevice.Items.Count; $i++) {
            if ($cbDevice.Items[$i] -match '^VM IN [3-5]') { $idx = $i; break }
        }
    }
    if ($idx -lt 0 -and $cbDevice.Items.Count -gt 0) { $idx = 0 }
    $cbDevice.SelectedIndex = $idx
    Set-Status ("{0} output devices found." -f $cbDevice.Items.Count) '#374151'
    Update-Buttons
}

# Slider (1 dB) and number box (0.5 dB) stay in sync; the number box is the master value.
$script:syncing = $false
$tbLevel.Add_ValueChanged({
    if ($script:syncing) { return }
    $script:syncing = $true
    $nudLevel.Value = [decimal]$tbLevel.Value
    $script:syncing = $false
})

# Log a level change only once it has settled, so a slider drag is one log line.
$logTimer = New-Object System.Windows.Forms.Timer
$logTimer.Interval = 750
$logTimer.Add_Tick({
    $logTimer.Stop()
    if ($gen.IsRunning) { Write-NoiseLog 'level' }
})

$nudLevel.Add_ValueChanged({
    $gen.LevelDbfs = [double]$nudLevel.Value     # applies live while running
    if (-not $script:syncing) {
        $script:syncing = $true
        $tbLevel.Value = [int][Math]::Round([double]$nudLevel.Value)
        $script:syncing = $false
    }
    Update-ClipLabel
    $logTimer.Stop(); $logTimer.Start()
})

# Live clipping readout while running.
$clipTimer = New-Object System.Windows.Forms.Timer
$clipTimer.Interval = 500
$clipTimer.Add_Tick({ if ($gen.IsRunning) { Update-ClipLabel $gen.TakeClipFraction() } })
$clipTimer.Start()
$btnRefresh.Add_Click({ Load-Devices })
$cbDevice.Add_SelectedIndexChanged({ Update-Buttons })

$btnStart.Add_Click({
    try {
        $gen.LevelDbfs = [double]$nudLevel.Value
        $gen.Start($cbDevice.SelectedIndex)
        Set-Status ("Noise ON  ->  {0}" -f $cbDevice.SelectedItem) '#15803D'
        Save-Settings
        Write-NoiseLog 'start'
    } catch {
        $err = if ($_.Exception.InnerException) { $_.Exception.InnerException.Message } else { $_.Exception.Message }
        Set-Status ("Could not start: {0}" -f $err) '#B91C1C'
    }
    Update-Buttons
})

$btnStop.Add_Click({
    $gen.Stop()
    Write-NoiseLog 'stop'
    Set-Status 'Noise stopped.' '#374151'
    Update-ClipLabel
    Update-Buttons
})

$form.Add_FormClosing({
    $clipTimer.Stop(); $logTimer.Stop()
    if ($gen.IsRunning) { $gen.Stop(); Write-NoiseLog 'stop' }
    Save-Settings
})

Update-ClipLabel
Load-Devices
[void]$form.ShowDialog()
