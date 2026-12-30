# Usage: scripts\speaker_check.ps1 [-Seconds n] [-Volume n]
# Plays a tone from the PC through the instrument's speaker, in its PC mode, and checks that nothing breaks off.
param([int]$Seconds = 20, [int]$Volume = 20)
. "$PSScriptRoot\env.ps1"
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Tone {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Caps { public ushort mid, pid; public uint ver; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name; public uint formats; public ushort channels, reserved; public uint support; }
  [StructLayout(LayoutKind.Sequential, Pack = 1)] struct Format { public ushort tag, channels; public uint rate, bytes; public ushort align, bits, extra; }
  [StructLayout(LayoutKind.Sequential)] struct Header { public IntPtr data; public uint length, recorded; public IntPtr user; public uint flags, loops; public IntPtr next, reserved; }
  [DllImport("winmm.dll")] static extern uint waveOutGetNumDevs();
  [DllImport("winmm.dll", CharSet = CharSet.Unicode)] static extern uint waveOutGetDevCapsW(IntPtr id, out Caps c, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutOpen(out IntPtr h, uint id, ref Format f, IntPtr callback, IntPtr inst, uint flags);
  [DllImport("winmm.dll")] static extern uint waveOutPrepareHeader(IntPtr h, IntPtr header, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutWrite(IntPtr h, IntPtr header, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutUnprepareHeader(IntPtr h, IntPtr header, uint size);
  [DllImport("winmm.dll")] static extern uint waveOutReset(IntPtr h);
  [DllImport("winmm.dll")] static extern uint waveOutClose(IntPtr h);
  static IntPtr h, header; static GCHandle pinned;
  public static string Find(string name) {
    for (uint i = 0; i < waveOutGetNumDevs(); i++) { Caps c; waveOutGetDevCapsW((IntPtr)i, out c, (uint)Marshal.SizeOf(typeof(Caps))); if (c.name.Contains(name)) return i + " " + c.name; }
    return null; }
  public static void Start(uint id, double hz, int seconds) {
    short[] samples = new short[seconds * 48000 * 2];
    for (int i = 0; i < samples.Length / 2; i++) samples[2 * i] = samples[2 * i + 1] = (short)(16000 * Math.Sin(2 * Math.PI * hz * i / 48000));
    Format f = new Format { tag = 1, channels = 2, rate = 48000, bytes = 192000, align = 4, bits = 16 };
    uint r = waveOutOpen(out h, id, ref f, IntPtr.Zero, IntPtr.Zero, 0); if (r != 0) throw new Exception("speaker: error " + r);
    pinned = GCHandle.Alloc(samples, GCHandleType.Pinned);
    Header w = new Header { data = pinned.AddrOfPinnedObject(), length = (uint)samples.Length * 2 };
    header = Marshal.AllocHGlobal(Marshal.SizeOf(w)); Marshal.StructureToPtr(w, header, false);
    waveOutPrepareHeader(h, header, (uint)Marshal.SizeOf(w));
    r = waveOutWrite(h, header, (uint)Marshal.SizeOf(w)); if (r != 0) throw new Exception("speaker: error " + r); }
  public static void Stop() {
    if (h == IntPtr.Zero) return;
    waveOutReset(h); waveOutUnprepareHeader(h, header, (uint)Marshal.SizeOf(typeof(Header))); waveOutClose(h);
    Marshal.FreeHGlobal(header); pinned.Free(); h = IntPtr.Zero; }
}
'@
$script:failed = 0
function Assert($Name, $Ok, $Got) { if ($Ok) { "ok    $Name" } else { $script:failed++; "FAIL  $Name`n      got $Got" } }
$s = New-Object System.IO.Ports.SerialPort (Get-PianoPort), 115200
$s.DtrEnable = $true; $s.Open()
function Send-Console([string]$Text, [int]$Ms = 100) { $s.Write("$Text`n"); Start-Sleep -Milliseconds $Ms; $s.ReadExisting() }
function Get-Status {
    $clock = [Diagnostics.Stopwatch]::GetTimestamp() / [Diagnostics.Stopwatch]::Frequency
    $t = Send-Console 'i'
    if ($t -notmatch '(?s)sound=(\w+).*missed=(\d+).*peak=(\d+) vol=(\d+) spare=(\d+)us.*pc speaker=(\w+) packets=(\d+) missing=(\d+) delay=(\d+)us gaps=(\d+) clock=([+-]\d+)ppm') { throw "No PC mode in this firmware? $t" }
    [pscustomobject]@{ At = $clock; Sound = $Matches[1]; Missed = [int]$Matches[2]; Peak = [int]$Matches[3]; Volume = [int]$Matches[4]; Spare = [int]$Matches[5]
        Speaker = $Matches[6]; Packets = [int64]$Matches[7]; Missing = [int]$Matches[8]; Delay = [int]$Matches[9]; Gaps = [int]$Matches[10]; Clock = [int]$Matches[11]; Text = $t }
}
function Select-Sound([string]$Name) { for ($i = 0; $i -lt 5 -and (Get-Status).Sound -ne $Name; $i++) { Send-Console 's' 300 | Out-Null } }
$before = Get-Status
try {
    $speaker = [Tone]::Find('MT-68')
    if (-not $speaker) { throw 'Windows shows no MT-68 speaker.' }
    "found $speaker"
    Select-Sound 'pc'; Send-Console "v$Volume" 1500 | Out-Null
    [Tone]::Start([int]($speaker -split ' ')[0], 440, $Seconds + 5)
    Start-Sleep -Seconds 2; Send-Console 'r' | Out-Null
    $first = Get-Status; Start-Sleep -Seconds $Seconds; $last = Get-Status
    $rate = ($last.Packets - $first.Packets) / ($last.At - $first.At)
    Assert 'the speaker plays' ($last.Speaker -eq 'playing') $last.Text
    Assert 'its sound comes through' ($last.Peak -gt 50) $last.Peak
    Assert "a packet every millisecond: $($rate.ToString('0.0')) a second" ([Math]::Abs($rate - 1000) -lt 10) $rate
    Assert 'and none is missing' ($last.Missing -eq 0) "$($last.Missing) ms"
    Assert 'no gaps, and no block too late' ($last.Gaps -eq $first.Gaps -and $last.Missed -eq $first.Missed) $last.Text
    "delay on the board $($last.Delay) us, clocks differ by $($last.Clock) millionths, $($last.Spare) us to spare"
} finally {
    [Tone]::Stop()
    Select-Sound $before.Sound; Send-Console "v$($before.Volume)" | Out-Null; $s.Close()
}
if ($script:failed) { throw "$script:failed speaker checks failed" }
