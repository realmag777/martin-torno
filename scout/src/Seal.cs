// Seals an archive for the owner: only the private key on the owner's
// computer opens it. The receiver and anyone on the way see noise.
//
// File layout (*.spsc):
//   "SPSC1"                       5 bytes
//   length of the wrapped keys    2 bytes, little endian
//   wrapped keys                  RSA-OAEP (SHA-1) of aesKey(32) + macKey(32)
//   iv                            16 bytes
//   ciphertext                    AES-256-CBC, PKCS7
//   mac                           HMAC-SHA256 over everything above, 32 bytes
// OAEP with SHA-1 because that is what RSACryptoServiceProvider offers on
// every Windows; it is still sound for wrapping a random key.

using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;

namespace SpartaScout
{
    static class Seal
    {
        public static void File(string plainPath, string sealedPath)
        {
            var aesKey = new byte[32];
            var macKey = new byte[32];
            var iv = new byte[16];
            var rng = new RNGCryptoServiceProvider();
            rng.GetBytes(aesKey);
            rng.GetBytes(macKey);
            rng.GetBytes(iv);

            var keys = new byte[64];
            Buffer.BlockCopy(aesKey, 0, keys, 0, 32);
            Buffer.BlockCopy(macKey, 0, keys, 32, 32);
            byte[] wrapped;
            using (var rsa = new RSACryptoServiceProvider())
            {
                rsa.PersistKeyInCsp = false;
                rsa.FromXmlString(Secrets.PublicKey);
                wrapped = rsa.Encrypt(keys, true);
            }
            Array.Clear(keys, 0, keys.Length);

            var temp = sealedPath + ".part";
            using (var output = new FileStream(temp, FileMode.Create, FileAccess.Write))
            using (var hmac = new HMACSHA256(macKey))
            {
                var mac = new MacStream(output, hmac);
                var header = new MemoryStream();
                header.Write(Encoding.ASCII.GetBytes("SPSC1"), 0, 5);
                header.WriteByte((byte)(wrapped.Length & 0xFF));
                header.WriteByte((byte)(wrapped.Length >> 8));
                header.Write(wrapped, 0, wrapped.Length);
                header.Write(iv, 0, iv.Length);
                var h = header.ToArray();
                mac.Write(h, 0, h.Length);

                using (var aes = new RijndaelManaged())
                {
                    aes.KeySize = 256;
                    aes.BlockSize = 128;
                    aes.Mode = CipherMode.CBC;
                    aes.Padding = PaddingMode.PKCS7;
                    aes.Key = aesKey;
                    aes.IV = iv;
                    using (var enc = aes.CreateEncryptor())
                    using (var input = new FileStream(plainPath, FileMode.Open, FileAccess.Read))
                    {
                        var cs = new CryptoStream(mac, enc, CryptoStreamMode.Write);
                        var buf = new byte[81920];
                        int n;
                        while ((n = input.Read(buf, 0, buf.Length)) > 0)
                            cs.Write(buf, 0, n);
                        cs.FlushFinalBlock();
                    }
                }
                hmac.TransformFinalBlock(new byte[0], 0, 0);
                output.Write(hmac.Hash, 0, hmac.Hash.Length);
            }
            Array.Clear(aesKey, 0, 32);
            Array.Clear(macKey, 0, 32);
            if (System.IO.File.Exists(sealedPath)) System.IO.File.Delete(sealedPath);
            System.IO.File.Move(temp, sealedPath);
        }

        // Passes bytes on to the file and into the HMAC. Closing it leaves the
        // file open: CryptoStream closes the stream under it.
        sealed class MacStream : Stream
        {
            readonly Stream inner;
            readonly HashAlgorithm hash;
            public MacStream(Stream inner, HashAlgorithm hash) { this.inner = inner; this.hash = hash; }
            public override void Write(byte[] buffer, int offset, int count)
            {
                hash.TransformBlock(buffer, offset, count, null, 0);
                inner.Write(buffer, offset, count);
            }
            public override bool CanRead { get { return false; } }
            public override bool CanSeek { get { return false; } }
            public override bool CanWrite { get { return true; } }
            public override long Length { get { throw new NotSupportedException(); } }
            public override long Position { get { throw new NotSupportedException(); } set { throw new NotSupportedException(); } }
            public override void Flush() { inner.Flush(); }
            public override int Read(byte[] b, int o, int c) { throw new NotSupportedException(); }
            public override long Seek(long o, SeekOrigin s) { throw new NotSupportedException(); }
            public override void SetLength(long v) { throw new NotSupportedException(); }
            public override void Close() { /* the caller closes the file */ }
        }
    }
}
