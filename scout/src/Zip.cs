// A small zip writer (deflate, UTF-8 names) for .NET 3.5, which has no
// ZipFile class. Entries are streamed, so large database files do not have
// to fit in memory. Limits of the classic format apply: under 4 GB in all
// and under 65535 entries; the collector stays well below both.

using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Text;

namespace SpartaScout
{
    sealed class Zip : IDisposable
    {
        sealed class Entry
        {
            public byte[] Name;
            public ushort Method, Time, Date;
            public uint Crc;
            public long Comp, Size, Offset;
        }

        readonly FileStream fs;
        readonly BinaryWriter w;
        readonly List<Entry> entries = new List<Entry>();
        readonly Dictionary<string, bool> names = new Dictionary<string, bool>(StringComparer.OrdinalIgnoreCase);

        public Zip(string path)
        {
            fs = new FileStream(path, FileMode.Create, FileAccess.ReadWrite, FileShare.None);
            w = new BinaryWriter(fs);
        }

        public long Length { get { return fs.Length; } }
        public int Count { get { return entries.Count; } }

        string Unique(string name)
        {
            var candidate = name;
            for (int n = 2; names.ContainsKey(candidate); n++)
                candidate = name + "~" + n;
            names[candidate] = true;
            return candidate;
        }

        public void AddText(string name, string text)
        {
            using (var ms = new MemoryStream(Encoding.UTF8.GetBytes(text)))
                Add(name, ms, DateTime.Now);
        }

        public void Add(string name, Stream src, DateTime when)
        {
            var e = new Entry();
            e.Name = Encoding.UTF8.GetBytes(Unique(name.Replace('\\', '/')));
            DosTime(when, out e.Time, out e.Date);
            e.Method = 8;
            e.Offset = fs.Position;

            w.Write(0x04034b50u);
            w.Write((ushort)20);
            w.Write((ushort)0x0800);  // names are UTF-8
            w.Write(e.Method);
            w.Write(e.Time);
            w.Write(e.Date);
            w.Write(0u);              // crc, sizes: patched below
            w.Write(0u);
            w.Write(0u);
            w.Write((ushort)e.Name.Length);
            w.Write((ushort)0);
            w.Write(e.Name);
            w.Flush();

            long start = fs.Position;
            uint crc = 0xFFFFFFFF;
            long size = 0;
            var buf = new byte[81920];
            int n = src.Read(buf, 0, buf.Length);
            if (n == 0)
            {
                e.Method = 0; // an empty file is stored, deflate of nothing is not valid everywhere
            }
            else
            {
                using (var d = new DeflateStream(fs, CompressionMode.Compress, true))
                {
                    do
                    {
                        crc = Crc32.Update(crc, buf, n);
                        size += n;
                        d.Write(buf, 0, n);
                        n = src.Read(buf, 0, buf.Length);
                    } while (n > 0);
                }
            }
            long end = fs.Position;
            e.Crc = crc ^ 0xFFFFFFFF;
            e.Size = size;
            e.Comp = end - start;
            if (e.Size >= 0xFFFFFFFFL || end >= 0xFFFFFFFFL)
                throw new IOException("archive would exceed 4 GB");

            fs.Position = e.Offset + 8;
            w.Write(e.Method);
            fs.Position = e.Offset + 14;
            w.Write(e.Crc);
            w.Write((uint)e.Comp);
            w.Write((uint)e.Size);
            w.Flush();
            fs.Position = end;
            entries.Add(e);
        }

        static void DosTime(DateTime t, out ushort time, out ushort date)
        {
            if (t.Year < 1980) t = new DateTime(1980, 1, 1);
            if (t.Year > 2107) t = new DateTime(2107, 12, 31);
            time = (ushort)((t.Hour << 11) | (t.Minute << 5) | (t.Second / 2));
            date = (ushort)(((t.Year - 1980) << 9) | (t.Month << 5) | t.Day);
        }

        public void Dispose()
        {
            long cdStart = fs.Position;
            foreach (var e in entries)
            {
                w.Write(0x02014b50u);
                w.Write((ushort)20);
                w.Write((ushort)20);
                w.Write((ushort)0x0800);
                w.Write(e.Method);
                w.Write(e.Time);
                w.Write(e.Date);
                w.Write(e.Crc);
                w.Write((uint)e.Comp);
                w.Write((uint)e.Size);
                w.Write((ushort)e.Name.Length);
                w.Write((ushort)0);
                w.Write((ushort)0);
                w.Write((ushort)0);
                w.Write((ushort)0);
                w.Write(0u);
                w.Write((uint)e.Offset);
                w.Write(e.Name);
            }
            long cdEnd = fs.Position;
            w.Write(0x06054b50u);
            w.Write((ushort)0);
            w.Write((ushort)0);
            w.Write((ushort)entries.Count);
            w.Write((ushort)entries.Count);
            w.Write((uint)(cdEnd - cdStart));
            w.Write((uint)cdStart);
            w.Write((ushort)0);
            w.Flush();
            fs.Close();
        }
    }

    static class Crc32
    {
        static readonly uint[] Table = Make();

        static uint[] Make()
        {
            var t = new uint[256];
            for (uint i = 0; i < 256; i++)
            {
                uint c = i;
                for (int k = 0; k < 8; k++)
                    c = (c & 1) != 0 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
                t[i] = c;
            }
            return t;
        }

        public static uint Update(uint crc, byte[] buf, int count)
        {
            for (int i = 0; i < count; i++)
                crc = Table[(crc ^ buf[i]) & 0xFF] ^ (crc >> 8);
            return crc;
        }
    }
}
