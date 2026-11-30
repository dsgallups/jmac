// nethello.exe: a .NET Framework 4 console and WinForms hello (WP-1.7, R22).
//
//   nethello.exe [--console-only] [--offscreen] [--timeout S]
//
// Runs on the prefix's own .NET runtime (wine-mono, from the template). It
// prints key=value lines about the runtime it found, writes to the console,
// then opens a small WinForms window titled "wintomac nethello" for about half
// a second and closes it itself, and prints `PASS net`. Any exception is
// `FAIL net <reason>`. If Wine had no .NET runtime it would show its "Wine
// Mono Installer" dialog instead of running this program at all (no verdict
// line: the canary fails). Any other dialog is caught here: the visible
// top-level window titles of the Wine desktop are listed at the start and
// again at the end (`windows_at_start=`, `new_windows=`), and a title that
// appeared meanwhile and is not this program's fails the run.
//
// Built by testapps/Makefile with Homebrew Mono's mcs (-sdk:4.5, x64).
// Exit codes: 0 PASS, 1 FAIL, 2 bad arguments, 3 watchdog.
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Collections.Generic;
using System.Text;
using System.Threading;
using System.Windows.Forms;

static class NetHello
{
    const string Title = "wintomac nethello";

    static void Kv(string key, object value)
    {
        Console.WriteLine(key + "=" + value);
        Console.Out.Flush();
    }

    delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder s, int n);

    // The titles of the visible top-level windows (every Wine process of this prefix's desktop).
    static List<string> Titles()
    {
        var titles = new List<string>();
        EnumWindows((h, l) =>
        {
            if (!IsWindowVisible(h)) return true;
            var sb = new StringBuilder(256);
            if (GetWindowText(h, sb, sb.Capacity) > 0) titles.Add(sb.ToString());
            return true;
        }, IntPtr.Zero);
        return titles;
    }

    static string Join(IEnumerable<string> v)
    {
        var parts = new List<string>();
        foreach (var s in v) parts.Add(s.Replace(',', ' ').Replace('\r', ' ').Replace('\n', ' '));
        return string.Join(",", parts.ToArray());
    }

    [STAThread]
    static int Main(string[] args)
    {
        bool consoleOnly = false, offscreen = false;
        int timeout = 60;
        for (int i = 0; i < args.Length; i++)
        {
            switch (args[i])
            {
                case "--console-only": consoleOnly = true; break;
                case "--offscreen": offscreen = true; break;
                case "--timeout":
                    if (i + 1 < args.Length && int.TryParse(args[i + 1], out timeout) && timeout >= 0) { i++; break; }
                    goto default;
                default:
                    Console.WriteLine("usage: nethello.exe [--console-only] [--offscreen] [--timeout S]");
                    Console.WriteLine("FAIL net bad-args '" + args[i] + "'");
                    return 2;
            }
        }
        if (timeout > 0)
        {
            var dog = new Thread(() =>
            {
                Thread.Sleep(timeout * 1000);
                Console.WriteLine("FAIL net timeout: no result after " + timeout + " s (hung?)");
                Console.Out.Flush();
                Environment.Exit(3);
            });
            dog.IsBackground = true;
            dog.Start();
        }
        try
        {
            Kv("program", "nethello.exe");
            Kv("pointer_size", IntPtr.Size);
            Kv("clr_version", Environment.Version);
            Kv("runtime_version", RuntimeEnvironment.GetSystemVersion());
            Kv("runtime_dir", RuntimeEnvironment.GetRuntimeDirectory());
            Kv("os_version", Environment.OSVersion.VersionString);
            Kv("mono_runtime", Type.GetType("Mono.Runtime") != null ? 1 : 0);
            Kv("console", "ok");
            var before = Titles();
            Kv("windows_at_start", Join(before));
            if (consoleOnly)
            {
                Kv("winforms", "skipped");
                Console.WriteLine("PASS net");
                return 0;
            }
            bool shown = false;
            var form = new Form();
            form.Text = Title;
            form.ClientSize = new Size(320, 180);
            form.StartPosition = FormStartPosition.Manual;
            if (offscreen)
            {
                var v = SystemInformation.VirtualScreen;
                form.Location = new Point(v.Right + 64, v.Top);
                form.ShowInTaskbar = false;
            }
            else
            {
                form.Location = new Point(80, 80);
            }
            var label = new Label();
            label.Text = "Hello from .NET (" + Environment.Version + ")";
            label.Dock = DockStyle.Fill;
            form.Controls.Add(label);
            var timer = new System.Windows.Forms.Timer();
            timer.Interval = 500;
            timer.Tick += (s, e) => { timer.Stop(); form.Close(); };
            form.Shown += (s, e) => { shown = true; timer.Start(); };
            Application.Run(form);
            if (!shown)
            {
                Console.WriteLine("FAIL net winforms: the form was never shown");
                return 1;
            }
            Kv("winforms", "ok");
            Kv("winforms_title", Title);
            var added = new List<string>();
            foreach (var t in Titles())
                if (t != Title && !before.Contains(t)) added.Add(t);
            Kv("new_windows", Join(added));
            if (added.Count > 0)
            {
                Console.WriteLine("FAIL net unexpected window(s): " + Join(added));
                return 1;
            }
            Console.WriteLine("PASS net");
            Console.Out.Flush();
            return 0;
        }
        catch (Exception e)
        {
            string msg = (e.GetType().Name + ": " + e.Message).Replace('\r', ' ').Replace('\n', ' ');
            Console.WriteLine("FAIL net " + msg);
            Console.Out.Flush();
            return 1;
        }
    }
}
