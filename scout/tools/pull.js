// Brings the scout's uploads to this computer and opens them.
//
//   node scout/tools/pull.js                 fetch new files from the receiver
//   node scout/tools/pull.js --again         ask the scout for one more collection
//   node scout/tools/pull.js --local <dir>   take *.spsc from a folder instead (tests)
//
// Each sealed file is checked (HMAC) before anything is decrypted, then
// decrypted with run/scout/private.pem and unpacked into
//   run/import/scout/<machine>/<file name>/
// Sealed copies are kept in run/scout/inbox/. Everything stays under run/,
// which git ignores: these are real client data.
//
// Where the receiver is comes from run/scout/config.json (not in git).
// Two ways in, the first one wins:
//   { "server": "http://<server>:9020", "ownerToken": "<OWNER_TOKEN>" }
//       plain HTTP to the receiver's owner endpoints; no server login at all.
//       This is what a machine other than the server owner's should use.
//   { "sshHost": "root@<server>", "sshKey": "<path to the SSH private key>",
//     "remoteDir": "/opt/sparta-scout" }
//       SSH to the server (the owner's own computer only).
'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const REPO = path.resolve(__dirname, '../..');
const KEY = path.join(REPO, 'run/scout/private.pem');
const INBOX = path.join(REPO, 'run/scout/inbox');
const OPENED = path.join(REPO, 'run/import/scout');
const CONFIG_FILE = path.join(REPO, 'run/scout/config.json');
const CONFIG = fs.existsSync(CONFIG_FILE) ? JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8')) : {};
const HOST = CONFIG.sshHost;
const REMOTE_DIR = CONFIG.remoteDir || '/opt/sparta-scout';
const REMOTE = REMOTE_DIR + '/inbox';
const SSH_KEY = CONFIG.sshKey;
const SERVER = (CONFIG.server || '').replace(/\/+$/, '');
const OWNER_TOKEN = CONFIG.ownerToken || '';
const USE_HTTP = Boolean(SERVER && OWNER_TOKEN);
const OSSH = path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'OpenSSH');
const SSH_OPTS = ['-o', 'BatchMode=yes', '-o', 'ConnectTimeout=15'].concat(SSH_KEY ? ['-i', SSH_KEY] : []);

function needHost() {
    if (!HOST) {
        console.error('Missing run/scout/config.json with server + ownerToken (or sshHost): see the comment at the top.');
        process.exit(2);
    }
}

async function owner(pathAndQuery, method) {
    let res;
    try {
        res = await fetch(SERVER + pathAndQuery, { method: method || 'GET', headers: { 'x-owner-token': OWNER_TOKEN } });
    } catch (e) {
        console.error('Cannot reach ' + SERVER + ': ' + e.message);
        process.exit(2);
    }
    if (res.status === 403) {
        console.error('The receiver refused the owner token (run/scout/config.json, ownerToken).');
        process.exit(2);
    }
    if (!res.ok) throw new Error(pathAndQuery + ': HTTP ' + res.status);
    return res;
}

async function fetchHttp() {
    const list = await (await owner('/scout/files')).json();
    let fetched = 0;
    for (const { path: rel, bytes } of list) {
        const local = path.join(INBOX, ...rel.split('/'));
        if (fs.existsSync(local) && fs.statSync(local).size === bytes) continue;
        fs.mkdirSync(path.dirname(local), { recursive: true });
        const body = Buffer.from(await (await owner('/scout/file?path=' + encodeURIComponent(rel))).arrayBuffer());
        if (body.length !== bytes) throw new Error(rel + ': got ' + body.length + ' of ' + bytes + ' bytes');
        fs.writeFileSync(local, body);
        fetched++;
        console.log('fetched ' + rel + ' (' + bytes + ' bytes)');
    }
    return fetched;
}

function fetchRemote() {
    needHost();
    let list;
    try {
        list = execFileSync(path.join(OSSH, 'ssh.exe'),
            [...SSH_OPTS, HOST, `cd ${REMOTE} && find . -name '*.spsc' -type f -printf '%P\\t%s\\n'`],
            { encoding: 'utf8' });
    } catch (e) {
        console.error('No SSH access to ' + HOST + '. Load the key into ssh-agent first (admin PowerShell): Start-Service ssh-agent; ssh-add <key file>');
        process.exit(2);
    }
    let fetched = 0;
    for (const line of list.split('\n')) {
        const [rel, size] = line.trim().split('\t');
        if (!rel) continue;
        const local = path.join(INBOX, rel);
        if (fs.existsSync(local) && fs.statSync(local).size === Number(size)) continue;
        fs.mkdirSync(path.dirname(local), { recursive: true });
        execFileSync(path.join(OSSH, 'scp.exe'), ['-q', ...SSH_OPTS, `${HOST}:${REMOTE}/${rel}`, local]);
        fetched++;
        console.log('fetched ' + rel + ' (' + size + ' bytes)');
    }
    return fetched;
}

function readAt(fd, pos, len) {
    const b = Buffer.alloc(len);
    fs.readSync(fd, b, 0, len, pos);
    return b;
}

// Returns the path of the decrypted zip.
async function open(sealed, outZip, privateKey) {
    const size = fs.statSync(sealed).size;
    const fd = fs.openSync(sealed, 'r');
    let wrappedLen, wrapped, iv, mac;
    try {
        if (readAt(fd, 0, 5).toString('ascii') !== 'SPSC1') throw new Error('not a scout file');
        wrappedLen = readAt(fd, 5, 2).readUInt16LE(0);
        wrapped = readAt(fd, 7, wrappedLen);
        iv = readAt(fd, 7 + wrappedLen, 16);
        mac = readAt(fd, size - 32, 32);
    } finally {
        fs.closeSync(fd);
    }
    const keys = crypto.privateDecrypt(
        { key: privateKey, padding: crypto.constants.RSA_PKCS1_OAEP_PADDING, oaepHash: 'sha1' }, wrapped);
    const aesKey = keys.subarray(0, 32);
    const macKey = keys.subarray(32, 64);
    const bodyStart = 7 + wrappedLen + 16;

    // Check first, decrypt after: a damaged or forged file is never opened.
    const hmac = crypto.createHmac('sha256', macKey);
    for await (const chunk of fs.createReadStream(sealed, { start: 0, end: size - 33 })) hmac.update(chunk);
    if (!crypto.timingSafeEqual(hmac.digest(), mac)) throw new Error('integrity check failed');

    const decipher = crypto.createDecipheriv('aes-256-cbc', aesKey, iv);
    const out = fs.createWriteStream(outZip);
    await new Promise((resolve, reject) => {
        fs.createReadStream(sealed, { start: bodyStart, end: size - 33 })
            .on('error', reject)
            .pipe(decipher).on('error', reject)
            .pipe(out).on('error', reject).on('finish', resolve);
    });
    return outZip;
}

function unzip(zipPath, dir) {
    fs.mkdirSync(dir, { recursive: true });
    const seven = 'C:\\Program Files\\7-Zip\\7z.exe';
    if (fs.existsSync(seven)) {
        execFileSync(seven, ['x', '-y', '-bso0', '-bsp0', '-o' + dir, zipPath]);
    } else {
        execFileSync('powershell.exe', ['-NoProfile', '-Command',
            `Expand-Archive -LiteralPath '${zipPath}' -DestinationPath '${dir}' -Force`]);
    }
}

(async () => {
    if (process.argv.includes('--again') && USE_HTTP) {
        const { round } = await (await owner('/scout/again', 'POST')).json();
        console.log('round ' + round + ': the scout will collect again within ~3 minutes, then run pull.js');
        return;
    }
    if (process.argv.includes('--again')) {
        needHost();
        // The scout sees the round grow within a few minutes and repeats its collection.
        const out = execFileSync(path.join(OSSH, 'ssh.exe'), [...SSH_OPTS, HOST, 'node ' + REMOTE_DIR + '/bump.js'], { encoding: 'utf8' });
        console.log(out.trim() + ': the scout will collect again within ~3 minutes, then run pull.js');
        return;
    }
    const localDir = process.argv.indexOf('--local') >= 0 ? process.argv[process.argv.indexOf('--local') + 1] : null;
    const privateKey = fs.readFileSync(KEY, 'utf8');
    const source = localDir || INBOX;
    if (!localDir) {
        if (USE_HTTP) await fetchHttp(); else fetchRemote();
    }

    const files = [];
    const walk = (d) => {
        if (!fs.existsSync(d)) return;
        for (const e of fs.readdirSync(d, { withFileTypes: true })) {
            const p = path.join(d, e.name);
            if (e.isDirectory()) walk(p); else if (e.name.endsWith('.spsc')) files.push(p);
        }
    };
    walk(source);

    let opened = 0;
    for (const sealed of files.sort()) {
        const machine = path.basename(path.dirname(sealed)) === path.basename(source)
            ? 'unknown' : path.basename(path.dirname(sealed));
        const base = path.basename(sealed, '.spsc');
        const target = path.join(OPENED, machine, base);
        if (fs.existsSync(target)) continue;
        const zipPath = target + '.zip';
        fs.mkdirSync(path.dirname(zipPath), { recursive: true });
        try {
            await open(sealed, zipPath, privateKey);
            unzip(zipPath, target);
            fs.rmSync(zipPath);
            opened++;
            console.log('opened ' + path.relative(REPO, target));
        } catch (e) {
            fs.rmSync(zipPath, { force: true });
            console.error('FAILED ' + sealed + ': ' + e.message);
            process.exitCode = 1;
        }
    }
    console.log(opened + ' opened, ' + files.length + ' sealed file(s) in total');
})();
