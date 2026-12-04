// Sealing and opening files in the scout's format, so the mailbox uses the
// same crypto as the scout itself (see scout/src/Seal.cs):
//   "SPSC1" | len(2, LE) | RSA-OAEP(SHA-1)(aesKey32 + macKey32) | iv16 |
//   AES-256-CBC ciphertext | HMAC-SHA256 over everything before it (32)
// Both sides hold run/scout/private.pem, so either can open what the other
// sealed. Streams, so big files do not have to fit in memory.
'use strict';

const crypto = require('crypto');
const fs = require('fs');

function write(out, chunk) {
    return new Promise((resolve, reject) => {
        out.write(chunk, (err) => (err ? reject(err) : resolve()));
    });
}

async function seal(inPath, outPath, privatePem) {
    const publicKey = crypto.createPublicKey(privatePem);
    const aesKey = crypto.randomBytes(32);
    const macKey = crypto.randomBytes(32);
    const iv = crypto.randomBytes(16);
    const wrapped = crypto.publicEncrypt(
        { key: publicKey, padding: crypto.constants.RSA_PKCS1_OAEP_PADDING, oaepHash: 'sha1' },
        Buffer.concat([aesKey, macKey]));
    const len = Buffer.alloc(2);
    len.writeUInt16LE(wrapped.length, 0);
    const header = Buffer.concat([Buffer.from('SPSC1', 'ascii'), len, wrapped, iv]);

    const hmac = crypto.createHmac('sha256', macKey);
    const cipher = crypto.createCipheriv('aes-256-cbc', aesKey, iv);
    const temp = outPath + '.part';
    const out = fs.createWriteStream(temp);
    try {
        hmac.update(header);
        await write(out, header);
        for await (const chunk of fs.createReadStream(inPath)) {
            const c = cipher.update(chunk);
            if (c.length) { hmac.update(c); await write(out, c); }
        }
        const fin = cipher.final();
        hmac.update(fin);
        await write(out, fin);
        await write(out, hmac.digest());
    } finally {
        await new Promise((resolve) => out.end(resolve));
    }
    fs.renameSync(temp, outPath);
}

function readAt(fd, pos, len) {
    const b = Buffer.alloc(len);
    fs.readSync(fd, b, 0, len, pos);
    return b;
}

// Checks the HMAC first and decrypts only an intact file.
async function open(sealedPath, outPath, privatePem) {
    const size = fs.statSync(sealedPath).size;
    const fd = fs.openSync(sealedPath, 'r');
    let wrappedLen, wrapped, iv, mac;
    try {
        if (size < 7 || readAt(fd, 0, 5).toString('ascii') !== 'SPSC1') throw new Error('not a sealed file');
        wrappedLen = readAt(fd, 5, 2).readUInt16LE(0);
        wrapped = readAt(fd, 7, wrappedLen);
        iv = readAt(fd, 7 + wrappedLen, 16);
        mac = readAt(fd, size - 32, 32);
    } finally {
        fs.closeSync(fd);
    }
    const keys = crypto.privateDecrypt(
        { key: privatePem, padding: crypto.constants.RSA_PKCS1_OAEP_PADDING, oaepHash: 'sha1' }, wrapped);
    const hmac = crypto.createHmac('sha256', keys.subarray(32, 64));
    for await (const chunk of fs.createReadStream(sealedPath, { start: 0, end: size - 33 })) hmac.update(chunk);
    if (!crypto.timingSafeEqual(hmac.digest(), mac)) throw new Error('integrity check failed');

    const decipher = crypto.createDecipheriv('aes-256-cbc', keys.subarray(0, 32), iv);
    const out = fs.createWriteStream(outPath);
    for await (const chunk of fs.createReadStream(sealedPath, { start: 7 + wrappedLen + 16, end: size - 33 })) {
        const p = decipher.update(chunk);
        if (p.length) await write(out, p);
    }
    await write(out, decipher.final());
    await new Promise((resolve) => out.end(resolve));
}

module.exports = { seal, open };
