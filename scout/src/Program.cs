// Sparta Gym scout: started once on the gym computer, it sits in the
// notification area, collects a fixed set of facts and data files for the
// migration, seals them for the owner's key and sends them to the receiver.
//
// What it does and does not do:
// - It runs one fixed collection (see Collector). It asks the receiver only
//   for a round number; when the number grows, it repeats the same
//   collection. It never receives anything to run or to change.
// - It changes nothing on the computer. Its own files live in
//   %LOCALAPPDATA%\SpartaScout and are removed once sent.
// - It stops by itself after Lifetime, and "Salir" in its menu stops it now.
//
// Test switches: --once (collect, send, exit, no tray), --quiet (no balloon),
// --server <url>, --root <dir> (search only this folder for the programs),
// --poll <seconds> (ask for the round more often than every 3 minutes).

using System;
using System.Drawing;
using System.Net;
using System.Threading;
using System.Windows.Forms;

namespace SpartaScout
{
    static class Program
    {
        public const string Version = "1.0";
        static readonly TimeSpan Lifetime = TimeSpan.FromDays(14);
        static TimeSpan PollEvery = TimeSpan.FromMinutes(3);

        static NotifyIcon tray;
        static Control ui;
        static volatile bool quitting;
        static string server = Secrets.Server;
        static string searchRoot;

        [STAThread]
        static int Main(string[] args)
        {
            bool once = false, quiet = false;
            for (int i = 0; i < args.Length; i++)
            {
                if (args[i] == "--once") once = true;
                else if (args[i] == "--quiet") quiet = true;
                else if (args[i] == "--server" && i + 1 < args.Length) server = args[++i].TrimEnd('/');
                else if (args[i] == "--root" && i + 1 < args.Length) searchRoot = args[++i];
                else if (args[i] == "--poll" && i + 1 < args.Length) PollEvery = TimeSpan.FromSeconds(Math.Max(5, int.Parse(args[++i])));
            }
            ServicePointManager.Expect100Continue = false;

            bool first;
            using (var mutex = new Mutex(true, "Local\\SpartaGymScout", out first))
            {
                if (!first) return 0; // already running: one is enough
                Workspace.CleanWork();

                if (once)
                {
                    Collector.Run(Workspace.NewSealedPath(0), 0, searchRoot, Console.WriteLine);
                    int left = Outbox.Flush(server, Console.WriteLine);
                    return left == 0 ? 0 : 1;
                }

                Application.EnableVisualStyles();
                ui = new Control();
                ui.CreateControl(); // marshals calls from the worker to this thread

                tray = new NotifyIcon();
                tray.Icon = LoadIcon();
                tray.Text = "Sparta Gym";
                var menu = new ContextMenu();
                var title = menu.MenuItems.Add("Sparta Gym: recogida de datos");
                title.Enabled = false;
                menu.MenuItems.Add("Salir", delegate { Quit(); });
                tray.ContextMenu = menu;
                tray.Visible = true;
                if (!quiet)
                    tray.ShowBalloonTip(10000, "Sparta Gym",
                        "Recogiendo datos para el programa nuevo. Puede seguir trabajando con normalidad.",
                        ToolTipIcon.Info);

                var worker = new Thread(Loop);
                worker.IsBackground = true;
                worker.Start();
                Application.Run();

                tray.Visible = false;
                tray.Dispose();
            }
            return 0;
        }

        static Icon LoadIcon()
        {
            try { return Icon.ExtractAssociatedIcon(Application.ExecutablePath); }
            catch { return SystemIcons.Information; }
        }

        static void Quit()
        {
            quitting = true;
            if (ui.InvokeRequired) { ui.BeginInvoke(new MethodInvoker(Quit)); return; }
            tray.Visible = false;
            Application.Exit();
        }

        static void Status(string text)
        {
            if (quitting) return;
            if (ui.InvokeRequired) { ui.BeginInvoke(new Action<string>(Status), text); return; }
            var line = "Sparta Gym: " + text;
            tray.Text = line.Length > 63 ? line.Substring(0, 63) : line;
        }

        static void Loop()
        {
            DateTime started = DateTime.Now;
            int done = -1;
            bool firstRound = true;
            while (!quitting)
            {
                if (DateTime.Now - started > Lifetime) { Quit(); return; }
                try
                {
                    int round = Uploader.GetRound(server);
                    if (firstRound || (round >= 0 && round > done))
                    {
                        int label = round >= 0 ? round : Math.Max(done, 0);
                        Status("recogiendo datos...");
                        Collector.Run(Workspace.NewSealedPath(label), label, searchRoot, Status);
                        firstRound = false;
                        done = Math.Max(done, round >= 0 ? round : 0);
                    }
                    int left = Outbox.Flush(server, Status);
                    Status(left == 0
                        ? "datos enviados " + DateTime.Now.ToString("HH:mm")
                        : "pendiente de enviar, sin conexion");
                }
                catch (Exception e)
                {
                    Workspace.Log("loop: " + e);
                    Status("error, se reintentara");
                }
                for (int waited = 0; waited < PollEvery.TotalSeconds && !quitting; waited++)
                    Thread.Sleep(1000);
            }
        }
    }
}
