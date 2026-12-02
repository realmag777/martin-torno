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
const MAX_BYTES = Number(env.MAX_MB || 2048) * 1024 * 1024;

fs.mkdirSync(INBOX, { recursive: true });

function round() {
    try { return JSON.parse(fs.readFileSync(STATE, 'utf8')).round || 0; } catch (_) { return 0; }
}

function tokenOk(req) {
    const sent = Buffer.from(String(req.headers['x-scout-token'] || ''));
    const want = Buffer.from(TOKEN);
    return TOKEN.length >= 32 && sent.length === want.length && crypto.timingSafeEqual(sent, want);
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
    const url = req.url.split('?')[0];
    if (req.method === 'GET' && url === '/scout/health') return send(res, 200, 'ok');
    if (!url.startsWith('/scout/')) return send(res, 404, 'not found');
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
    console.log(`sparta-scout receiver on http://${HOST}:${PORT} (token ${TOKEN.length >= 32 ? 'set' : 'MISSING: uploads refused'})`);
});
