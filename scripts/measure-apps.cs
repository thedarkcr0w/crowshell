// What scripts/measure-apps.ps1 uses: starts an app hidden (CROWSHELL_TEST_MONITOR=hidden), posts
// it what a user would do, and reads what it costs. Compiled by Add-Type (C# 5).
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace CrowMeasure
{
    public class Cost
    {
        public double Private, PrivateWs, WorkingSet, Shared, CpuMs;
        public int Threads, Handles, Gdi, User, Dlls;
    }

    public class Run : IDisposable
    {
        [StructLayout(LayoutKind.Sequential)]
        struct Counters // PROCESS_MEMORY_COUNTERS_EX2
        {
            public uint cb, PageFaultCount;
            public UIntPtr PeakWorkingSetSize, WorkingSetSize, QuotaPeakPagedPoolUsage, QuotaPagedPoolUsage,
                QuotaPeakNonPagedPoolUsage, QuotaNonPagedPoolUsage, PagefileUsage, PeakPagefileUsage,
                PrivateUsage, PrivateWorkingSetSize;
            public ulong SharedCommitUsage;
        }
        delegate bool EnumProc(IntPtr h, IntPtr l);
        struct RECT { public int l, t, r, b; }
        struct POINT { public int x, y; }

        [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern uint RegisterWindowMessage(string s);
        [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
        [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
        [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
        [DllImport("user32.dll")] static extern uint GetGuiResources(IntPtr p, uint what);
        [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] static extern IntPtr SetWindowLongPtr(IntPtr h, int i, IntPtr v);
        [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
        [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool on);
        [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] s);
        [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] s);
        [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint ms, out IntPtr r);
        [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
        [DllImport("kernel32.dll")] static extern bool QueryProcessCycleTime(IntPtr p, out ulong cycles);
        [DllImport("psapi.dll")] static extern bool GetProcessMemoryInfo(IntPtr p, ref Counters c, uint cb);
        [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);

        static readonly double mhz = Convert.ToDouble(Microsoft.Win32.Registry.GetValue(
            @"HKEY_LOCAL_MACHINE\HARDWARE\DESCRIPTION\System\CentralProcessor\0", "~MHz", 4700));

        public Process P;
        public IntPtr Window;
        public double FirstFrameMs = -1;
        public List<double> Drawn = new List<double>();
        public List<string> Said = new List<string>();
        int frames;
        readonly object gate = new object();
        readonly IntPtr handle;

        public Run(string exe, string args, string data, System.Collections.IDictionary more)
        {
            timeBeginPeriod(1);
            var s = new ProcessStartInfo(exe, args);
            s.UseShellExecute = false;
            s.RedirectStandardError = true;
            s.EnvironmentVariables["CROWSHELL_TEST_MONITOR"] = "hidden";
            s.EnvironmentVariables["CROWSHELL_TRACE_FRAMES"] = "1";
            s.EnvironmentVariables["CROWSHELL_PLAYER_SILENT"] = "1";
            s.EnvironmentVariables["LOCALAPPDATA"] = data; // the user's own files stay as they are
            if (more != null)
                foreach (System.Collections.DictionaryEntry e in more)
                    s.EnvironmentVariables[(string)e.Key] = (string)e.Value;
            P = new Process();
            P.StartInfo = s;
            P.ErrorDataReceived += Heard;
            P.Start();
            handle = P.Handle;
            P.BeginErrorReadLine();
        }

        void Heard(object o, DataReceivedEventArgs e)
        {
            if (e.Data == null) return;
            lock (gate)
            {
                // "frame 3 at 41.2 ms, drawn in 1.23 ms"
                var w = e.Data.Split(' ');
                if (w.Length >= 8 && w[0] == "frame")
                {
                    frames++;
                    if (FirstFrameMs < 0) FirstFrameMs = double.Parse(w[3], CultureInfo.InvariantCulture);
                    Drawn.Add(double.Parse(w[7], CultureInfo.InvariantCulture));
                }
                else if (Said.Count < 200) Said.Add(e.Data);
                Monitor.PulseAll(gate);
            }
        }

        /// The app's window: the largest of its own that isn't a menu.
        public bool Find(int ms)
        {
            var t = Stopwatch.StartNew();
            while (t.ElapsedMilliseconds < ms && !P.HasExited)
            {
                IntPtr best = IntPtr.Zero;
                long area = -1;
                EnumWindows((h, l) =>
                {
                    uint pid;
                    GetWindowThreadProcessId(h, out pid);
                    if (pid != P.Id) return true;
                    var c = new StringBuilder(128);
                    GetClassName(h, c, 128);
                    var n = c.ToString();
                    if (!n.StartsWith("CrowShell.") || n.EndsWith(".Menu")) return true;
                    RECT r;
                    GetWindowRect(h, out r);
                    long a = (long)(r.r - r.l) * (r.b - r.t);
                    if (a > area) { area = a; best = h; }
                    return true;
                }, IntPtr.Zero);
                if (best != IntPtr.Zero) { Window = best; return true; }
                Thread.Sleep(1);
            }
            return false;
        }

        public void Post(uint m, long w, long l) { PostMessage(Window, m, (IntPtr)w, (IntPtr)l); }
        public void PostNamed(string m, long w, long l) { Post(RegisterWindowMessage(m), w, l); }

        /// Draws a frame; how long until it was there, in ms (-1: never).
        public double Frame() { return Frame(5000); }
        public double Frame(int ms)
        {
            int before;
            lock (gate) before = frames;
            var t = Stopwatch.StartNew();
            Post(0x000F, 0, 0);
            lock (gate)
            {
                while (frames == before && t.ElapsedMilliseconds < ms) Monitor.Wait(gate, 5);
                return frames == before ? -1 : t.Elapsed.TotalMilliseconds;
            }
        }

        public int Frames { get { lock (gate) return frames; } }

        static long At(int x, int y) { return (long)(uint)((y << 16) | (x & 0xFFFF)); }

        public void Wheel(int x, int y, int notches)
        {
            var p = new POINT { x = x, y = y };
            ClientToScreen(Window, ref p);
            Post(0x020A, (long)(uint)((notches * 120) << 16), At(p.x, p.y));
        }
        /// So many frames, each a notch further.
        public void Scroll(int x, int y, int notches, int times)
        {
            for (int i = 0; i < times; i++) { Wheel(x, y, notches); Frame(1000); }
        }
        public void Click(int x, int y)
        {
            Post(0x0200, 0, At(x, y));
            Post(0x0201, 1, At(x, y));
            Post(0x0202, 0, At(x, y));
        }
        public void Key(int vk) { Post(0x0100, vk, 1); Post(0x0101, vk, 0xC0000001L); }
        public void Char(char c) { Post(0x0102, c, 1); }

        /// Keys held down, as this app alone sees it. Until they are let go, the two share what
        /// keys are down: the app would otherwise forget it with the next message.
        public void Hold(int[] vks, bool down)
        {
            uint pid, me = GetCurrentThreadId(), it = GetWindowThreadProcessId(Window, out pid);
            AttachThreadInput(me, it, true);
            var s = new byte[256];
            GetKeyboardState(s);
            foreach (var k in vks) s[k] = (byte)(down ? 0x80 : 0);
            SetKeyboardState(s);
            if (!down) AttachThreadInput(me, it, false);
        }

        /// Until the window has dealt with everything posted so far.
        public bool Settle(int ms)
        {
            IntPtr r;
            return SendMessageTimeout(Window, 0, IntPtr.Zero, IntPtr.Zero, 2, (uint)ms, out r) != IntPtr.Zero;
        }

        public void Size(int w, int h) { SetWindowPos(Window, IntPtr.Zero, 0, 0, w, h, 0x4016); }

        /// As if minimized, without the window ever being seen.
        public void Minimize()
        {
            long s = (long)GetWindowLongPtr(Window, -16);
            SetWindowLongPtr(Window, -16, (IntPtr)(s | 0x20000000L));
            Post(0x0005, 1, 0);
        }
        public void Restore()
        {
            long s = (long)GetWindowLongPtr(Window, -16);
            SetWindowLongPtr(Window, -16, (IntPtr)(s & ~0x20000000L));
            Post(0x0005, 0, 0);
        }

        public bool Seen { get { return IsWindowVisible(Window); } }

        public double Cpu()
        {
            ulong cy;
            QueryProcessCycleTime(handle, out cy);
            return cy / mhz / 1000.0;
        }

        public Cost Cost()
        {
            var c = new Counters();
            c.cb = (uint)Marshal.SizeOf(typeof(Counters));
            GetProcessMemoryInfo(handle, ref c, c.cb);
            P.Refresh();
            int dlls = 0;
            try { dlls = P.Modules.Count; } catch { }
            double mb = 1024 * 1024;
            return new Cost
            {
                Private = (double)c.PrivateUsage / mb,
                PrivateWs = (double)c.PrivateWorkingSetSize / mb,
                WorkingSet = (double)c.WorkingSetSize / mb,
                Shared = c.SharedCommitUsage / mb,
                CpuMs = Cpu(),
                Threads = P.Threads.Count,
                Handles = P.HandleCount,
                Gdi = (int)GetGuiResources(handle, 0),
                User = (int)GetGuiResources(handle, 1),
                Dlls = dlls,
            };
        }

        public string[] Modules()
        {
            var v = new List<string>();
            P.Refresh();
            foreach (ProcessModule m in P.Modules) v.Add(m.ModuleName.ToLower());
            return v.ToArray();
        }

        public void Dispose()
        {
            if (!P.HasExited)
            {
                Post(0x0010, 0, 0);
                if (!P.WaitForExit(2000)) try { P.Kill(); } catch { }
            }
            P.Dispose();
        }
    }
}
