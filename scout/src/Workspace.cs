// Where the scout keeps its own files: %LOCALAPPDATA%\SpartaScout.
//   work\    the plain archive while it is being built; removed after sealing
//            and at every start, so no readable copy of the data stays behind
//   outbox\  sealed archives waiting to be sent; removed once the receiver
//            confirmed them
//   scout.log  a few lines about failures, never data

using System;
using System.IO;

namespace SpartaScout
{
    static class Workspace
    {
        static string Root
        {
            get
            {
                var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                if (string.IsNullOrEmpty(local)) local = Path.GetTempPath();
                return Path.Combine(local, "SpartaScout");
            }
        }

        public static string Work { get { return Dir("work"); } }
        public static string OutboxDir { get { return Dir("outbox"); } }

        static string Dir(string name)
        {
            var d = Path.Combine(Root, name);
            Directory.CreateDirectory(d);
            return d;
        }

        public static void CleanWork()
        {
            try
            {
                foreach (var f in Directory.GetFiles(Work)) File.Delete(f);
            }
            catch (Exception e) { Log("clean work: " + e.Message); }
        }

        public static string NewSealedPath(int round)
        {
            return Path.Combine(OutboxDir,
                Environment.MachineName + "_" + DateTime.Now.ToString("yyyyMMdd-HHmmss") + "_r" + round + ".spsc");
        }

        public static void Log(string line)
        {
            try
            {
                var path = Path.Combine(Root, "scout.log");
                if (File.Exists(path) && new FileInfo(path).Length > 1024 * 1024) File.Delete(path);
                File.AppendAllText(path, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss") + " " + line + Environment.NewLine);
            }
            catch { }
        }
    }
}
