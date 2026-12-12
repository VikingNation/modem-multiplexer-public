<#
.SYNOPSIS
    Records a Voicemeeter bus (or reads a WAV file) and measures a modem's signal level,
    the noise level and the true SNR in 2.5 kHz, in 500 Hz and in the modem's occupied bandwidth.

.DESCRIPTION
    The fader values in the Mercury SNR sweep are relative (dB below the modem's normal output),
    so on their own they do not give an SNR. This script measures, once, what actually arrives at
    a modem's input. It then converts any fader setting into a real SNR.

    How it works:
      1. Records the chosen input device (for example "VM OUT B2") at 48 kHz, 16-bit, and saves a WAV file.
      2. Splits the audio into 85 ms frames. Finds the 200 Hz slices of 200 to 4000 Hz whose power rises
         and falls with the transmissions, and measures each frame's power in those slices.
         Frames clearly above the quiet floor are "transmitting"; frames at the floor are "quiet".
         This finds transmissions even when the signal is weaker than the wideband noise.
      3. Averages the power spectrum of each group.
         Signal spectrum = transmitting minus quiet. Noise spectrum = quiet.
      4. Finds the modem's occupied band (99% of the signal power), then reports:
           - Signal level (dBFS RMS)
           - Noise level over the whole band (should match the noise generator setting)
           - Noise in 2.5 kHz (300 to 2800 Hz), in 500 Hz centred on the signal, and in the occupied band
           - SNR for each of those bandwidths
      5. Prints the SNR for each fader setting, assuming the noise stays fixed:
           SNR(fader) = measured SNR + (fader - FaderDb)

    dBFS here means RMS relative to a 16-bit sample value of 32767, the same reference the noise generator uses.

    Bench routing (from the Mercury INI files):
      VM OUT B2 = N1CALL's input  = N0CALL's signal (strip VM IN 2) + noise
      VM OUT B1 = N0CALL's input  = N1CALL's signal (strip VM IN 1) + noise

    Procedure:
      - Leave the noise generator ON at its test level (-30 dBFS), so the real noise at the bus is measured.
      - Set the transmitting station's fader to a strong level, for example 0 dB, and pass it as -FaderDb.
      - Start this script, then connect and send a few messages so there are several transmissions
        within the recording.
      - Repeat on the other bus for the other direction.

    Recording only reads from the device. It changes no Voicemeeter, modem or Windows settings.

.PARAMETER List
    List the recording devices and exit.

.PARAMETER Device
    Recording device: an index from -List, or part of its name. Default 'VM OUT B2'.

.PARAMETER Seconds
    How long to record. Default 90. Include several transmissions and some quiet gaps.

.PARAMETER Channel
    Left, Right or Mix. Default Right (Mercury's INI has capture_channel = right).

.PARAMETER WavPath
    Where to save the recording. Default: .\recordings\bus_<device>_<timestamp>.wav next to this script.

.PARAMETER AnalyzeWav
    Analyse an existing 16-bit PCM WAV file instead of recording.

.PARAMETER FaderDb
    Fader setting (dB) on the transmitting strip during the measurement. Default 0.

.PARAMETER NoiseDbfs
    Noise generator level. Used only when the recording has no noise (generator off).
    The script then works out the in-band noise from it.

.PARAMETER ThresholdDb
    How far above the quiet floor a frame must be to count as transmitting. Default 6 dB.

.PARAMETER FaderTable
    Fader settings to convert to SNR. Default: the settings from the 2026-11-17 sweep.

.EXAMPLE
    .\Measure-BusLevel.ps1 -List
    .\Measure-BusLevel.ps1 -Device 'VM OUT B2' -Seconds 90 -FaderDb 0
    .\Measure-BusLevel.ps1 -AnalyzeWav .\recordings\bus_VM_OUT_B2_20261117-231500.wav -FaderDb 0
#>
[CmdletBinding()]
param(
    [switch]$List,
    [string]$Device = 'VM OUT B2',
    [ValidateRange(5, 3600)][double]$Seconds = 90,
    [ValidateSet('Left', 'Right', 'Mix')][string]$Channel = 'Right',
    [string]$WavPath,
    [string]$AnalyzeWav,
    [double]$FaderDb = 0,
    [double]$NoiseDbfs = [double]::NaN,
    [ValidateRange(1, 40)][double]$ThresholdDb = 6,
    [double[]]$FaderTable = @(0, -3.1, -15.1, -18.2, -21.2, -24.4, -30.6, -36.4, -37.9, -39.5, -42.6)
)

$ErrorActionPreference = 'Stop'

if (-not ('BusMeter' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

public static class BusMeterWinMM {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct WAVEINCAPS {
        public ushort wMid; public ushort wPid; public uint vDriverVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string szPname;
        public uint dwFormats; public ushort wChannels; public ushort wReserved1;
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
    [DllImport("winmm.dll")] public static extern uint waveInGetNumDevs();
    [DllImport("winmm.dll", CharSet = CharSet.Unicode)]
    public static extern uint waveInGetDevCaps(UIntPtr id, ref WAVEINCAPS caps, uint size);
    [DllImport("winmm.dll")]
    public static extern uint waveInOpen(out IntPtr h, UIntPtr id, ref WAVEFORMATEX fmt, IntPtr cb, IntPtr inst, uint flags);
    [DllImport("winmm.dll")] public static extern uint waveInPrepareHeader(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveInUnprepareHeader(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveInAddBuffer(IntPtr h, IntPtr hdr, uint size);
    [DllImport("winmm.dll")] public static extern uint waveInStart(IntPtr h);
    [DllImport("winmm.dll")] public static extern uint waveInStop(IntPtr h);
    [DllImport("winmm.dll")] public static extern uint waveInReset(IntPtr h);
    [DllImport("winmm.dll")] public static extern uint waveInClose(IntPtr h);
}

public class BusResult {
    public int SampleRate; public double Seconds; public int Frames; public int ActiveFrames; public int QuietFrames;
    public double FrameSeconds; public double FloorBandDb;
    public double OccLoHz; public double OccHiHz; public double CenterHz;
    public double SignalDbfs; public double PeakDbfs; public long ClippedSamples;
    public bool NoiseMeasured;
    public double NoiseTotalDbfs; public double Noise2500Dbfs; public double Noise500Dbfs; public double NoiseOccDbfs;
    public double Snr2500; public double Snr500; public double SnrOcc;
}

public static class BusMeter {
    const uint CALLBACK_EVENT = 0x50000, WHDR_DONE = 1;
    const int N = 4096;

    public static string[] ListInputs() {
        uint n = BusMeterWinMM.waveInGetNumDevs();
        string[] names = new string[n];
        for (uint i = 0; i < n; i++) {
            BusMeterWinMM.WAVEINCAPS c = new BusMeterWinMM.WAVEINCAPS();
            uint r = BusMeterWinMM.waveInGetDevCaps(new UIntPtr(i), ref c, (uint)Marshal.SizeOf(c));
            names[i] = r == 0 ? c.szPname : ("(device " + i + ")");
        }
        return names;
    }

    // Records interleaved 16-bit PCM from a waveIn device.
    public static short[] Record(int dev, int rate, int channels, double seconds) {
        BusMeterWinMM.WAVEFORMATEX fmt = new BusMeterWinMM.WAVEFORMATEX();
        fmt.wFormatTag = 1; fmt.nChannels = (ushort)channels; fmt.nSamplesPerSec = (uint)rate;
        fmt.wBitsPerSample = 16; fmt.nBlockAlign = (ushort)(channels * 2);
        fmt.nAvgBytesPerSec = (uint)(rate * fmt.nBlockAlign); fmt.cbSize = 0;

        AutoResetEvent evt = new AutoResetEvent(false);
        IntPtr h;
        uint r = BusMeterWinMM.waveInOpen(out h, new UIntPtr((uint)dev), ref fmt,
                                          evt.SafeWaitHandle.DangerousGetHandle(), IntPtr.Zero, CALLBACK_EVENT);
        if (r != 0) { evt.Dispose(); throw new Exception("waveInOpen failed, MMRESULT " + r); }

        int hdrSize = Marshal.SizeOf(typeof(BusMeterWinMM.WAVEHDR));
        int flagsOff = (int)Marshal.OffsetOf(typeof(BusMeterWinMM.WAVEHDR), "dwFlags");
        int recOff = (int)Marshal.OffsetOf(typeof(BusMeterWinMM.WAVEHDR), "dwBytesRecorded");
        int count = 8;
        int bufSamples = rate / 10 * channels;          // 100 ms per buffer
        int bytes = bufSamples * 2;
        IntPtr[] hdrs = new IntPtr[count], data = new IntPtr[count];
        long target = (long)Math.Round(seconds * rate) * channels;
        List<short> all = new List<short>((int)Math.Min(target, 200000000L));
        short[] tmp = new short[bufSamples];
        try {
            for (int i = 0; i < count; i++) {
                data[i] = Marshal.AllocHGlobal(bytes);
                hdrs[i] = Marshal.AllocHGlobal(hdrSize);
                BusMeterWinMM.WAVEHDR hd = new BusMeterWinMM.WAVEHDR();
                hd.lpData = data[i]; hd.dwBufferLength = (uint)bytes;
                Marshal.StructureToPtr(hd, hdrs[i], false);
                BusMeterWinMM.waveInPrepareHeader(h, hdrs[i], (uint)hdrSize);
                BusMeterWinMM.waveInAddBuffer(h, hdrs[i], (uint)hdrSize);
            }
            BusMeterWinMM.waveInStart(h);
            int next = 0;
            DateTime lastData = DateTime.UtcNow;
            while (all.Count < target) {
                evt.WaitOne(200);
                bool got = false;
                while (true) {
                    uint flags = (uint)Marshal.ReadInt32(hdrs[next], flagsOff);
                    if ((flags & WHDR_DONE) == 0) break;
                    int n = Marshal.ReadInt32(hdrs[next], recOff) / 2;
                    Marshal.Copy(data[next], tmp, 0, n);
                    for (int j = 0; j < n; j++) all.Add(tmp[j]);
                    Marshal.WriteInt32(hdrs[next], flagsOff, (int)(flags & ~WHDR_DONE));
                    BusMeterWinMM.waveInAddBuffer(h, hdrs[next], (uint)hdrSize);
                    next = (next + 1) % count;
                    got = true;
                }
                if (got) lastData = DateTime.UtcNow;
                else if ((DateTime.UtcNow - lastData).TotalSeconds > 5)
                    throw new Exception("No audio received from the device for 5 s.");
            }
        } finally {
            BusMeterWinMM.waveInStop(h);
            BusMeterWinMM.waveInReset(h);
            for (int i = 0; i < count; i++) {
                if (hdrs[i] != IntPtr.Zero) {
                    BusMeterWinMM.waveInUnprepareHeader(h, hdrs[i], (uint)hdrSize);
                    Marshal.FreeHGlobal(hdrs[i]);
                }
                if (data[i] != IntPtr.Zero) Marshal.FreeHGlobal(data[i]);
            }
            BusMeterWinMM.waveInClose(h);
            evt.Dispose();
        }
        if (all.Count > target) all.RemoveRange((int)target, all.Count - (int)target);
        return all.ToArray();
    }

    public static void WriteWav(string path, short[] s, int rate, int ch) {
        using (BinaryWriter w = new BinaryWriter(File.Create(path))) {
            int dataBytes = s.Length * 2;
            w.Write(new char[] { 'R', 'I', 'F', 'F' }); w.Write(36 + dataBytes);
            w.Write(new char[] { 'W', 'A', 'V', 'E' }); w.Write(new char[] { 'f', 'm', 't', ' ' });
            w.Write(16); w.Write((short)1); w.Write((short)ch); w.Write(rate);
            w.Write(rate * ch * 2); w.Write((short)(ch * 2)); w.Write((short)16);
            w.Write(new char[] { 'd', 'a', 't', 'a' }); w.Write(dataBytes);
            byte[] b = new byte[dataBytes];
            Buffer.BlockCopy(s, 0, b, 0, dataBytes);
            w.Write(b);
        }
    }

    public static short[] ReadWav(string path, out int rate, out int ch) {
        rate = 0; ch = 0;
        using (BinaryReader r = new BinaryReader(File.OpenRead(path))) {
            if (new string(r.ReadChars(4)) != "RIFF") throw new Exception("Not a RIFF file.");
            r.ReadInt32();
            if (new string(r.ReadChars(4)) != "WAVE") throw new Exception("Not a WAVE file.");
            short fmtTag = 0, bits = 0;
            while (r.BaseStream.Position + 8 <= r.BaseStream.Length) {
                string id = new string(r.ReadChars(4));
                int len = r.ReadInt32();
                if (id == "fmt ") {
                    fmtTag = r.ReadInt16(); ch = r.ReadInt16(); rate = r.ReadInt32();
                    r.ReadInt32(); r.ReadInt16(); bits = r.ReadInt16();
                    if (len > 16) r.ReadBytes(len - 16);
                } else if (id == "data") {
                    if (fmtTag != 1 || bits != 16) throw new Exception("Only 16-bit PCM WAV files are supported.");
                    byte[] b = r.ReadBytes(len);
                    short[] s = new short[b.Length / 2];
                    Buffer.BlockCopy(b, 0, s, 0, s.Length * 2);
                    return s;
                } else {
                    r.ReadBytes(len + (len & 1));
                }
            }
        }
        throw new Exception("No data chunk found.");
    }

    static void Fft(double[] re, double[] im) {
        int n = re.Length;
        for (int i = 1, j = 0; i < n; i++) {
            int bit = n >> 1;
            for (; (j & bit) != 0; bit >>= 1) j ^= bit;
            j ^= bit;
            if (i < j) { double t = re[i]; re[i] = re[j]; re[j] = t; t = im[i]; im[i] = im[j]; im[j] = t; }
        }
        for (int len = 2; len <= n; len <<= 1) {
            double ang = -2 * Math.PI / len, wr = Math.Cos(ang), wi = Math.Sin(ang);
            int half = len / 2;
            for (int i = 0; i < n; i += len) {
                double cr = 1, ci = 0;
                for (int k = 0; k < half; k++) {
                    int a = i + k, b = a + half;
                    double xr = re[b] * cr - im[b] * ci, xi = re[b] * ci + im[b] * cr;
                    re[b] = re[a] - xr; im[b] = im[a] - xi;
                    re[a] += xr; im[a] += xi;
                    double t = cr * wr - ci * wi; ci = cr * wi + ci * wr; cr = t;
                }
            }
        }
    }

    // One-sided power per bin, scaled so that the sum over all bins equals the frame's mean square.
    static void FramePsd(double[] x, int start, double[] win, double winPow, double[] re, double[] im, double[] psd) {
        for (int n = 0; n < N; n++) { re[n] = x[start + n] * win[n]; im[n] = 0; }
        Fft(re, im);
        double scale = 1.0 / (N * winPow);
        psd[0] = (re[0] * re[0] + im[0] * im[0]) * scale;
        for (int k = 1; k < N / 2; k++) psd[k] = 2 * (re[k] * re[k] + im[k] * im[k]) * scale;
        psd[N / 2] = (re[N / 2] * re[N / 2] + im[N / 2] * im[N / 2]) * scale;
    }

    static double Db(double p) { return 10 * Math.Log10(Math.Max(p, 1e-30)); }

    static double BandSum(double[] psd, double df, double lo, double hi) {
        double s = 0;
        for (int k = 0; k < psd.Length; k++) { double f = k * df; if (f >= lo && f < hi) s += psd[k]; }
        return s;
    }

    // channel: 0 = left, 1 = right, -1 = mix of all channels.
    public static BusResult Analyze(short[] pcm, int rate, int channels, int channel, double thresholdDb, double noiseDbfs) {
        int frames = pcm.Length / channels;
        double[] x = new double[frames];
        long clipped = 0;
        for (int i = 0; i < frames; i++) {
            double v = 0;
            if (channel < 0 || channels == 1) {
                for (int c = 0; c < channels; c++) { short s = pcm[i * channels + c]; if (s >= 32767 || s <= -32768) clipped++; v += s; }
                v /= channels;
            } else {
                short s = pcm[i * channels + Math.Min(channel, channels - 1)];
                if (s >= 32767 || s <= -32768) clipped++;
                v = s;
            }
            x[i] = v / 32767.0;
        }

        int nf = frames / N;
        if (nf < 8) throw new Exception("Recording too short to analyse.");
        double df = (double)rate / N, nyq = rate / 2.0;
        double[] win = new double[N]; double winPow = 0;
        for (int n = 0; n < N; n++) { win[n] = 0.5 - 0.5 * Math.Cos(2 * Math.PI * n / (N - 1)); winPow += win[n] * win[n]; }
        double[] re = new double[N], im = new double[N], psd = new double[N / 2 + 1];

        // Pass 1: power of every frame in 200 Hz slices of 200-4000 Hz.
        // Slices where the power swings between frames (transmissions on and off) hold the signal;
        // detecting only in those keeps weak signals visible above wideband noise.
        double clsHi = Math.Min(4000, nyq);
        int nsb = (int)((clsHi - 200) / 200);
        double[,] sb = new double[nf, nsb];
        for (int f = 0; f < nf; f++) {
            FramePsd(x, f * N, win, winPow, re, im, psd);
            for (int b = 0; b < nsb; b++) sb[f, b] = BandSum(psd, df, 200 + 200 * b, 400 + 200 * b);
        }
        // Swing = 90th / 10th percentile of a slice's frame power. Noise alone swings a few dB, so compare
        // each slice with the typical (25th percentile) swing and keep slices at least 3 dB above it.
        bool[] useSb = new bool[nsb]; bool anySb = false;
        double[] col = new double[nf], swingDb = new double[nsb];
        for (int b = 0; b < nsb; b++) {
            for (int f = 0; f < nf; f++) col[f] = sb[f, b];
            Array.Sort(col);
            double p10 = col[(int)(0.1 * (nf - 1))], p90 = col[(int)(0.9 * (nf - 1))];
            swingDb[b] = Db(p90) - Db(p10);
        }
        double[] sw = (double[])swingDb.Clone(); Array.Sort(sw);
        double typicalSwing = sw[(int)(0.25 * (nsb - 1))];
        for (int b = 0; b < nsb; b++) if (swingDb[b] > typicalSwing + 3) { useSb[b] = true; anySb = true; }
        double[] bandDb = new double[nf];
        for (int f = 0; f < nf; f++) {
            double s = 0;
            for (int b = 0; b < nsb; b++) if (useSb[b] || !anySb) s += sb[f, b];
            bandDb[f] = Db(s);
        }
        double[] sorted = (double[])bandDb.Clone(); Array.Sort(sorted);
        double floorDb = sorted[(int)(0.2 * (nf - 1))];

        // Pass 2: average spectrum of transmitting and quiet frames.
        double[] pa = new double[N / 2 + 1], pq = new double[N / 2 + 1];
        int na = 0, nq = 0; double quietMs = 0, peak = 0;
        for (int f = 0; f < nf; f++) {
            bool active = bandDb[f] > floorDb + thresholdDb, quiet = bandDb[f] <= floorDb + 3;
            if (!active && !quiet) continue;
            FramePsd(x, f * N, win, winPow, re, im, psd);
            if (active) {
                na++; for (int k = 0; k < psd.Length; k++) pa[k] += psd[k];
                for (int n = 0; n < N; n++) { double a = Math.Abs(x[f * N + n]); if (a > peak) peak = a; }
            } else {
                nq++; for (int k = 0; k < psd.Length; k++) pq[k] += psd[k];
                for (int n = 0; n < N; n++) quietMs += x[f * N + n] * x[f * N + n];
            }
        }
        if (na < 3) throw new Exception("Found no transmissions (fewer than 3 frames above the quiet floor). Record while the modem is sending, or use a higher fader setting.");
        if (nq < 3) throw new Exception("Found no quiet gaps between transmissions. Record for longer.");
        for (int k = 0; k < pa.Length; k++) { pa[k] /= na; pq[k] /= nq; }
        quietMs /= (double)nq * N;

        // Signal spectrum = transmitting - quiet. Averaging leaves small random differences in noise-only bins,
        // so only bins clearly above that (3 sigma, after a 9-bin smooth) count towards the occupied band.
        // Occupied band = middle 99% of the significant signal power in 200-4000 Hz.
        double[] d = new double[pa.Length];
        for (int k = 0; k < d.Length; k++) d[k] = pa[k] - pq[k];
        double relSigma = Math.Sqrt(1.0 / na + 1.0 / nq) / 3.0;   // 9-bin average: sigma / sqrt(9)
        double[] ps = new double[pa.Length]; double tot = 0;
        for (int k = 0; k < ps.Length; k++) {
            double f = k * df;
            if (f < 200 || f >= clsHi) continue;
            double ds = 0, qs = 0; int m = 0;
            for (int j = Math.Max(0, k - 4); j <= Math.Min(d.Length - 1, k + 4); j++) { ds += d[j]; qs += pq[j]; m++; }
            ds /= m; qs /= m;
            if (ds > 3 * qs * relSigma) { ps[k] = Math.Max(0, d[k]); tot += ps[k]; }
        }
        if (tot <= 0) throw new Exception("Transmissions were found but no clear signal in the spectrum. Record longer or at a higher fader setting.");
        double acc = 0, lo = 200, hi = clsHi; bool loSet = false;
        for (int k = 0; k < ps.Length; k++) {
            acc += ps[k];
            if (!loSet && acc >= 0.005 * tot) { lo = k * df; loSet = true; }
            if (acc >= 0.995 * tot) { hi = (k + 1) * df; break; }
        }
        double center = (lo + hi) / 2;

        BusResult res = new BusResult();
        res.SampleRate = rate; res.Seconds = (double)frames / rate; res.Frames = nf;
        res.ActiveFrames = na; res.QuietFrames = nq; res.FrameSeconds = (double)N / rate; res.FloorBandDb = floorDb;
        res.OccLoHz = lo; res.OccHiHz = hi; res.CenterHz = center;
        res.SignalDbfs = Db(BandSum(d, df, lo, hi));    // unclipped, so noise-only differences average out
        res.PeakDbfs = 20 * Math.Log10(Math.Max(peak, 1e-15));
        res.ClippedSamples = clipped;

        res.NoiseMeasured = quietMs > 1e-10;    // above -100 dBFS
        if (res.NoiseMeasured) {
            res.NoiseTotalDbfs = Db(quietMs);
            res.Noise2500Dbfs = Db(BandSum(pq, df, 300, 2800));
            res.Noise500Dbfs = Db(BandSum(pq, df, center - 250, center + 250));
            res.NoiseOccDbfs = Db(BandSum(pq, df, lo, hi));
        } else if (!double.IsNaN(noiseDbfs)) {
            // White noise spread evenly over 0..Nyquist.
            res.NoiseTotalDbfs = noiseDbfs;
            res.Noise2500Dbfs = noiseDbfs + 10 * Math.Log10(2500 / nyq);
            res.Noise500Dbfs = noiseDbfs + 10 * Math.Log10(500 / nyq);
            res.NoiseOccDbfs = noiseDbfs + 10 * Math.Log10((hi - lo) / nyq);
        } else {
            res.NoiseTotalDbfs = res.Noise2500Dbfs = res.Noise500Dbfs = res.NoiseOccDbfs = double.NaN;
        }
        res.Snr2500 = res.SignalDbfs - res.Noise2500Dbfs;
        res.Snr500 = res.SignalDbfs - res.Noise500Dbfs;
        res.SnrOcc = res.SignalDbfs - res.NoiseOccDbfs;
        return res;
    }
}
'@
}

$inputs = [BusMeter]::ListInputs()
if ($List) {
    for ($i = 0; $i -lt $inputs.Count; $i++) { '{0,2}: {1}' -f $i, $inputs[$i] }
    return
}

$chanIndex = @{ Left = 0; Right = 1; Mix = -1 }[$Channel]

if ($AnalyzeWav) {
    $src = (Resolve-Path -LiteralPath $AnalyzeWav).Path
    $rate = 0; $ch = 0
    $pcm = [BusMeter]::ReadWav($src, [ref]$rate, [ref]$ch)
    $label = Split-Path -Leaf $src
} else {
    if ($Device -match '^\d+$') {
        $devIndex = [int]$Device
        if ($devIndex -ge $inputs.Count) { throw "No recording device with index $devIndex. Use -List." }
    } else {
        $devIndex = -1
        for ($i = 0; $i -lt $inputs.Count; $i++) { if ($inputs[$i] -like "*$Device*") { $devIndex = $i; break } }
        if ($devIndex -lt 0) { throw "No recording device matching '$Device'. Use -List to see the devices." }
    }
    $rate = 48000; $ch = 2
    $label = $inputs[$devIndex]
    Write-Host ("Recording {0:0} s from [{1}] {2} ..." -f $Seconds, $devIndex, $label) -ForegroundColor Cyan
    Write-Host "Make sure the modem transmits several times during the recording (connect and send a few messages)."
    $pcm = [BusMeter]::Record($devIndex, $rate, $ch, $Seconds)

    if (-not $WavPath) {
        $scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
        $dir = Join-Path $scriptDir 'recordings'
        if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
        $safe = ($label -replace '\(.*$', '').Trim() -replace '[^A-Za-z0-9]+', '_'
        $WavPath = Join-Path $dir ("bus_{0}_{1}.wav" -f $safe, (Get-Date -Format 'yyyyMMdd-HHmmss'))
    }
    [BusMeter]::WriteWav($WavPath, $pcm, $rate, $ch)
    Write-Host "Saved: $WavPath"
}

$r = [BusMeter]::Analyze($pcm, $rate, $ch, $chanIndex, $ThresholdDb, $NoiseDbfs)

function F([double]$v, [string]$fmt = '{0,7:0.0}') { if ([double]::IsNaN($v)) { '    n/a' } else { $fmt -f $v } }

''
"Source            : $label  (channel: $Channel, $($r.SampleRate) Hz, $([Math]::Round($r.Seconds,1)) s)"
"Frames            : {0} total, {1} transmitting, {2} quiet ({3:0} ms each)" -f $r.Frames, $r.ActiveFrames, $r.QuietFrames, (1000 * $r.FrameSeconds)
"Occupied band     : {0:0} to {1:0} Hz (width {2:0} Hz, centre {3:0} Hz)" -f $r.OccLoHz, $r.OccHiHz, ($r.OccHiHz - $r.OccLoHz), $r.CenterHz
''
"Signal level      : $(F $r.SignalDbfs) dBFS RMS   (peak $(F $r.PeakDbfs) dBFS, at fader $FaderDb dB)"
if ($r.NoiseMeasured) { $src2 = 'measured in the quiet gaps' } elseif (-not [double]::IsNaN($NoiseDbfs)) { $src2 = "worked out from -NoiseDbfs $NoiseDbfs" } else { $src2 = 'no noise in the recording; pass -NoiseDbfs' }
"Noise, whole band : $(F $r.NoiseTotalDbfs) dBFS   ($src2)"
"Noise in 2.5 kHz  : $(F $r.Noise2500Dbfs) dBFS   (300 to 2800 Hz)"
"Noise in 500 Hz   : $(F $r.Noise500Dbfs) dBFS   (centred on the signal)"
"Noise in occupied : $(F $r.NoiseOccDbfs) dBFS"
''
"SNR in 2.5 kHz    : $(F $r.Snr2500) dB"
"SNR in 500 Hz     : $(F $r.Snr500) dB"
"SNR in occupied   : $(F $r.SnrOcc) dB"
if ($r.ClippedSamples -gt 0) { Write-Warning "$($r.ClippedSamples) samples are at full scale (clipped). Lower the levels and measure again." }

if (-not [double]::IsNaN($r.Snr2500)) {
    ''
    "SNR at each fader setting (noise unchanged; measured at fader $FaderDb dB):"
    '  Fader dB   SNR 2.5k   SNR 500   SNR occ'
    foreach ($fd in $FaderTable) {
        $d = $fd - $FaderDb
        '  {0,8:0.0}   {1,8:0.0}   {2,7:0.0}   {3,7:0.0}' -f $fd, ($r.Snr2500 + $d), ($r.Snr500 + $d), ($r.SnrOcc + $d)
    }
}
