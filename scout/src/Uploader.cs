// Talks to the receiver: reads the round number and sends sealed files.
// Nothing else comes back from the receiver.

using System;
using System.IO;
using System.Net;
using System.Text.RegularExpressions;

namespace SpartaScout
{
    static class Uploader
    {
        /// The receiver's round number, or -1 when it cannot be reached.
        public static int GetRound(string server)
        {
            try
            {
                var req = (HttpWebRequest)WebRequest.Create(server + "/scout/round");
                req.Headers["x-scout-token"] = Secrets.Token;
                req.Timeout = 20000;
                req.KeepAlive = false;
                using (var resp = (HttpWebResponse)req.GetResponse())
                using (var reader = new StreamReader(resp.GetResponseStream()))
                {
                    var m = Regex.Match(reader.ReadToEnd(), "\"round\"\\s*:\\s*(\\d+)");
                    return m.Success ? int.Parse(m.Groups[1].Value) : -1;
                }
            }
            catch (Exception e)
            {
                Workspace.Log("round: " + e.Message);
                return -1;
            }
        }

        public static bool Send(string server, string path)
        {
            try
            {
                var req = (HttpWebRequest)WebRequest.Create(server + "/scout/upload");
                req.Method = "POST";
                req.Headers["x-scout-token"] = Secrets.Token;
                req.Headers["x-scout-machine"] = Environment.MachineName;
                req.Headers["x-scout-name"] = Path.GetFileName(path);
                req.ContentType = "application/octet-stream";
                req.ContentLength = new FileInfo(path).Length;
                req.AllowWriteStreamBuffering = false; // stream big files, do not hold them in memory
                req.KeepAlive = false;
                req.Timeout = 60000;
                req.ReadWriteTimeout = 300000;
                using (var input = new FileStream(path, FileMode.Open, FileAccess.Read))
                using (var body = req.GetRequestStream())
                {
                    var buf = new byte[65536];
                    int n;
                    while ((n = input.Read(buf, 0, buf.Length)) > 0)
                        body.Write(buf, 0, n);
                }
                using (var resp = (HttpWebResponse)req.GetResponse())
                using (var reader = new StreamReader(resp.GetResponseStream()))
                    return resp.StatusCode == HttpStatusCode.OK && reader.ReadToEnd().Contains("\"ok\":true");
            }
            catch (Exception e)
            {
                Workspace.Log("send " + Path.GetFileName(path) + ": " + e.Message);
                return false;
            }
        }
    }

    static class Outbox
    {
        /// Send what is waiting; returns how many files are still waiting.
        public static int Flush(string server, Action<string> status)
        {
            var files = Directory.GetFiles(Workspace.OutboxDir, "*.spsc");
            Array.Sort(files, StringComparer.Ordinal);
            int left = files.Length;
            foreach (var f in files)
            {
                status("enviando " + (new FileInfo(f).Length / 1024 / 1024) + " MB...");
                if (!Uploader.Send(server, f)) break;
                try { File.Delete(f); } catch (Exception e) { Workspace.Log("delete sent: " + e.Message); }
                left--;
            }
            return left;
        }
    }
}
