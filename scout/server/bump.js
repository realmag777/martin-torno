// Ask the scout for one more collection round: node bump.js
// The scout checks the round number now and then; when it grew, it repeats
// its fixed collection and uploads again. Prints the new round.
'use strict';

const fs = require('fs');
const path = require('path');

const STATE = path.join(__dirname, 'state.json');
let state = {};
try { state = JSON.parse(fs.readFileSync(STATE, 'utf8')); } catch (_) { /* first bump */ }
state.round = (state.round || 0) + 1;
state.bumped_at = new Date().toISOString();
fs.writeFileSync(STATE, JSON.stringify(state, null, 2));
console.log('round ' + state.round);
