# Answers run.mjs about the test app's real windows, one line per question on
# standard input:
#   list                 every window of the process and TUNR's windows inside them
#   place X Y W H        moves and sizes the main window
#   front                the program whose window has the focus, and seconds since the last
#                        key or mouse input (someone at the computer, or the app itself?)
#   max | restore        maximizes or restores the main window
param([int]$ProcessId)
Add-Type @"
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class Win {
  struct R { public int l, t, r, b; }
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, Each f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int how);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  struct Input { public uint size, time; }
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref Input i);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  static IntPtr main;
  static string Row(IntPtr h) {
    R r; GetWindowRect(h, out r);
    var c = new StringBuilder(99); GetClassName(h, c, 99); var t = new StringBuilder(99); GetWindowText(h, t, 99);
    return c + "~" + t + "~" + r.l + "~" + r.t + "~" + (r.r - r.l) + "~" + (r.b - r.t) + "~" + (IsWindowVisible(h) ? 1 : 0) + "~" + (IsIconic(h) ? 1 : 0) + "~" + h.ToInt64();
  }
  public static string List(uint id) {
    SetProcessDPIAware(); var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p != id) return true;
      var row = Row(h); o.Add(row); if (row.Split((char)126)[1] == "TUNR") main = h; EnumChildWindows(h, (c, m) => { var s = Row(c); if (s.StartsWith("Tunr")) o.Add(s); return true; }, IntPtr.Zero); return true; }, IntPtr.Zero);
    return string.Join("\n", o);
  }
  public static string Front() {
    uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); var i = new Input(); i.size = 8; GetLastInputInfo(ref i);
    string name; try { name = System.Diagnostics.Process.GetProcessById((int)p).ProcessName; } catch { name = "none"; }
    return name + ", last input " + ((uint)Environment.TickCount - i.time) / 1000 + " s ago";
  }
  public static void Place(int x, int y, int w, int h) { SetWindowPos(main, IntPtr.Zero, x, y, w, h, 0x0014); }
  public static void Show(int how) { ShowWindow(main, how); }
}
"@
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $a = $line.Split(' ')
  # Also finds the main window, which the others act on.
  $windows = [Win]::List($ProcessId)
  switch ($a[0]) {
    'list' { [Console]::Out.WriteLine($windows) }
    'front' { [Console]::Out.WriteLine([Win]::Front()) }
    'place' { [Win]::Place($a[1], $a[2], $a[3], $a[4]) }
    'max' { [Win]::Show(3) }
    'restore' { [Win]::Show(9) }
  }
  [Console]::Out.WriteLine('END')
}
