// The one fixed collection the scout runs. Read-only: it reads settings,
// runs the standard Windows information commands, opens TCP connections to
// the access terminal port without sending anything, and copies data files
// of the old programs into an archive. Nothing on the computer is changed.
//
// Archive contents:
//   report.txt              summary: Windows, will sparta.exe run, terminal, programs found
//   system/*.txt            systeminfo, ipconfig, route, arp, netstat x3, tasklist,
//                           services, installed programs, ODBC, BDE, serial ports, drives
//   probe.txt               which addresses answer on the terminal port
//   manifest.txt            every file in the program folders (copied or why not)
//   files/<path>            copies of data files (databases, settings)
//   errors.txt              what could not be read

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32;

namespace SpartaScout
{
    sealed class Collector
    {
        const string TerminalIp = "192.168.1.218";
        const int TerminalPort = 5010;
        const long MaxFileBytes = 600L * 1024 * 1024;
        const long MaxTotalBytes = 1800L * 1024 * 1024;
        const int MaxFiles = 20000;

        // Folder names that mark the old programs: GymGest / "Fitness Line 2004"
        // (TBS Software) and CrossChex (Anviz); Borland Shared holds the BDE
        // settings that say where Paradox tables live.
        static readonly string[] Hints =
        {
            "gymgest", "gym gest", "fitness", "tbs soft", "anviz", "crosschex", "cross chex", "borland shared",
        };
        static readonly string[] SkipDirs =
        {
            "windows", "$recycle.bin", "system volume information", "windows.old", "$windows.~bt",
            "$windows.~ws", "recovery", "winsxs", "microsoft", "node_modules", ".git",
        };
        static readonly string[] DataExt =
        {
            ".db", ".px", ".mb", ".val", ".tv", ".fam", ".dbf", ".mdx", ".ndx", ".cdx", ".fpt", ".dbt", ".ntx",
            ".mdb", ".accdb", ".sqlite", ".sqlite3", ".db3", ".sdf", ".fdb", ".gdb", ".ib", ".mdf", ".dat",
            ".ini", ".cfg", ".conf", ".config", ".xml", ".json", ".txt", ".log", ".csv", ".xls", ".xlsx",
            ".bak", ".udl", ".dsn",
        };

        readonly Zip zip;
        readonly Action<string> status;
        readonly string searchRoot;
        readonly StringBuilder report = new StringBuilder();
        readonly StringBuilder errors = new StringBuilder();
        readonly List<string> targets = new List<string>();
        long copiedBytes;
        int copiedFiles;

        Collector(Zip zip, string searchRoot, Action<string> status)
        {
            this.zip = zip;
            this.searchRoot = searchRoot;
            this.status = status;
        }

        /// Collect into a plain archive in the work folder, seal it into
        /// sealedPath and remove the plain archive.
        public static void Run(string sealedPath, int round, string searchRoot, Action<string> status)
        {
            var plain = Path.Combine(Workspace.Work, "collect.zip");
            try
            {
                using (var zip = new Zip(plain))
                {
                    var c = new Collector(zip, searchRoot, status);
                    c.CollectAll(round);
                }
                status("cifrando...");
                Seal.File(plain, sealedPath);
            }
            finally
            {
                try { File.Delete(plain); } catch { }
            }
        }

        void Line(string s) { report.AppendLine(s); }
        void Head(string s) { report.AppendLine(); report.AppendLine("=== " + s + " ==="); }
        void Error(string where, Exception e) { errors.AppendLine(where + ": " + e.Message); }

        void CollectAll(int round)
        {
            Line("Sparta Gym scout " + Program.Version + ", ronda " + round);
            Line("Fecha:   " + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss zzz"));
            Line("Equipo:  " + Environment.MachineName + "   Usuario: " + Environment.UserName);

            status("sistema...");
            Head("Windows");
            WindowsSummary();

            SystemCommands();
            RegistryDumps();

            status("red y terminal...");
            Head("Terminal de acceso");
            Probe();

            status("buscando programas...");
            Head("Programas antiguos");
            FindTargets();
            CopyTargets();

            zip.AddText("report.txt", report.ToString());
            if (errors.Length > 0) zip.AddText("errors.txt", errors.ToString());
        }

        // ------------------------------------------------------------- Windows

        void WindowsSummary()
        {
            int build = 0;
            try
            {
                using (var k = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion"))
                {
                    if (k != null)
                    {
                        Line("Producto:  " + k.GetValue("ProductName"));
                        var display = k.GetValue("DisplayVersion") ?? k.GetValue("ReleaseId") ?? k.GetValue("CSDVersion");
                        if (display != null) Line("Version:   " + display);
                        var buildText = "" + k.GetValue("CurrentBuild");
                        int.TryParse(buildText, out build);
                        Line("Build:     " + buildText + " (" + k.GetValue("CurrentVersion") + ")");
                    }
                }
            }
            catch (Exception e) { Error("windows version", e); }

            var arch = Environment.GetEnvironmentVariable("PROCESSOR_ARCHITEW6432")
                       ?? Environment.GetEnvironmentVariable("PROCESSOR_ARCHITECTURE") ?? "?";
            bool is64 = arch.IndexOf("64", StringComparison.OrdinalIgnoreCase) >= 0;
            Line("Sistema:   " + (is64 ? "64 bits" : "32 bits") + " (" + arch + ")");

            // sparta.exe as shipped needs Windows 10 (build 10240+) and 64 bits.
            bool win10 = build >= 10240;
            if (win10 && is64) Line("sparta.exe actual: ARRANCA (Windows 10+ y 64 bits)");
            else if (!win10 && is64) Line("sparta.exe actual: NO arranca, Windows anterior a 10: hace falta otra compilacion");
            else if (win10) Line("sparta.exe actual: NO arranca, Windows de 32 bits: hace falta compilacion de 32 bits");
            else Line("sparta.exe actual: NO arranca, Windows antigua de 32 bits: hace falta otra compilacion");

            Line(".NET:      " + string.Join(", ", DotNet().ToArray()));
            Line("CLR de este programa: " + Environment.Version);
            try
            {
                foreach (var d in DriveInfo.GetDrives())
                    if (d.IsReady && d.DriveType == DriveType.Fixed)
                        Line("Disco " + d.Name + "  libre " + (d.AvailableFreeSpace >> 30) + " de " + (d.TotalSize >> 30) + " GB");
            }
            catch (Exception e) { Error("drives", e); }
        }

        static List<string> DotNet()
        {
            var found = new List<string>();
            try
            {
                using (var ndp = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\NET Framework Setup\NDP"))
                {
                    if (ndp == null) return found;
                    foreach (var name in ndp.GetSubKeyNames())
                    {
                        if (!name.StartsWith("v")) continue;
                        using (var ver = ndp.OpenSubKey(name))
                        {
                            if (ver == null) continue;
                            if (Installed(ver) && !found.Contains(name)) found.Add(name);
                            foreach (var sub in ver.GetSubKeyNames())
                            {
                                if (sub != "Full" && sub != "Client") continue;
                                using (var s = ver.OpenSubKey(sub))
                                {
                                    var label = name + " " + sub + (s != null && s.GetValue("Version") != null ? " " + s.GetValue("Version") : "");
                                    if (s != null && Installed(s) && !found.Contains(label)) found.Add(label);
                                }
                            }
                        }
                    }
                }
            }
            catch { }
            return found;
        }

        static bool Installed(RegistryKey k)
        {
            var v = k.GetValue("Install");
            return v != null && "1".Equals(v.ToString());
        }

        // ---------------------------------------------------- system commands

        string Run(string command, int timeoutMs)
        {
            try
            {
                var psi = new ProcessStartInfo("cmd.exe", "/c " + command + " 2>&1");
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.StandardOutputEncoding = Encoding.GetEncoding(CultureInfo.CurrentCulture.TextInfo.OEMCodePage);
                using (var p = Process.Start(psi))
                {
                    string output = null;
                    var reader = new Thread(delegate() { output = p.StandardOutput.ReadToEnd(); });
                    reader.IsBackground = true;
                    reader.Start();
                    if (!reader.Join(timeoutMs))
                    {
                        try { p.Kill(); } catch { }
                        reader.Join(2000);
                        return (output ?? "") + "\r\n[cortado: tardo demasiado]";
                    }
                    return output ?? "";
                }
            }
            catch (Exception e)
            {
                Error("run " + command, e);
                return "[error: " + e.Message + "]";
            }
        }

        readonly List<string> netstats = new List<string>();

        void SystemCommands()
        {
            status("sistema: systeminfo...");
            zip.AddText("system/systeminfo.txt", Run("systeminfo", 120000));
            zip.AddText("system/ver.txt", Run("ver", 10000));
            zip.AddText("system/ipconfig.txt", Run("ipconfig /all", 30000));
            zip.AddText("system/route.txt", Run("route print", 30000));
            zip.AddText("system/arp.txt", Run("arp -a", 30000));
            zip.AddText("system/tasklist.txt", Run("tasklist /fo csv", 60000));
            zip.AddText("system/services.txt", Run("sc queryex type= service state= all", 60000));
            // CrossChex talks to the terminal now and then: three looks, 15 s apart.
            for (int i = 1; i <= 3; i++)
            {
                status("red: netstat " + i + "/3...");
                var text = Run("netstat -ano", 60000);
                netstats.Add(text);
                zip.AddText("system/netstat-" + i + ".txt", text);
                if (i < 3) Thread.Sleep(15000);
            }
        }

        // ----------------------------------------------------------- registry

        void RegistryDumps()
        {
            var programs = new StringBuilder();
            foreach (var path in new[]
            {
                @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                @"SOFTWARE\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            })
            {
                DumpUninstall(Registry.LocalMachine, path, programs);
            }
            DumpUninstall(Registry.CurrentUser, @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", programs);
            zip.AddText("system/installed-programs.txt", programs.ToString());

            var odbc = new StringBuilder();
            DumpTree(Registry.LocalMachine, @"SOFTWARE\ODBC\ODBC.INI", odbc, 2);
            DumpTree(Registry.LocalMachine, @"SOFTWARE\Wow6432Node\ODBC\ODBC.INI", odbc, 2);
            DumpTree(Registry.CurrentUser, @"SOFTWARE\ODBC\ODBC.INI", odbc, 2);
            zip.AddText("system/odbc.txt", odbc.ToString());

            var bde = new StringBuilder();
            DumpTree(Registry.LocalMachine, @"SOFTWARE\Borland", bde, 3);
            DumpTree(Registry.LocalMachine, @"SOFTWARE\Wow6432Node\Borland", bde, 3);
            zip.AddText("system/bde.txt", bde.ToString());

            var serial = new StringBuilder();
            DumpTree(Registry.LocalMachine, @"HARDWARE\DEVICEMAP\SERIALCOMM", serial, 0);
            zip.AddText("system/serial-ports.txt", serial.ToString());

            var usb = new StringBuilder();
            UsbDevices(usb);
            zip.AddText("system/usb-devices.txt", usb.ToString());

            zip.AddText("system/drives.txt", DriveListing());
        }

        void DumpUninstall(RegistryKey hive, string path, StringBuilder sb)
        {
            try
            {
                using (var root = hive.OpenSubKey(path))
                {
                    if (root == null) return;
                    foreach (var name in root.GetSubKeyNames())
                        using (var k = root.OpenSubKey(name))
                        {
                            if (k == null || k.GetValue("DisplayName") == null) continue;
                            sb.AppendLine(k.GetValue("DisplayName") + " | " + k.GetValue("DisplayVersion") + " | "
                                          + k.GetValue("Publisher") + " | " + k.GetValue("InstallLocation"));
                        }
                }
            }
            catch (Exception e) { Error("uninstall " + path, e); }
        }

        void DumpTree(RegistryKey hive, string path, StringBuilder sb, int depth)
        {
            try
            {
                using (var k = hive.OpenSubKey(path))
                {
                    if (k == null) return;
                    sb.AppendLine("[" + hive.Name + "\\" + path + "]");
                    foreach (var v in k.GetValueNames())
                    {
                        var value = k.GetValue(v);
                        sb.AppendLine("  " + (v.Length == 0 ? "(default)" : v) + " = " + value);
                        NoteDataPath(v, value as string);
                    }
                    if (depth > 0)
                        foreach (var sub in k.GetSubKeyNames())
                            DumpTree(hive, path + "\\" + sub, sb, depth - 1);
                }
            }
            catch (Exception e) { Error("registry " + path, e); }
        }

        // ODBC and BDE settings say where the tables are: DBQ is a database
        // file, DefaultDir / PATH / CONFIGFILE01 point at folders or files.
        void NoteDataPath(string name, string value)
        {
            if (string.IsNullOrEmpty(value)) return;
            var n = name.ToUpperInvariant();
            if (n != "DBQ" && n != "DEFAULTDIR" && n != "PATH" && n != "CONFIGFILE01" && n != "DATABASE") return;
            try
            {
                var p = value.Trim().Trim('"');
                if (File.Exists(p)) p = Path.GetDirectoryName(p);
                if (Directory.Exists(p) && !IsUnder(p, Environment.GetFolderPath(Environment.SpecialFolder.System)))
                    AddTarget(p);
            }
            catch { }
        }

        void UsbDevices(StringBuilder sb)
        {
            try
            {
                using (var usb = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\USB"))
                {
                    if (usb == null) return;
                    foreach (var dev in usb.GetSubKeyNames())
                        using (var d = usb.OpenSubKey(dev))
                        {
                            if (d == null) continue;
                            foreach (var inst in d.GetSubKeyNames())
                                using (var i = d.OpenSubKey(inst))
                                    if (i != null)
                                        sb.AppendLine(dev + " | " + (i.GetValue("FriendlyName") ?? i.GetValue("DeviceDesc")));
                        }
                }
            }
            catch (Exception e) { Error("usb", e); }
        }

        string DriveListing()
        {
            var sb = new StringBuilder();
            try
            {
                foreach (var d in DriveInfo.GetDrives())
                {
                    if (!d.IsReady || d.DriveType != DriveType.Fixed) continue;
                    sb.AppendLine(d.Name);
                    foreach (var top in SafeDirs(d.RootDirectory.FullName))
                    {
                        sb.AppendLine("  " + Path.GetFileName(top));
                        if (Skip(top)) continue;
                        foreach (var second in SafeDirs(top))
                            sb.AppendLine("    " + Path.GetFileName(second));
                    }
                }
                sb.AppendLine();
                sb.AppendLine("Escritorios (solo nombres):");
                foreach (var desk in Desktops())
                {
                    sb.AppendLine(desk);
                    foreach (var f in SafeFiles(desk)) sb.AppendLine("  " + Path.GetFileName(f));
                    foreach (var f in SafeDirs(desk)) sb.AppendLine("  [" + Path.GetFileName(f) + "]");
                }
            }
            catch (Exception e) { Error("drive listing", e); }
            return sb.ToString();
        }

        // --------------------------------------------------- terminal probe

        void Probe()
        {
            var candidates = new List<string>();
            candidates.Add(TerminalIp);
            var portRe = new Regex(@"(\d+\.\d+\.\d+\.\d+):" + TerminalPort + @"\b");
            foreach (var text in netstats)
                foreach (Match m in portRe.Matches(text))
                    if (!candidates.Contains(m.Groups[1].Value) && m.Groups[1].Value != "0.0.0.0")
                        candidates.Add(m.Groups[1].Value);

            bool seenInNetstat = candidates.Count > 1;
            var arp = new Regex(@"^\s*(\d+\.\d+\.\d+\.\d+)\s+([0-9a-f-]{17})\s+(\w+)", RegexOptions.Multiline | RegexOptions.IgnoreCase);
            foreach (Match m in arp.Matches(Run("arp -a", 30000)))
            {
                var ip = m.Groups[1].Value;
                if (IsPrivate(ip) && !ip.EndsWith(".255") && !candidates.Contains(ip) && candidates.Count < 80)
                    candidates.Add(ip);
            }

            var sb = new StringBuilder();
            sb.AppendLine("Puerto del terminal: " + TerminalPort + " (solo se abre y se cierra la conexion, no se envia nada)");
            var answering = new List<string>();
            foreach (var ip in candidates)
            {
                bool open = TryConnect(ip, TerminalPort, 1200);
                sb.AppendLine(ip + "  " + (open ? "RESPONDE" : "-"));
                if (open) answering.Add(ip);
            }
            zip.AddText("probe.txt", sb.ToString());

            Line("IP del archivo de configuracion " + TerminalIp + ": "
                 + (answering.Contains(TerminalIp) ? "RESPONDE en " + TerminalPort : "no responde"));
            Line("Conexiones al puerto " + TerminalPort + " vistas en netstat: " + (seenInNetstat ? "SI" : "no"));
            Line("Equipos que responden en " + TerminalPort + ": "
                 + (answering.Count == 0 ? "ninguno" : string.Join(", ", answering.ToArray())));
        }

        static bool IsPrivate(string ip)
        {
            return ip.StartsWith("192.168.") || ip.StartsWith("10.")
                   || Regex.IsMatch(ip, @"^172\.(1[6-9]|2\d|3[01])\.");
        }

        static bool TryConnect(string host, int port, int timeoutMs)
        {
            try
            {
                using (var client = new TcpClient())
                {
                    var ar = client.BeginConnect(host, port, null, null);
                    bool ok = ar.AsyncWaitHandle.WaitOne(timeoutMs, false) && client.Connected;
                    try { client.EndConnect(ar); } catch { }
                    return ok;
                }
            }
            catch { return false; }
        }

        // --------------------------------------------- programs and their data

        void FindTargets()
        {
            if (!string.IsNullOrEmpty(searchRoot))
            {
                Scan(searchRoot, 0, 4);
            }
            else
            {
                foreach (var d in DriveInfo.GetDrives())
                    if (d.IsReady && d.DriveType == DriveType.Fixed) Scan(d.RootDirectory.FullName, 0, 3);
                foreach (var dir in new[]
                {
                    Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
                    Environment.GetEnvironmentVariable("ProgramFiles(x86)"),
                    Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
                })
                    if (!string.IsNullOrEmpty(dir) && Directory.Exists(dir)) Scan(dir, 0, 3);
                // Old programs that write into Program Files on Windows 7+ are
                // redirected into each user's VirtualStore.
                foreach (var profile in Profiles())
                {
                    foreach (var rel in new[]
                    {
                        @"AppData\Local\VirtualStore", @"AppData\Roaming", @"AppData\Local", "Documents",
                        @"Local Settings\Application Data", @"Application Data", "Mis documentos", "My Documents",
                    })
                    {
                        var dir = Path.Combine(profile, rel);
                        if (Directory.Exists(dir)) Scan(dir, 0, 4);
                    }
                }
            }

            if (targets.Count == 0)
            {
                Line("No se encontraron carpetas de GymGest / Fitness Line / CrossChex.");
                Line("Ver system/drives.txt, system/installed-programs.txt y system/odbc.txt.");
            }
            foreach (var t in targets) Line("Carpeta: " + t);
        }

        void Scan(string dir, int depth, int maxDepth)
        {
            if (depth > maxDepth) return;
            foreach (var sub in SafeDirs(dir))
            {
                if (Skip(sub)) continue;
                var name = Path.GetFileName(sub).ToLowerInvariant();
                bool hit = false;
                foreach (var hint in Hints)
                    if (name.IndexOf(hint, StringComparison.Ordinal) >= 0) { hit = true; break; }
                if (hit) AddTarget(sub);
                else Scan(sub, depth + 1, maxDepth);
            }
        }

        void AddTarget(string dir)
        {
            var full = Path.GetFullPath(dir).TrimEnd('\\');
            foreach (var t in targets)
                if (IsUnder(full, t)) return;            // already inside a found folder
            targets.RemoveAll(delegate(string t) { return IsUnder(t, full); });
            targets.Add(full);
        }

        static bool IsUnder(string path, string parent)
        {
            if (string.IsNullOrEmpty(parent)) return false;
            var p = path.TrimEnd('\\') + "\\";
            var q = parent.TrimEnd('\\') + "\\";
            return p.StartsWith(q, StringComparison.OrdinalIgnoreCase);
        }

        void CopyTargets()
        {
            var manifest = new StringBuilder();
            foreach (var t in targets)
            {
                manifest.AppendLine("[" + t + "]");
                Walk(t, manifest, 0);
            }
            zip.AddText("manifest.txt", manifest.ToString());
            Line("Archivos copiados: " + copiedFiles + ", " + (copiedBytes / 1024 / 1024) + " MB");
        }

        void Walk(string dir, StringBuilder manifest, int depth)
        {
            if (depth > 12) return;
            foreach (var f in SafeFiles(dir))
            {
                FileInfo fi;
                try { fi = new FileInfo(f); } catch { continue; }
                string why = Want(fi);
                if (why == null)
                {
                    try
                    {
                        status("copiando " + Path.GetFileName(f));
                        using (var s = new FileStream(f, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                            zip.Add("files/" + f.Replace(":", ""), s, fi.LastWriteTime);
                        copiedBytes += fi.Length;
                        copiedFiles++;
                        why = "copiado";
                    }
                    catch (Exception e) { why = "no se pudo leer: " + e.Message; Error("copy " + f, e); }
                }
                manifest.AppendLine(string.Format(CultureInfo.InvariantCulture, "{0}\t{1}\t{2:yyyy-MM-dd HH:mm}\t{3}",
                    f, fi.Length, fi.LastWriteTime, why));
            }
            foreach (var sub in SafeDirs(dir))
                if (!Skip(sub)) Walk(sub, manifest, depth + 1);
        }

        // null when the file should be copied, otherwise the reason it is not.
        string Want(FileInfo fi)
        {
            var ext = fi.Extension.ToLowerInvariant();
            bool data = Array.IndexOf(DataExt, ext) >= 0
                        || (ext.Length == 4 && (ext[1] == 'x' || ext[1] == 'y')
                            && char.IsLetterOrDigit(ext[2]) && char.IsLetterOrDigit(ext[3])); // Paradox indexes .X01 .YG0
            if (!data) return "no es de datos";
            if (fi.Length > MaxFileBytes) return "demasiado grande";
            if (copiedBytes + fi.Length > MaxTotalBytes) return "limite total alcanzado";
            if (copiedFiles >= MaxFiles) return "limite de archivos alcanzado";
            return null;
        }

        // ---------------------------------------------------------- helpers

        static bool Skip(string dir)
        {
            var name = Path.GetFileName(dir).ToLowerInvariant();
            if (Array.IndexOf(SkipDirs, name) >= 0) return true;
            try { return (File.GetAttributes(dir) & FileAttributes.ReparsePoint) != 0; }
            catch { return true; }
        }

        static string[] SafeDirs(string dir)
        {
            try { return Directory.GetDirectories(dir); } catch { return new string[0]; }
        }

        static string[] SafeFiles(string dir)
        {
            try { return Directory.GetFiles(dir); } catch { return new string[0]; }
        }

        static List<string> Profiles()
        {
            var list = new List<string>();
            var sys = Path.GetPathRoot(Environment.GetFolderPath(Environment.SpecialFolder.System)) ?? "C:\\";
            foreach (var root in new[] { Path.Combine(sys, "Users"), Path.Combine(sys, "Documents and Settings") })
                foreach (var p in SafeDirs(root))
                {
                    var n = Path.GetFileName(p).ToLowerInvariant();
                    if (n == "default" || n == "default user" || n == "all users" || n == "public") continue;
                    list.Add(p);
                }
            return list;
        }

        static List<string> Desktops()
        {
            var list = new List<string>();
            foreach (var p in Profiles())
                foreach (var rel in new[] { "Desktop", "Escritorio", @"OneDrive\Desktop", @"OneDrive\Escritorio" })
                {
                    var d = Path.Combine(p, rel);
                    if (Directory.Exists(d)) list.Add(d);
                }
            return list;
        }
    }
}
