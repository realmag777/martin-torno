// Shared bits of the scout tools: the local config in run/scout/ and calls
// to the exchange service with the owner token.
'use strict';

const fs = require('fs');
const path = require('path');

const REPO = path.resolve(__dirname, '../..');
const DIR = path.join(REPO, 'run', 'scout');
const CONFIG_FILE = path.join(DIR, 'config.json');

function config() {
    return fs.existsSync(CONFIG_FILE) ? JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8')) : {};
}

function need(cfg, ...keys) {
    for (const k of keys) {
        if (!cfg[k]) {
            console.error('run/scout/config.json has no "' + k + '". On a new computer run first:'
                + '  node scout/tools/kit.js get <server> <code>');
            process.exit(2);
        }
    }
}

function privateKey() {
    const p = path.join(DIR, 'private.pem');
    if (!fs.existsSync(p)) {
        console.error('Missing run/scout/private.pem. On a new computer run: node scout/tools/kit.js get <server> <code>');
        process.exit(2);
    }
    return fs.readFileSync(p, 'utf8');
}

async function call(cfg, method, pathAndQuery, body) {
    const server = String(cfg.server).replace(/\/+$/, '');
    let res;
    try {
        res = await fetch(server + pathAndQuery, {
            method,
            headers: { 'x-owner-token': cfg.ownerToken, 'Content-Type': 'application/octet-stream' },
            body,
            duplex: body && typeof body.pipe === 'function' ? 'half' : undefined,
        });
    } catch (e) {
        console.error('Cannot reach ' + server + ': ' + e.message);
        process.exit(2);
    }
    if (res.status === 403) {
        console.error('The service refused the owner token in run/scout/config.json.');
        process.exit(2);
    }
    if (!res.ok) throw new Error(method + ' ' + pathAndQuery + ': HTTP ' + res.status);
    return res;
}

module.exports = { REPO, DIR, CONFIG_FILE, config, need, privateKey, call };
