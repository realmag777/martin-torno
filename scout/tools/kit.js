// Gets the secrets onto a new computer with an 8-digit code, so nothing has
// to travel on a USB stick.
//
// On the owner's computer (which has run/scout/ filled in):
//   node scout/tools/kit.js publish   encrypt the kit with a new code, upload it,
//                                     print the code (also kept in run/handoff/KIT-CODE.txt)
//   node scout/tools/kit.js code      show the code again
//   node scout/tools/kit.js remove    delete the kit from the service
//
// On the new computer, in a clone of the repository:
//   node scout/tools/kit.js get http://<server>:9020 <code>
//                                     writes run/scout/ (config, tokens, keys)
//
// The kit holds the service address, the owner token, the upload token and
// the scout key pair. It does not hold the database key or any server login.
// It is encrypted here with AES-256-GCM under a key derived from the code
// (scrypt); the service stores only that and a separate hash of the code,
// and deletes the kit after 10 wrong codes.
'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { REPO, DIR, CONFIG_FILE, config, need, call } = require('./common');

const CODE_FILE = path.join(REPO, 'run', 'handoff', 'KIT-CODE.txt');

function scrypt(code, salt) {
    return crypto.scryptSync(String(code), salt, 32, { N: 1 << 15, r: 8, p: 1, maxmem: 64 * 1024 * 1024 });
}

async function publish() {
    const cfg = config();
    need(cfg, 'server', 'ownerToken');
    const read = (f) => fs.readFileSync(path.join(DIR, f), 'utf8').trim();
    const kit = {
        server: cfg.server,
        ownerToken: cfg.ownerToken,
        uploadToken: read('upload-token.txt'),
        publicXml: read('public.xml'),
        privatePem: read('private.pem'),
    };
    // 8 digits, the first one never 0 so the code is always 8 characters long
    const code = String(crypto.randomInt(10000000, 100000000));
    const codeSalt = crypto.randomBytes(16);
    const keySalt = crypto.randomBytes(16);
    const iv = crypto.randomBytes(12);
    const cipher = crypto.createCipheriv('aes-256-gcm', scrypt(code, keySalt), iv);
    const data = Buffer.concat([cipher.update(JSON.stringify(kit), 'utf8'), cipher.final()]);
    const body = JSON.stringify({
        codeSalt: codeSalt.toString('base64'),
        codeHash: scrypt(code, codeSalt).toString('base64'),
        keySalt: keySalt.toString('base64'),
        iv: iv.toString('base64'),
        tag: cipher.getAuthTag().toString('base64'),
        data: data.toString('base64'),
    });
    await call(cfg, 'PUT', '/scout/kit', body);
    fs.mkdirSync(path.dirname(CODE_FILE), { recursive: true });
    fs.writeFileSync(CODE_FILE, 'server: ' + cfg.server + '\ncode:   ' + code + '\npublished: ' + new Date().toISOString() + '\n');
    console.log('Kit published.\n  server: ' + cfg.server + '\n  code:   ' + code
        + '\nOn the new computer: node scout/tools/kit.js get ' + cfg.server + ' ' + code);
}

async function get(server, code) {
    if (!server || !code) {
        console.error('Usage: node scout/tools/kit.js get http://<server>:9020 <code>');
        process.exit(2);
    }
    if (fs.existsSync(path.join(DIR, 'private.pem')) && !process.argv.includes('--force')) {
        console.error('run/scout/private.pem already exists here; add --force to replace it.');
        process.exit(2);
    }
    server = server.replace(/\/+$/, '');
    let res;
    try {
        res = await fetch(server + '/scout/kit/get', { method: 'POST', headers: { 'x-kit-code': String(code) } });
    } catch (e) {
        console.error('Cannot reach ' + server + ': ' + e.message);
        process.exit(2);
    }
    const answer = await res.json().catch(() => ({}));
    if (!res.ok) {
        console.error('The service said: ' + (answer.error || 'HTTP ' + res.status)
            + (answer.left !== undefined ? ' (' + answer.left + ' tries left)' : ''));
        process.exit(2);
    }
    const decipher = crypto.createDecipheriv('aes-256-gcm',
        scrypt(String(code), Buffer.from(answer.keySalt, 'base64')), Buffer.from(answer.iv, 'base64'));
    decipher.setAuthTag(Buffer.from(answer.tag, 'base64'));
    const kit = JSON.parse(Buffer.concat([decipher.update(Buffer.from(answer.data, 'base64')), decipher.final()]).toString('utf8'));

    fs.mkdirSync(DIR, { recursive: true });
    fs.writeFileSync(CONFIG_FILE, JSON.stringify({ server: kit.server, ownerToken: kit.ownerToken, role: 'gym' }, null, 2) + '\n');
    fs.writeFileSync(path.join(DIR, 'upload-token.txt'), kit.uploadToken + '\n');
    fs.writeFileSync(path.join(DIR, 'public.xml'), kit.publicXml);
    fs.writeFileSync(path.join(DIR, 'private.pem'), kit.privatePem + '\n', { mode: 0o600 });
    console.log('Kit unpacked into run/scout/ (config.json with role "gym", upload-token.txt, public.xml, private.pem).'
        + '\nThese files are ignored by git; never commit or share them.');
}

async function remove() {
    const cfg = config();
    need(cfg, 'server', 'ownerToken');
    await call(cfg, 'DELETE', '/scout/kit');
    console.log('Kit removed from the service.');
}

(async () => {
    const [cmd, a, b] = process.argv.slice(2);
    if (cmd === 'publish') return publish();
    if (cmd === 'get') return get(a, b);
    if (cmd === 'remove') return remove();
    if (cmd === 'code') {
        console.log(fs.existsSync(CODE_FILE) ? fs.readFileSync(CODE_FILE, 'utf8').trim() : 'No kit published from this computer yet.');
        return;
    }
    console.log('Usage: node scout/tools/kit.js publish | code | remove | get <server> <code>');
})().catch((e) => { console.error('FAILED: ' + e.message); process.exit(1); });
