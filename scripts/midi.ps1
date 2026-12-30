# Shared by other scripts: a small [Midi] class for the Windows MIDI ports.
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Midi {
  delegate void Callback(IntPtr h, uint msg, IntPtr inst, IntPtr p1, IntPtr p2);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct InCaps { public ushort mid, pid; public uint ver; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name; public uint support; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct OutCaps { public ushort mid, pid; public uint ver; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string name; public ushort tech, voices, notes, mask; public uint support; }
  [DllImport("winmm.dll")] static extern uint midiInGetNumDevs();
  [DllImport("winmm.dll")] static extern uint midiOutGetNumDevs();
  [DllImport("winmm.dll", CharSet = CharSet.Unicode)] static extern uint midiInGetDevCapsW(IntPtr id, out InCaps c, uint size);
  [DllImport("winmm.dll", CharSet = CharSet.Unicode)] static extern uint midiOutGetDevCapsW(IntPtr id, out OutCaps c, uint size);
  [DllImport("winmm.dll")] static extern uint midiInOpen(out IntPtr h, uint id, Callback cb, IntPtr inst, uint flags);
  [DllImport("winmm.dll")] static extern uint midiInStart(IntPtr h);
  [DllImport("winmm.dll")] static extern uint midiInStop(IntPtr h);
  [DllImport("winmm.dll")] static extern uint midiInClose(IntPtr h);
  [DllImport("winmm.dll")] static extern uint midiOutOpen(out IntPtr h, uint id, IntPtr cb, IntPtr inst, uint flags);
  [DllImport("winmm.dll")] static extern uint midiOutShortMsg(IntPtr h, uint msg);
  [DllImport("winmm.dll")] static extern uint midiOutClose(IntPtr h);
  static IntPtr hin, hout; static Callback keep; static List<string> log = new List<string>();
  public static int Received;
  static void OnMessage(IntPtr h, uint msg, IntPtr inst, IntPtr p1, IntPtr p2) {
    if (msg != 0x3C3) return; long m = p1.ToInt64();
    lock (log) { Received++; log.Add(String.Format("{0:X2} {1} {2}", m & 0xFF, (m >> 8) & 0xFF, (m >> 16) & 0xFF)); } }
  public static void Open(string name) {
    uint i = 0, o = 0; InCaps ic; OutCaps oc;
    for (; i < midiInGetNumDevs(); i++) { midiInGetDevCapsW((IntPtr)i, out ic, (uint)Marshal.SizeOf(typeof(InCaps))); if (ic.name.Contains(name)) break; }
    for (; o < midiOutGetNumDevs(); o++) { midiOutGetDevCapsW((IntPtr)o, out oc, (uint)Marshal.SizeOf(typeof(OutCaps))); if (oc.name.Contains(name)) break; }
    keep = OnMessage;
    uint r = midiInOpen(out hin, i, keep, IntPtr.Zero, 0x30000); if (r != 0) throw new Exception("MIDI in: error " + r);
    midiInStart(hin);
    r = midiOutOpen(out hout, o, IntPtr.Zero, IntPtr.Zero, 0); if (r != 0) throw new Exception("MIDI out: error " + r); }
  public static void Send(uint msg) { midiOutShortMsg(hout, msg); }
  public static string Take() { lock (log) { string s = String.Join(", ", log.ToArray()); log.Clear(); return s; } }
  public static void Close() { midiInStop(hin); midiInClose(hin); midiOutClose(hout); }
}
'@
