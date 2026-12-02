// Creates the key pair that protects what the scout sends.
//   node scout/tools/keygen.js
// The public half goes into the scout at build time (run/scout/public.xml,
// in the XML form .NET reads). The private half stays on this computer only
// (run/scout/private.pem); without it nothing the scout sent can be read, so
// an existing private key is never overwritten.
'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');

const dir = path.resolve(__dirname, '../../run/scout');
const priv = path.join(dir, 'private.pem');
const pub = path.join(dir, 'public.xml');

if (fs.existsSync(priv)) {
    console.log('private key already exists, kept: ' + priv);
    process.exit(0);
}
fs.mkdirSync(dir, { recursive: true });
const { publicKey, privateKey } = crypto.generateKeyPairSync('rsa', { modulusLength: 2048 });
const jwk = publicKey.export({ format: 'jwk' });
const b64 = (s) => Buffer.from(s, 'base64url').toString('base64');
fs.writeFileSync(priv, privateKey.export({ type: 'pkcs8', format: 'pem' }), { mode: 0o600 });
fs.writeFileSync(pub, '<RSAKeyValue><Modulus>' + b64(jwk.n) + '</Modulus><Exponent>' + b64(jwk.e) + '</Exponent></RSAKeyValue>');
console.log('written: ' + priv + '\nwritten: ' + pub);
