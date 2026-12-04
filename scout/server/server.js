// Receiver for the Sparta Gym scout.
//
// The scout on the gym computer sends what it collected (a report and the
// data files of the old programs) here. It also asks, now and then, whether
// another collection round is wanted: the round number only grows when the
// owner bumps it (node bump.js). The scout then repeats the same fixed
// collection; this server never sends it anything to run.
//
// No dependencies: plain Node.js. Settings come from .env next to this file:
//   PORT=9020              port to listen on
//   HOST=0.0.0.0           address to listen on (reached by IP, no domain)
//   UPLOAD_TOKEN=...       secret the scout sends in x-scout-token
//   OWNER_TOKEN=...        secret for listing, downloading and asking for
//                          another round (x-owner-token); different from the
//                          upload token, which is baked into the scout exe
//   MAX_MB=2048            largest accepted upload
//
// Plain HTTP by IP on purpose: old Windows with .NET 3.5 often cannot speak
// current TLS. The scout encrypts what it sends, so the data is not readable
// on the way or on this server.
//
// Deployment: /opt/sparta-scout on the server, pm2 app "sparta-scout"
// (pm2 save), firewall rule for 9020/tcp. .env is created on the server with a
// random token; the only copy elsewhere is run/scout/upload-token.txt.
//
// Endpoints (all under /scout):
//   GET  /scout/health     "ok"
//   GET  /scout/round      { round }              needs x-scout-token
//   POST /scout/upload     body = file            needs x-scout-token,
//                          x-scout-machine, x-scout-name (original file name)
//   GET  /scout/files      [{ path, bytes }]      needs x-owner-token
//   GET  /scout/file?path=<machine>/<name>       needs x-owner-token; the
//                          sealed file as it was uploaded (still encrypted)
//   POST /scout/again      { round }              needs x-owner-token; raises
//                          the round so the scout repeats its collection
// Nothing here can make the scout run anything: it only ever learns a number.
//
// Kit (how a fresh laptop gets the secrets with an 8-digit code):
//   PUT    /scout/kit      JSON from tools/kit.js  needs x-owner-token
//   POST   /scout/kit/get  x-kit-code: <digits>   returns the encrypted kit;
//                          10 wrong codes in a row delete the kit
//   DELETE /scout/kit                             needs x-owner-token
// The kit is encrypted on the owner's computer with a key derived from the
// code; this server keeps only that ciphertext and a scrypt hash of the code.
//
// Mailbox between the two Claude Code sessions (home and gym laptop); the
// files are sealed by tools/mail.js before they arrive here:
//   POST   /scout/mail?to=<home|gym>&name=<file>    needs x-owner-token
//   GET    /scout/mail?to=<home|gym>               list, needs x-owner-token
//   GET    /scout/mail/file?to=..&id=..            needs x-owner-token
//   DELETE /scout/mail?to=..&id=..                 needs x-owner-token

'use strict';

const http = require('http');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const ROOT = __dirname;
const INBOX = path.join(ROOT, 'inbox');
const STATE = path.join(ROOT, 'state.json');

function loadEnv() {
    const env = {};
    try {
        for (const line of fs.readFileSync(path.join(ROOT, '.env'), 'utf8').split(/\r?\n/)) {
            const m = /^\s*([A-Z_][A-Z0-9_]*)\s*=\s*(.*)\s*$/.exec(line);
            if (m) env[m[1]] = m[2];
        }
    } catch (_) { /* no .env: defaults below, uploads refused */ }
    return env;
}

const env = loadEnv();
const PORT = Number(env.PORT || 9020);
const HOST = env.HOST || '127.0.0.1';
const TOKEN = env.UPLOAD_TOKEN || '';
const OWNER = env.OWNER_TOKEN || '';
const MAX_BYTES = Number(env.MAX_MB || 2048) * 1024 * 1024;

fs.mkdirSync(INBOX, { recursive: true });

function round() {
    try { return JSON.parse(fs.readFileSync(STATE, 'utf8')).round || 0; } catch (_) { return 0; }
}

function bumpRound() {
    let state = {};
    try { state = JSON.parse(fs.readFileSync(STATE, 'utf8')); } catch (_) { /* first bump */ }
    state.round = (state.round || 0) + 1;
    state.bumped_at = new Date().toISOString();
    fs.writeFileSync(STATE, JSON.stringify(state, null, 2));
    return state.round;
}

function secretOk(req, header, secret) {
    const sent = Buffer.from(String(req.headers[header] || ''));
    const want = Buffer.from(secret);
    return secret.length >= 32 && sent.length === want.length && crypto.timingSafeEqual(sent, want);
}

function tokenOk(req) { return secretOk(req, 'x-scout-token', TOKEN); }
function ownerOk(req) { return secretOk(req, 'x-owner-token', OWNER); }

// Sealed uploads, as "<machine>/<file>" paths.
function listFiles() {
    const out = [];
    for (const machine of fs.readdirSync(INBOX, { withFileTypes: true })) {
        if (!machine.isDirectory()) continue;
        for (const f of fs.readdirSync(path.join(INBOX, machine.name), { withFileTypes: true })) {
            if (f.isFile() && f.name.endsWith('.spsc')) {
                const bytes = fs.statSync(path.join(INBOX, machine.name, f.name)).size;
                out.push({ path: machine.name + '/' + f.name, bytes });
            }
        }
    }
    return out.sort((a, b) => (a.path < b.path ? -1 : 1));
}

// Only "<machine>/<file>.spsc" made of the same safe characters the upload
// produces; anything else (.., slashes, other files) is refused.
function inboxFile(rel) {
    const parts = String(rel || '').split('/');
    if (parts.length !== 2) return null;
    if (parts.some((p) => !p || p !== clean(p, 200))) return null;
    if (!parts[1].endsWith('.spsc')) return null;
    const full = path.join(INBOX, parts[0], parts[1]);
    if (!full.startsWith(INBOX + path.sep) || !fs.existsSync(full) || !fs.statSync(full).isFile()) return null;
    return full;
}

// ------------------------------------------------------------------ kit

const KIT = path.join(ROOT, 'kit.json');
const KIT_MAX_FAILS = 10;

function scrypt(code, salt) {
    return crypto.scryptSync(String(code), Buffer.from(salt, 'base64'), 32, { N: 1 << 15, r: 8, p: 1, maxmem: 64 * 1024 * 1024 });
}

function readBody(req, limit) {
    return new Promise((resolve, reject) => {
        const chunks = [];
        let size = 0;
        req.on('data', (c) => {
            size += c.length;
            if (size > limit) { reject(new Error('too large')); req.destroy(); return; }
            chunks.push(c);
        });
        req.on('end', () => resolve(Buffer.concat(chunks)));
        req.on('error', reject);
    });
}

async function kitPut(req, res) {
    const kit = JSON.parse((await readBody(req, 1024 * 1024)).toString('utf8'));
    for (const k of ['codeSalt', 'codeHash', 'keySalt', 'iv', 'tag', 'data'])
        if (typeof kit[k] !== 'string') return send(res, 400, { ok: false, error: 'missing ' + k });
    kit.fails = 0;
    fs.writeFileSync(KIT, JSON.stringify(kit), { mode: 0o600 });
    log({ event: 'kit_put' });
    send(res, 200, { ok: true });
}

function kitGet(req, res) {
    if (!fs.existsSync(KIT)) return send(res, 404, { ok: false, error: 'no kit' });
    const kit = JSON.parse(fs.readFileSync(KIT, 'utf8'));
    const code = String(req.headers['x-kit-code'] || '').replace(/\D/g, '');
    const ip = req.headers['x-forwarded-for'] || req.socket.remoteAddress;
    const want = Buffer.from(kit.codeHash, 'base64');
    if (code.length >= 6 && crypto.timingSafeEqual(scrypt(code, kit.codeSalt), want)) {
        kit.fails = 0;
        fs.writeFileSync(KIT, JSON.stringify(kit), { mode: 0o600 });
        log({ event: 'kit_get', ip });
        const { keySalt, iv, tag, data } = kit;
        return send(res, 200, { keySalt, iv, tag, data });
    }
    kit.fails = (kit.fails || 0) + 1;
    if (kit.fails >= KIT_MAX_FAILS) {
        fs.rmSync(KIT, { force: true });
        log({ event: 'kit_deleted_after_wrong_codes', ip });
        return send(res, 403, { ok: false, error: 'wrong code; the kit was deleted after ' + KIT_MAX_FAILS + ' wrong codes' });
    }
    fs.writeFileSync(KIT, JSON.stringify(kit), { mode: 0o600 });
    log({ event: 'kit_wrong_code', ip, fails: kit.fails });
    send(res, 403, { ok: false, error: 'wrong code', left: KIT_MAX_FAILS - kit.fails });
}

// -------------------------------------------------------------- mailbox

const MAIL = path.join(ROOT, 'mail');
const BOXES = ['home', 'gym'];

function box(to) { return BOXES.includes(to) ? path.join(MAIL, to) : null; }

function mailList(to) {
    const dir = box(to);
    if (!dir || !fs.existsSync(dir)) return [];
    return fs.readdirSync(dir).filter((n) => !n.endsWith('.part')).sort()
        .map((id) => ({ id, bytes: fs.statSync(path.join(dir, id)).size }));
}

function mailPath(to, id) {
    const dir = box(to);
    if (!dir || !id || id !== clean(id, 200) || id.endsWith('.part')) return null;
    const full = path.join(dir, id);
    return fs.existsSync(full) && fs.statSync(full).isFile() ? full : null;
}

function mailPost(req, res, to, name) {
    const dir = box(to);
    if (!dir) return send(res, 400, { ok: false, error: 'to must be home or gym' });
    fs.mkdirSync(dir, { recursive: true });
    const id = stamp() + '_' + crypto.randomBytes(3).toString('hex') + '_' + clean(name, 120);
    const temp = path.join(dir, id + '.part');
    const out = fs.createWriteStream(temp);
    let bytes = 0;
    let failed = false;
    req.on('data', (c) => {
        bytes += c.length;
        if (bytes > MAX_BYTES && !failed) {
            failed = true;
            req.unpipe(out);
            out.destroy();
            out.once('close', () => fs.rm(temp, { force: true }, () => {}));
            send(res, 413, { ok: false, error: 'too large' });
            req.destroy();
        }
    });
    req.pipe(out);
    out.on('finish', () => {
        if (failed) return;
        fs.renameSync(temp, path.join(dir, id));
        log({ event: 'mail', to, id, bytes });
        send(res, 200, { ok: true, id, bytes });
    });
}

function download(req, res, rel) {
    const full = inboxFile(rel);
    if (!full) return send(res, 404, 'not found');
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': fs.statSync(full).size });
    fs.createReadStream(full).pipe(res);
    log({ event: 'download', file: rel, ip: req.headers['x-forwarded-for'] || req.socket.remoteAddress });
}

// File and machine names arrive from outside: keep letters, digits, dot, dash.
function clean(text, max) {
    return String(text || '').replace(/[^A-Za-z0-9._-]+/g, '_').replace(/^[._]+/, '').slice(0, max) || 'x';
}

function stamp() {
    return new Date().toISOString().replace(/[-:]/g, '').replace(/\..+/, '').replace('T', '-');
}

function send(res, code, body) {
    const text = typeof body === 'string' ? body : JSON.stringify(body);
    res.writeHead(code, { 'Content-Type': typeof body === 'string' ? 'text/plain' : 'application/json' });
    res.end(text);
}

function log(entry) {
    fs.appendFileSync(path.join(INBOX, 'log.jsonl'), JSON.stringify({ at: new Date().toISOString(), ...entry }) + '\n');
}

function upload(req, res) {
    const machine = clean(req.headers['x-scout-machine'], 40);
    const name = clean(req.headers['x-scout-name'], 120);
    const dir = path.join(INBOX, machine);
    fs.mkdirSync(dir, { recursive: true });
    const final = path.join(dir, stamp() + '_' + name);
    const temp = final + '.part';
    const out = fs.createWriteStream(temp);
    const hash = crypto.createHash('sha256');
    let bytes = 0;
    let failed = false;

    const fail = (code, why) => {
        if (failed) return;
        failed = true;
        req.unpipe(out);
        // Remove the partial file only once the stream has let go of it.
        const drop = () => fs.rm(temp, { force: true }, () => {});
        if (out.closed) drop(); else out.once('close', drop);
        out.destroy();
        log({ event: 'upload_failed', machine, name, bytes, why });
        send(res, code, { ok: false, error: why });
        req.destroy();
    };

    req.on('data', (chunk) => {
        bytes += chunk.length;
        if (bytes > MAX_BYTES) return fail(413, 'too large');
        hash.update(chunk);
    });
    req.on('error', () => fail(400, 'connection broken'));
    req.pipe(out);
    out.on('error', () => fail(500, 'cannot write'));
    out.on('finish', () => {
        if (failed) return;
        fs.renameSync(temp, final);
        const sha256 = hash.digest('hex');
        log({ event: 'upload', machine, name, bytes, sha256, file: path.relative(ROOT, final) });
        send(res, 200, { ok: true, bytes, sha256 });
    });
}

const server = http.createServer((req, res) => {
    const [url, query] = req.url.split('?');
    const q = new URLSearchParams(query || '');
    if (req.method === 'GET' && url === '/scout/health') return send(res, 200, 'ok');
    if (!url.startsWith('/scout/')) return send(res, 404, 'not found');
    if (req.method === 'POST' && url === '/scout/kit/get') return kitGet(req, res);
    if (url === '/scout/kit' || url === '/scout/mail' || url === '/scout/mail/file') {
        if (!ownerOk(req)) {
            log({ event: 'refused', url, ip: req.headers['x-forwarded-for'] || req.socket.remoteAddress });
            return send(res, 403, { ok: false, error: 'forbidden' });
        }
        if (url === '/scout/kit' && req.method === 'PUT') {
            return kitPut(req, res).catch((e) => send(res, 400, { ok: false, error: e.message }));
        }
        if (url === '/scout/kit' && req.method === 'DELETE') {
            fs.rmSync(KIT, { force: true });
            log({ event: 'kit_removed' });
            return send(res, 200, { ok: true });
        }
        const to = q.get('to');
        if (url !== '/scout/kit' && !box(to)) return send(res, 400, { ok: false, error: 'to must be home or gym' });
        if (url === '/scout/mail' && req.method === 'POST') return mailPost(req, res, to, q.get('name'));
        if (url === '/scout/mail' && req.method === 'GET') return send(res, 200, mailList(to));
        if (url === '/scout/mail/file' && req.method === 'GET') {
            const full = mailPath(to, q.get('id'));
            if (!full) return send(res, 404, 'not found');
            res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': fs.statSync(full).size });
            return fs.createReadStream(full).pipe(res);
        }
        if (url === '/scout/mail' && req.method === 'DELETE') {
            const full = mailPath(to, q.get('id'));
            if (!full) return send(res, 404, 'not found');
            fs.rmSync(full);
            return send(res, 200, { ok: true });
        }
        return send(res, 404, 'not found');
    }
    if (url === '/scout/files' || url === '/scout/file' || url === '/scout/again') {
        if (!ownerOk(req)) {
            log({ event: 'refused', url, ip: req.headers['x-forwarded-for'] || req.socket.remoteAddress });
            return send(res, 403, { ok: false, error: 'forbidden' });
        }
        if (req.method === 'GET' && url === '/scout/files') return send(res, 200, listFiles());
        if (req.method === 'GET' && url === '/scout/file') return download(req, res, new URLSearchParams(query || '').get('path'));
        if (req.method === 'POST' && url === '/scout/again') {
            const r = bumpRound();
            log({ event: 'again', round: r });
            return send(res, 200, { round: r });
        }
        return send(res, 404, 'not found');
    }
    if (!tokenOk(req)) {
        log({ event: 'refused', url, ip: req.headers['x-forwarded-for'] || req.socket.remoteAddress });
        return send(res, 403, { ok: false, error: 'forbidden' });
    }
    if (req.method === 'GET' && url === '/scout/round') return send(res, 200, { round: round() });
    if (req.method === 'POST' && url === '/scout/upload') return upload(req, res);
    send(res, 404, 'not found');
});

server.requestTimeout = 0; // big uploads over slow lines must not be cut
server.listen(PORT, HOST, () => {
    console.log(`sparta-scout receiver on http://${HOST}:${PORT}`
        + ` (upload token ${TOKEN.length >= 32 ? 'set' : 'MISSING: uploads refused'},`
        + ` owner token ${OWNER.length >= 32 ? 'set' : 'MISSING: downloads refused'})`);
});
