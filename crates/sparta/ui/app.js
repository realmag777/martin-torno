'use strict';

/* ======================================================================
 * Sparta Gym interface. Plain JavaScript, no libraries, works offline.
 * Sections: helpers, API, top bar, member list, member card, payment
 * grid, statistics, settings, photos and documents, keyboard.
 * ====================================================================== */

const S = {
  boot: null,
  dict: {},
  months: [],
  monthsLong: [],
  overview: null,
  members: [],
  visible: [],
  filter: 'todos',
  query: '',
  cursor: -1,
  catalogs: null,
  cur: null, // the open member: { id, view, snapshot, year, grids, pending }
  statsOpen: false,
  modals: [],
};

// ---------------------------------------------------------------- helpers

function t(key, args) {
  let text = Object.prototype.hasOwnProperty.call(S.dict, key) ? S.dict[key] : key;
  if (args) {
    for (const name of Object.keys(args)) text = text.split('{' + name + '}').join(String(args[name]));
  }
  return text;
}

// Build a DOM element: h('div', {class: 'x', onclick: fn}, child, 'text').
function h(tag, props, ...children) {
  const el = document.createElement(tag);
  if (props) {
    for (const key of Object.keys(props)) {
      const value = props[key];
      if (value === null || value === undefined || value === false) continue;
      if (key === 'class') el.className = value;
      else if (key === 'text') el.textContent = value;
      else if (key === 'dataset') Object.assign(el.dataset, value);
      else if (key.startsWith('on')) el.addEventListener(key.slice(2), value);
      else if (key === 'value') el.value = value;
      else if (key === 'checked') el.checked = Boolean(value);
      else el.setAttribute(key, value === true ? '' : value);
    }
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    el.append(child.nodeType ? child : document.createTextNode(String(child)));
  }
  return el;
}

const $ = (id) => document.getElementById(id);

// Replace the children of an element. Like h(): arrays are flattened and
// null / undefined / false are skipped, so conditional parts can be written
// inline.
function setChildren(el, ...children) {
  el.replaceChildren(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
}

let moneyFormat = null;
let moneyFormatShort = null;
function money(cents) {
  return moneyFormat.format((cents || 0) / 100);
}
function moneyShort(cents) {
  return moneyFormatShort.format(Math.round((cents || 0) / 100));
}
// "35", "35,5", "35.50" -> cents; empty -> 0; invalid -> null.
function parseMoney(text) {
  const clean = String(text).trim().replace(/[€\s]/g, '').replace(',', '.');
  if (clean === '') return 0;
  if (!/^\d{1,6}(\.\d{0,2})?$/.test(clean)) return null;
  return Math.round(parseFloat(clean) * 100);
}
function plainAmount(cents) {
  if (!cents) return '';
  return (cents / 100).toFixed(2).replace('.', ',').replace(/,00$/, '');
}
function amountCell(cents) {
  if (!cents) return '';
  return (cents / 100).toFixed(2).replace('.', ',');
}

function normalize(text) {
  return String(text || '').toLowerCase().normalize('NFD').replace(/[̀-ͯ]/g, '');
}

function fullName(m) {
  const parts = [m.apellidos, m.nombre].filter(Boolean);
  return parts.length === 2 ? parts[0] + ', ' + parts[1] : (parts[0] || '');
}

function formatDate(iso) {
  if (!iso) return '';
  const [y, m, d] = iso.slice(0, 10).split('-');
  return d + '/' + m + '/' + y + (iso.length > 10 ? ' ' + iso.slice(11, 16) : '');
}

function ageFrom(iso) {
  if (!iso) return '';
  const born = new Date(iso + 'T00:00:00');
  if (isNaN(born)) return '';
  const now = new Date(S.boot.today + 'T00:00:00');
  let age = now.getFullYear() - born.getFullYear();
  const before = now.getMonth() < born.getMonth() ||
    (now.getMonth() === born.getMonth() && now.getDate() < born.getDate());
  if (before) age -= 1;
  return age >= 0 && age < 130 ? String(age) : '';
}

let toastTimer = null;
function toast(text, isError) {
  const el = $('toast');
  el.textContent = text;
  el.className = 'toast' + (isError ? ' error' : '');
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, isError ? 6000 : 2200);
}

// -------------------------------------------------------------------- API

async function api(method, url, body, raw) {
  const options = { method, headers: {} };
  if (raw) {
    options.body = raw;
    options.headers['Content-Type'] = raw.type || 'application/octet-stream';
  } else if (body !== undefined) {
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(body);
  }
  let response;
  try {
    response = await fetch(url, options);
  } catch (err) {
    throw new Error(t('app.connection_lost'));
  }
  const data = await response.json().catch(() => ({}));
  // An error text may be a dictionary key (see ApiError on the server).
  if (!response.ok) throw new Error(data.error ? t(data.error) : 'HTTP ' + response.status);
  return data;
}

function showError(err) {
  toast(String((err && err.message) || err), true);
}

// ----------------------------------------------------------------- modals

function openModal({ title, body, buttons, wide, onClose }) {
  const back = h('div', { class: 'modal-back' });
  const close = (result) => {
    back.remove();
    S.modals = S.modals.filter((m) => m.back !== back);
    if (onClose) onClose(result);
  };
  const foot = (buttons || []).map((b) =>
    h('button', {
      class: 'btn' + (b.primary ? ' primary' : '') + (b.danger ? ' danger' : ''),
      type: 'button',
      onclick: () => { if (!b.keepOpen) close(b.value); if (b.onclick) b.onclick(close); },
    }, b.label));
  const modal = h('div', { class: 'modal' + (wide ? ' wide' : ''), role: 'dialog', 'aria-modal': 'true' },
    h('div', { class: 'modal-head' },
      h('h2', null, title),
      h('button', { class: 'modal-x', type: 'button', 'aria-label': t('app.close'), onclick: () => close(null) }, '×')),
    h('div', { class: 'modal-body' }, body),
    foot.length ? h('div', { class: 'modal-foot' }, foot) : null);
  back.append(modal);
  back.addEventListener('mousedown', (e) => { if (e.target === back) close(null); });
  $('modalRoot').append(back);
  S.modals.push({ back, close });
  const focusable = modal.querySelector('.modal-body input, .modal-body button, .modal-foot .primary, .modal-foot button');
  if (focusable) focusable.focus();
  return close;
}

function confirmModal(title, text, yesLabel) {
  return new Promise((resolve) => {
    openModal({
      title,
      body: h('p', null, text),
      buttons: [
        { label: t('app.cancel'), value: false },
        { label: yesLabel || t('app.ok'), value: true, primary: true },
      ],
      onClose: (result) => resolve(result === true),
    });
  });
}

// ---------------------------------------------------------------- top bar

function renderFigures() {
  const f = S.overview.figures;
  const items = [
    ['top.socios_activos', String(f.socios_activos), '', 'todos'],
    ['top.cobrado_mes', money(f.cobrado_mes_cents), 'good', null],
    ['top.pendiente_mes', money(f.pendiente_mes_cents), f.pendiente_mes_cents > 0 ? 'bad' : '', 'pago_proximo'],
    ['top.deudores', String(f.deudores), f.deudores > 0 ? 'bad' : '', 'deudores'],
    ['top.bloqueados', String(f.bloqueados), f.bloqueados > 0 ? 'bad' : '', 'bloqueados'],
  ];
  const box = $('figures');
  setChildren(box, ...items.map(([label, value, cls, filter]) =>
    h('button', {
      class: 'figure ' + cls,
      type: 'button',
      title: t(label),
      onclick: () => { if (filter) setFilter(filter); else toggleStats(true); },
    }, h('span', { class: 'label' }, t(label)), h('span', { class: 'value' }, value))));
}

// An indicator only shows a state. It becomes a shortcut to its settings
// section when something needs the operator (`action`).
function setIndicator(el, color, text, action) {
  el.className = 'indicator ' + color + (action ? ' action' : '');
  el.textContent = text;
  el.title = text;
}

async function refreshStatus() {
  try {
    const status = await api('GET', '/api/status');
    const gate = status.gate || {};
    const gateColor = { connected: 'green', offline: 'red', disabled: 'grey', dry_run: 'grey' }[gate.state] || 'grey';
    if (gate.awaiting_confirmation) {
      // Many members would change at once: the user has to confirm.
      setIndicator($('gateIndicator'), 'orange', t('gate.awaiting', { n: gate.pending }), true);
    } else if (gate.state === 'offline' && gate.pending) {
      setIndicator($('gateIndicator'), 'red', t('gate.offline_pending', { n: gate.pending }), true);
    } else {
      setIndicator($('gateIndicator'), gateColor, t('gate.' + (gate.state || 'disabled')), gate.state === 'offline');
    }
    const backup = status.backup;
    if (backup) setIndicator($('backupIndicator'), backup.color, backup.text, backup.color === 'red' || backup.color === 'orange');
  } catch (err) {
    setIndicator($('gateIndicator'), 'red', t('app.connection_lost'));
  }
}

// ------------------------------------------------------------ member list

const FILTERS = ['todos', 'deudores', 'bloqueados', 'bajas', 'pago_proximo'];

function statusClass(m) {
  if (!m.activo) return 'baja';
  if (!m.access_allowed) return 'blocked';
  if (m.access_reason === 'gracia') return 'gracia';
  return 'ok';
}

// First letters of the name and the surname, for the round list avatar.
function initials(m) {
  const first = (text) => Array.from((text || '').trim())[0] || '';
  return (first(m.nombre) + first(m.apellidos)).toUpperCase();
}

function matchesFilter(m, filter, hasQuery) {
  switch (filter) {
    case 'deudores': return m.debt_cents > 0;
    case 'bloqueados': return m.activo && !m.access_allowed;
    case 'bajas': return !m.activo;
    case 'pago_proximo': return m.pago_proximo;
    default: return m.activo || hasQuery;
  }
}

function computeVisible() {
  const tokens = normalize(S.query).split(/\s+/).filter(Boolean);
  S.visible = S.members.filter((m) => {
    if (!matchesFilter(m, S.filter, tokens.length > 0)) return false;
    if (!tokens.length) return true;
    return tokens.every((token) => m._hay.includes(token));
  });
}

function renderChips() {
  const counts = {};
  for (const f of FILTERS) counts[f] = S.members.filter((m) => matchesFilter(m, f, false)).length;
  setChildren($('chips'), ...FILTERS.map((f) =>
    h('button', {
      class: 'chip' + (S.filter === f ? ' active' : ''),
      type: 'button',
      role: 'tab',
      onclick: () => setFilter(f),
    }, t('list.' + f), h('span', { class: 'n' }, counts[f]))));
}

// The list draws only the rows in view: a gym has a couple of thousand
// members, and building every row on each refresh would be slow.
const ROW_H = 44; // must match the height of .row in app.css
const ROW_BUFFER = 10; // rows kept drawn above and below the visible part
const LIST_PAD = 4; // top padding of .list

function listRow(m, index, selectedId) {
  const cls = statusClass(m);
  return h('div', {
    class: 'row' + (m.id === selectedId ? ' selected' : '') + (index === S.cursor ? ' cursor' : '') + (m.activo ? '' : ' is-baja'),
    role: 'option',
    dataset: { id: m.id, index },
    title: t('status.' + (cls === 'blocked' ? m.access_reason : cls)),
  },
    h('span', { class: 'avatar' },
      m.photo_version > 0
        ? h('img', { src: '/api/members/' + m.id + '/photo?v=' + m.photo_version, alt: '', loading: 'lazy', decoding: 'async' })
        : initials(m),
      h('span', { class: 'dot ' + cls })),
    h('span', { class: 'who' },
      h('div', { class: 'name' }, fullName(m) || '—'),
      h('div', { class: 'sub' }, [t('list.card_no', { n: m.id }), m.tlf].filter(Boolean).join(' · '))),
    m.debt_cents > 0 ? h('span', { class: 'debt' }, money(m.debt_cents)) : null);
}

// Draw the rows that are in view. `force` redraws even when the range
// has not changed (new data, another selection or cursor).
function drawRows(force) {
  const list = $('list');
  const box = list.firstElementChild;
  if (!box || !box.classList.contains('list-rows')) return;
  const first = Math.max(0, Math.floor(list.scrollTop / ROW_H) - ROW_BUFFER);
  const last = Math.min(S.visible.length, Math.ceil((list.scrollTop + list.clientHeight) / ROW_H) + ROW_BUFFER);
  if (!force && box.dataset.first === String(first) && box.dataset.last === String(last)) return;
  box.dataset.first = first;
  box.dataset.last = last;
  box.style.paddingTop = first * ROW_H + 'px';
  const selectedId = S.cur ? S.cur.id : null;
  const rows = [];
  for (let index = first; index < last; index++) rows.push(listRow(S.visible[index], index, selectedId));
  setChildren(box, ...rows);
}

// `toTop` starts the list from its beginning (new search or filter).
function renderList(toTop) {
  computeVisible();
  const list = $('list');
  if (S.cursor >= S.visible.length) S.cursor = S.visible.length - 1;
  if (!S.visible.length) {
    setChildren(list, h('div', { class: 'list-empty' }, t('list.empty')));
  } else {
    let box = list.firstElementChild;
    if (!box || !box.classList.contains('list-rows')) {
      box = h('div', { class: 'list-rows' });
      setChildren(list, box);
    }
    // One box as tall as the whole list keeps the scroll bar honest.
    box.style.height = S.visible.length * ROW_H + 'px';
    if (toTop) list.scrollTop = 0;
    drawRows(true);
  }
  $('listCount').textContent = t('list.count', { n: S.visible.length });
}

// Save the list as it is on screen (filter and search) as a PDF file.
async function printList() {
  if (!S.visible.length) { toast(t('list.empty'), true); return; }
  const query = S.query.trim();
  const title = t('list.' + S.filter) + (query ? ' · «' + query + '»' : '');
  const button = $('printList');
  button.disabled = true;
  try {
    const response = await fetch('/api/export/list.pdf', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ title, ids: S.visible.map((m) => m.id) }),
    });
    if (!response.ok) {
      const data = await response.json().catch(() => ({}));
      throw new Error(data.error ? t(data.error) : 'HTTP ' + response.status);
    }
    const url = URL.createObjectURL(await response.blob());
    const link = h('a', { href: url, download: 'socios-' + S.filter + '-' + S.boot.today + '.pdf' });
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  } catch (err) {
    showError(err);
  }
  button.disabled = false;
}

function setFilter(filter) {
  S.filter = filter;
  S.cursor = -1;
  renderChips();
  renderList(true);
}

function moveCursor(delta) {
  if (!S.visible.length) return;
  S.cursor = Math.max(0, Math.min(S.visible.length - 1, S.cursor + delta));
  // Bring the row under the cursor into view, then redraw.
  const list = $('list');
  const top = S.cursor * ROW_H;
  if (top < list.scrollTop) list.scrollTop = top;
  else if (top + ROW_H + LIST_PAD * 2 > list.scrollTop + list.clientHeight) list.scrollTop = top + ROW_H + LIST_PAD * 2 - list.clientHeight;
  drawRows(true);
}

async function loadOverview() {
  S.overview = await api('GET', '/api/overview');
  S.members = S.overview.members;
  // Spanish alphabetical order (accents and ñ sorted properly).
  const collator = new Intl.Collator('es', { sensitivity: 'base', numeric: true });
  S.members.sort((x, y) => collator.compare(x.apellidos + ' ' + x.nombre, y.apellidos + ' ' + y.nombre) || x.id - y.id);
  for (const m of S.members) {
    m._hay = normalize([m.nombre, m.apellidos, m.id, m.nif, m.tlf, m.telefono2, m.rfid_card].join(' '));
  }
  renderFigures();
  renderChips();
  renderList();
}

async function loadCatalogs() {
  S.catalogs = await api('GET', '/api/catalogs');
}

// ------------------------------------------------------------ member card

function blankMember() {
  return {
    id: 0, activo: true, acceso_denegado: false, nif: '', f_alta: S.boot.today,
    nombre: '', apellidos: '', tlf: '', observaciones: '', f_nac: null, sexo: '', profesion: '', direccion: '',
    poblacion: '', provincia: '', cp: '', telefono2: '', motivo_alta: '', email: '', tariff_id: null,
    dia_pago: 1, precios_personalizados: false, precio_personal_cents: null,
    rfid_card: '', photo_version: 0, access_allowed: true, access_reason: 'ok',
  };
}

function input(key, type, extra) {
  return h('input', Object.assign({ type: type || 'text', dataset: { k: key }, autocomplete: 'off', spellcheck: 'false' }, extra || {}));
}

function fld(labelKey, ...controls) {
  const id = 'f_' + labelKey.replace(/\W/g, '_');
  const first = controls[0];
  if (first && first.nodeType && !first.id && /^(INPUT|SELECT|TEXTAREA)$/.test(first.tagName)) first.id = id;
  return h('div', { class: 'fld' }, h('label', { for: id, title: t(labelKey) }, t(labelKey)), h('div', { class: 'ctl' }, controls));
}

function checkbox(key, labelKey) {
  return h('label', { class: 'check' }, h('input', { type: 'checkbox', dataset: { k: key } }), t(labelKey));
}

function selectEl(key, options) {
  return h('select', { dataset: { k: key } }, options.map(([value, label]) => h('option', { value }, label)));
}

function datalist(id, values) {
  return h('datalist', { id }, values.map((v) => h('option', { value: v })));
}

function renderCard() {
  const pane = $('cardPane');
  if (!S.cur) {
    setChildren(pane, h('div', { class: 'card-empty' }, t('card.empty')));
    return;
  }
  const m = S.cur.view.member;
  const isNew = !S.cur.id;
  const tariffs = S.catalogs.tariffs;

  const head = h('div', { class: 'card-head' },
    h('div', { class: 'photo-wrap' },
      h('button', { class: 'photo', type: 'button', id: 'photoBtn', title: t('photo.upload'), onclick: togglePhotoMenu },
        h('span', { id: 'photoIcon' }))),
    h('div', { class: 'card-title' },
      h('h1', { id: 'cardName' }, isNew ? t('card.new_title') : fullName(m)),
      h('div', { class: 'meta' },
        h('span', { class: 'badge', id: 'cardStatus' }),
        h('span', { class: 'badge dirty', id: 'cardDirty', hidden: true }, t('card.unsaved')))),
    h('div', { class: 'checks' }, checkbox('activo', 'card.activo'),
      h('span', { class: 'block-line' }, checkbox('acceso_denegado', 'card.acceso_denegado'), h('span', { class: 'block-date', id: 'blockDate' }))),
    h('div', { class: 'card-actions' },
      isNew ? null : h('button', { class: 'btn', type: 'button', onclick: showHistory }, t('card.history')),
      h('button', { class: 'btn primary', type: 'button', id: 'cardSave', onclick: () => saveAll() }, t('app.save'))));

  const colDatos = h('div', { class: 'group' },
    h('h2', null, t('card.datos_socio')),
    fld('f.codigo', h('input', { type: 'text', readonly: true, value: isNew ? '' : String(m.id), tabindex: '-1' })),
    fld('f.nif', input('nif')),
    fld('f.f_alta', input('f_alta', 'date')),
    fld('f.nombre', input('nombre')),
    fld('f.apellidos', input('apellidos')),
    fld('f.tlf', input('tlf', 'tel')),
    fld('f.telefono2', input('telefono2', 'tel')),
    fld('f.email', input('email', 'email')));

  const colMas = h('div', { class: 'group' },
    h('h2', null, t('card.mas_datos')),
    fld('f.f_nac', input('f_nac', 'date'),
      h('span', { class: 'unit' }, t('f.edad')),
      h('input', { type: 'text', class: 'narrow', id: 'edad', readonly: true, tabindex: '-1' })),
    fld('f.sexo', selectEl('sexo', [['', ''], ['M', t('f.sexo_m')], ['F', t('f.sexo_f')]])),
    fld('f.profesion', input('profesion', 'text', { list: 'dlProfesion' })),
    fld('f.direccion', input('direccion')),
    fld('f.poblacion', input('poblacion')),
    fld('f.provincia', input('provincia')),
    fld('f.cp', input('cp')),
    fld('f.motivo_alta', input('motivo_alta', 'text', { list: 'dlMotivo' })),
    datalist('dlProfesion', S.catalogs.profesion.map((x) => x.value)),
    datalist('dlMotivo', S.catalogs.motivo_alta.map((x) => x.value)));

  const colCuotas = h('div', { class: 'group' },
    h('h2', null, t('card.cuotas')),
    fld('f.cuota', selectEl('tariff_id', [['', t('f.cuota_none')]].concat(
      tariffs.map((x) => [String(x.id), x.name + ' — ' + money(x.price_cents)])))),
    fld('f.dia_pago', h('input', { type: 'number', class: 'narrow', min: '1', max: '28', step: '1', dataset: { k: 'dia_pago' } })),
    h('div', { class: 'fld checks-row' },
      h('div', { class: 'ctl' },
        checkbox('precios_personalizados', 'f.precios_personalizados'),
        h('input', { type: 'text', class: 'narrow', id: 'precioPersonal', dataset: { k: 'precio_personal' }, title: t('f.precio_personal'), inputmode: 'decimal' }),
        h('span', { class: 'unit' }, '€'))),
    h('h2', { class: 'sub' }, h('label', { for: 'f_obs' }, t('f.observaciones'))),
    h('textarea', { class: 'notes', id: 'f_obs', dataset: { k: 'observaciones' }, spellcheck: 'false' }));

  const torno = h('div', { class: 'torno-row' },
    h('h2', null, t('card.torno')),
    h('label', { class: 'mini' }, t('f.rfid_card'), input('rfid_card')),
    h('div', { class: 'docs', id: 'docsBox' }));

  const form = h('form', { id: 'cardForm', class: 'card', onsubmit: (e) => e.preventDefault() },
    head, h('div', { class: 'cols' }, colDatos, colMas, colCuotas), torno, h('div', { class: 'pay', id: 'payBox' }));
  setChildren(pane, form);

  fillForm(m);
  form.addEventListener('input', onCardInput);
  form.addEventListener('change', onCardInput);
  S.cur.snapshot = JSON.stringify(readForm());
  renderCardStatus();
  renderPhoto();
  renderDocs();
  renderGrid();
  updateDirty();
}

function fillForm(m) {
  const form = $('cardForm');
  for (const el of form.querySelectorAll('[data-k]')) {
    const key = el.dataset.k;
    if (key === 'precio_personal') {
      el.value = plainAmount(m.precio_personal_cents);
    } else if (el.type === 'checkbox') {
      el.checked = Boolean(m[key]);
    } else if (key === 'tariff_id') {
      el.value = m.tariff_id ? String(m.tariff_id) : '';
    } else {
      el.value = m[key] === null || m[key] === undefined ? '' : m[key];
    }
  }
  $('edad').value = ageFrom(m.f_nac);
  $('precioPersonal').disabled = !m.precios_personalizados;
}

function readForm() {
  const out = {};
  for (const el of $('cardForm').querySelectorAll('[data-k]')) {
    const key = el.dataset.k;
    if (el.type === 'checkbox') out[key] = el.checked;
    else out[key] = el.value;
  }
  return out;
}

function onCardInput(event) {
  const key = event.target.dataset ? event.target.dataset.k : null;
  if (key === 'f_nac') $('edad').value = ageFrom(event.target.value);
  if (key === 'precios_personalizados') $('precioPersonal').disabled = !event.target.checked;
  if (event.target.classList) event.target.classList.remove('invalid');
  updateDirty();
}

function cardDirty() {
  return Boolean(S.cur && $('cardForm') && JSON.stringify(readForm()) !== S.cur.snapshot);
}
function paymentsDirty() {
  return Boolean(S.cur && Object.keys(S.cur.pending).length);
}
function isDirty() {
  return cardDirty() || paymentsDirty();
}
function updateDirty() {
  const badge = $('cardDirty');
  if (badge) badge.hidden = !isDirty();
  const save = $('payGuardar');
  const cancel = $('payCancelar');
  if (save) save.disabled = !paymentsDirty();
  if (cancel) cancel.disabled = !paymentsDirty();
}

function renderCardStatus() {
  const badge = $('cardStatus');
  const m = S.cur.view.member;
  if (!S.cur.id) {
    badge.hidden = true;
  } else {
    badge.hidden = false;
    const cls = statusClass(m);
    badge.className = 'badge ' + cls;
    badge.textContent = t('status.' + (cls === 'blocked' ? m.access_reason : cls));
  }
  const blockDate = $('blockDate');
  if (blockDate) blockDate.textContent = m.acceso_denegado && m.f_bloqueo ? t('card.blocked_since', { date: formatDate(m.f_bloqueo) }) : '';
}

// Turn the form into the JSON body of a member; throws on bad input.
function collectMember() {
  const form = readForm();
  const m = Object.assign({}, S.cur.view.member);
  for (const key of Object.keys(form)) {
    if (key === 'precio_personal') continue;
    m[key] = form[key];
  }
  m.tariff_id = form.tariff_id ? Number(form.tariff_id) : null;
  m.dia_pago = Number(form.dia_pago) || 0;
  m.f_alta = form.f_alta || null;
  m.f_nac = form.f_nac || null;

  if (form.precios_personalizados && form.precio_personal.trim() !== '') {
    const cents = parseMoney(form.precio_personal);
    if (cents === null) {
      markInvalid('precio_personal');
      throw new Error(t('error.amount_invalid'));
    }
    m.precio_personal_cents = cents;
  } else if (!form.precios_personalizados) {
    m.precio_personal_cents = S.cur.view.member.precio_personal_cents;
  } else {
    m.precio_personal_cents = null;
  }
  return m;
}

function markInvalid(key) {
  const el = $('cardForm').querySelector('[data-k="' + key + '"]');
  if (el) {
    el.classList.add('invalid');
    el.focus();
  }
}

async function saveCard() {
  const body = collectMember();
  const isNew = !S.cur.id;
  const view = isNew
    ? await api('POST', '/api/members', body)
    : await api('PUT', '/api/members/' + S.cur.id, body);
  const pending = S.cur.pending;
  const intake = S.cur.intake;
  S.cur = { id: view.member.id, view, year: S.cur.year, grids: {}, pending };
  if (isNew && intake) {
    // The card was filled from a phone intake: its pictures go to the member.
    await finishIntake(intake, view.member.id);
    S.cur.view = await api('GET', '/api/members/' + view.member.id);
  }
  await loadCatalogs();
  await loadOverview();
  await loadGrid(S.cur.year);
  renderCard();
  renderList();
}

async function saveAll() {
  if (!S.cur) return false;
  try {
    let did = false;
    if (cardDirty() || !S.cur.id) {
      await saveCard();
      did = true;
    }
    if (paymentsDirty()) {
      await savePayments();
      did = true;
    }
    if (did) toast(t('app.saved'));
    return true;
  } catch (err) {
    showError(err);
    return false;
  }
}

// Ask what to do with unsaved changes before leaving the card.
// Resolves true when it is fine to continue.
function guardLeave() {
  if (!isDirty()) return Promise.resolve(true);
  return new Promise((resolve) => {
    openModal({
      title: t('leave.title'),
      body: h('p', null, t('leave.text')),
      buttons: [
        { label: t('leave.stay'), value: 'stay' },
        { label: t('leave.discard'), value: 'discard', danger: true },
        { label: t('leave.save'), value: 'save', primary: true },
      ],
      onClose: async (result) => {
        if (result === 'discard') resolve(true);
        else if (result === 'save') resolve(await saveAll());
        else resolve(false);
      },
    });
  });
}

async function openMember(id) {
  if (S.cur && S.cur.id === id && !S.statsOpen) return;
  if (!(await guardLeave())) return;
  closeIntakePanel();
  try {
    const view = await api('GET', '/api/members/' + id);
    const year = Number(S.boot.today.slice(0, 4));
    S.cur = { id, view, year, grids: {}, pending: {} };
    await loadGrid(year);
    toggleStats(false, true);
    renderCard();
    renderList();
  } catch (err) {
    showError(err);
  }
}

async function newMember() {
  if (!(await guardLeave())) return;
  closeIntakePanel();
  S.cur = { id: 0, view: { member: blankMember(), docs: [] }, year: Number(S.boot.today.slice(0, 4)), grids: {}, pending: {} };
  toggleStats(false, true);
  renderCard();
  renderList();
  const first = $('cardForm').querySelector('[data-k="nombre"]');
  if (first) first.focus();
}

// ----------------------------------------------------------- payment grid

async function loadGrid(year) {
  if (!S.cur.id) return;
  S.cur.grids[year] = await api('GET', '/api/members/' + S.cur.id + '/payments?year=' + year);
}

function pendingKey(year, month) {
  return year + '-' + month;
}

function savedCell(year, month) {
  const grid = S.cur.grids[year];
  return grid ? grid.months[month - 1] : null;
}

// Value of a cell with unsaved changes applied.
function cellValue(year, month, field) {
  const pending = S.cur.pending[pendingKey(year, month)];
  if (pending && pending[field] !== undefined) return pending[field];
  const saved = savedCell(year, month);
  if (!saved) return 0;
  return saved[field];
}

function stage(year, month, field, value) {
  const key = pendingKey(year, month);
  const saved = savedCell(year, month);
  const original = saved ? saved[field] : 0;
  const entry = S.cur.pending[key] || {};
  if (value === original) delete entry[field];
  else entry[field] = value;
  if (Object.keys(entry).length) S.cur.pending[key] = entry;
  else delete S.cur.pending[key];
}

function isStaged(year, month, field) {
  const entry = S.cur.pending[pendingKey(year, month)];
  return Boolean(entry && entry[field] !== undefined);
}

// State of a fee cell as it will look after saving.
function cuotaState(year, month) {
  const grid = S.cur.grids[year];
  const saved = grid.months[month - 1];
  if (!isStaged(year, month, 'cuota_cents')) return saved.state;
  const cents = cellValue(year, month, 'cuota_cents');
  if (cents > 0) return (grid.custom_prices || cents >= grid.price_cents) ? 'pagado' : 'parcial';
  return saved.cuota_cents > 0 ? 'pendiente' : saved.state;
}

function renderGrid() {
  const box = $('payBox');
  if (!box) return;
  if (!S.cur.id) {
    setChildren(box, h('div', { class: 'pay-note' }, t('pay.save_member_first')));
    return;
  }
  const year = S.cur.year;
  const grid = S.cur.grids[year];
  if (!grid) return;
  const todayYm = S.boot.today.slice(0, 7);

  const headRow = h('tr', null, h('th', { class: 'rowhead' }),
    S.months.map((name, i) => h('th', { class: (year + '-' + String(i + 1).padStart(2, '0')) === todayYm ? 'now' : '' }, name)));

  const cuotaRow = h('tr', null, h('th', { class: 'rowhead' }, t('pay.row_cuota')),
    grid.months.map((cell) => {
      const state = cuotaState(year, cell.month);
      const cents = cellValue(year, cell.month, 'cuota_cents');
      return h('td', {
        class: 'cell ' + state + (isStaged(year, cell.month, 'cuota_cents') ? ' staged' : ''),
        tabindex: '0',
        role: 'checkbox',
        'aria-checked': cents > 0 ? 'true' : 'false',
        dataset: { row: 'cuota', m: cell.month },
        title: t('pay.state_' + state),
      }, h('span', { class: 'cell-in' }, h('span', { class: 'chk' + (cents > 0 ? ' on' : '') }), h('span', null, amountCell(cents))));
    }));

  // Only the fee row is shown. "Otros" and "Recibo" of the old program were
  // not used by the gym; payments of those kinds stay in the database.
  const table = h('table', { class: 'grid', id: 'payGrid' }, h('thead', null, headRow), h('tbody', null, cuotaRow));
  table.addEventListener('click', onGridClick);
  table.addEventListener('dblclick', onGridDblClick);
  table.addEventListener('keydown', onGridKey);

  const priceText = grid.price_cents > 0 ? t('pay.price', { price: money(grid.price_cents) }) : t('pay.no_price');

  setChildren(box, 
    h('div', { class: 'pay-head' },
      h('span', { class: 'year-switch' },
        h('button', { type: 'button', 'aria-label': String(year - 1), onclick: () => changeYear(-1) }, '‹'),
        h('span', { class: 'year' }, String(year)),
        h('button', { type: 'button', 'aria-label': String(year + 1), onclick: () => changeYear(1) }, '›')),
      h('span', { class: 'pay-price' }, priceText)),
    table,
    h('div', { class: 'pay-foot' },
      h('button', { class: 'btn primary', type: 'button', id: 'payGuardar', onclick: () => saveAll() }, t('pay.save')),
      h('button', { class: 'btn', type: 'button', id: 'payCancelar', onclick: cancelPayments }, t('pay.cancel')),
      h('button', { class: 'btn', type: 'button', onclick: showDebt }, t('pay.show_debt')),
      h('span', { class: 'pay-hint' }, t('pay.hint'))));
  updateDirty();
}

function focusCell(row, month) {
  const cell = document.querySelector('#payGrid td[data-row="' + row + '"][data-m="' + month + '"]');
  if (cell) cell.focus();
}

async function changeYear(delta) {
  const year = S.cur.year + delta;
  try {
    if (!S.cur.grids[year]) await loadGrid(year);
    S.cur.year = year;
    renderGrid();
  } catch (err) {
    showError(err);
  }
}

// A fee cell works like a checkbox, one per month: a click ticks the month
// (with the fee price) or unticks it. Months are independent, so several
// months paid in advance are simply several ticks.
function clickCuota(month) {
  const year = S.cur.year;
  const grid = S.cur.grids[year];
  if (isStaged(year, month, 'cuota_cents')) {
    // A second click takes back the unsaved change.
    stage(year, month, 'cuota_cents', savedCell(year, month).cuota_cents);
  } else if (cellValue(year, month, 'cuota_cents') > 0) {
    stage(year, month, 'cuota_cents', 0);
  } else if (grid.price_cents <= 0) {
    editCell('cuota', month);
    return;
  } else {
    stage(year, month, 'cuota_cents', grid.price_cents);
  }
  renderGrid();
  focusCell('cuota', month);
}

function onGridClick(event) {
  const cell = event.target.closest('td.cell');
  if (!cell || cell.querySelector('input')) return;
  const month = Number(cell.dataset.m);
  if (cell.dataset.row === 'cuota') clickCuota(month);
  else editCell(cell.dataset.row, month);
}

function onGridDblClick(event) {
  const cell = event.target.closest('td.cell');
  if (!cell || cell.querySelector('input')) return;
  if (cell.dataset.row === 'cuota') editCell('cuota', Number(cell.dataset.m));
}

function onGridKey(event) {
  const cell = event.target.closest('td.cell');
  if (!cell || event.target.tagName === 'INPUT') return;
  const row = cell.dataset.row;
  const month = Number(cell.dataset.m);
  const rows = ['cuota'];
  if (event.key === 'Enter' || event.key === 'F2') {
    event.preventDefault();
    editCell(row, month);
  } else if (event.key === ' ') {
    event.preventDefault();
    if (row === 'cuota') clickCuota(month); else editCell(row, month);
  } else if (event.key === 'Delete' || event.key === 'Backspace') {
    event.preventDefault();
    stage(S.cur.year, month, 'cuota_cents', 0);
    renderGrid();
    focusCell(row, month);
  } else if (event.key === 'ArrowRight' && month < 12) {
    event.preventDefault(); focusCell(row, month + 1);
  } else if (event.key === 'ArrowLeft' && month > 1) {
    event.preventDefault(); focusCell(row, month - 1);
  } else if (event.key === 'ArrowDown' && rows.indexOf(row) < rows.length - 1) {
    event.preventDefault(); focusCell(rows[rows.indexOf(row) + 1], month);
  } else if (event.key === 'ArrowUp' && rows.indexOf(row) > 0) {
    event.preventDefault(); focusCell(rows[rows.indexOf(row) - 1], month);
  } else if (/^[0-9]$/.test(event.key)) {
    // Typing a digit starts editing with that digit.
    event.preventDefault();
    editCell(row, month, event.key);
  }
}

function editCell(row, month, initial) {
  const cell = document.querySelector('#payGrid td[data-row="' + row + '"][data-m="' + month + '"]');
  if (!cell || cell.querySelector('input')) return;
  const year = S.cur.year;
  const grid = S.cur.grids[year];
  const field = 'cuota_cents';
  const current = cellValue(year, month, field);
  let text;
  if (initial !== undefined) text = initial;
  else if (!current && grid.price_cents > 0) text = plainAmount(grid.price_cents);
  else text = plainAmount(current);

  const editor = h('input', { type: 'text', value: text, inputmode: 'decimal', maxlength: '10' });
  let done = false;
  const finish = (commit) => {
    if (done) return;
    done = true;
    if (commit) {
      const cents = parseMoney(editor.value);
      if (cents === null) {
        toast(t('error.amount_invalid'), true);
      } else {
        stage(year, month, field, cents);
      }
    }
    renderGrid();
    focusCell(row, month);
  };
  editor.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); finish(true); }
    else if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); finish(false); }
    else if (event.key === 'Tab') { finish(true); }
  });
  editor.addEventListener('blur', () => finish(true));
  setChildren(cell, editor);
  editor.focus();
  if (initial === undefined) editor.select();
}

function cancelPayments() {
  S.cur.pending = {};
  renderGrid();
}

async function savePayments() {
  const changes = Object.keys(S.cur.pending).map((key) => {
    const [year, month] = key.split('-').map(Number);
    return Object.assign({ year, month }, S.cur.pending[key]);
  });
  const result = await api('PUT', '/api/members/' + S.cur.id + '/payments', { year: S.cur.year, changes });
  S.cur.pending = {};
  S.cur.grids = {};
  S.cur.grids[S.cur.year] = result.grid;
  S.cur.view = result.view;
  renderCardStatus();
  renderGrid();
  await loadOverview();
}

async function showDebt() {
  try {
    const report = await api('GET', '/api/members/' + S.cur.id + '/debt');
    const rows = report.lines.map((line) =>
      h('tr', null, h('td', null, S.monthsLong[line.month - 1] + ' ' + line.year), h('td', { class: 'num' }, money(line.owed_cents))));
    const body = h('div', null,
      report.lines.length
        ? h('table', { class: 'tbl' },
            h('tbody', null, rows,
              h('tr', null, h('td', null, h('b', null, t('debt.total'))), h('td', { class: 'num' }, h('b', null, money(report.total_cents))))))
        : h('p', null, t('debt.none')),
      paymentsDirty() ? h('p', { class: 'set-help' }, t('debt.unsaved_note')) : null);
    openModal({
      title: t('debt.title', { name: fullName(S.cur.view.member) }),
      body,
      buttons: [{ label: t('app.close'), primary: true }],
    });
  } catch (err) {
    showError(err);
  }
}

// ---------------------------------------------------------------- history

const HISTORY_SKIP = new Set(['f_baja', 'f_bloqueo']);

function describeAudit(entry) {
  const key = entry.entity + '_' + entry.action;
  const title = t(Object.prototype.hasOwnProperty.call(S.dict, 'history.' + key) ? 'history.' + key
    : (entry.action === 'photo' ? 'history.photo' : 'history.other'));
  const details = [];
  if (entry.entity === 'payment') {
    const data = entry.after || entry.before || {};
    const label = S.months[(data.month || 1) - 1] + ' ' + data.year;
    const was = entry.before ? money(entry.before.amount_cents) : '—';
    const now = entry.after ? money(entry.after.amount_cents) : '—';
    details.push(label + ': ' + was + ' → ' + now);
  } else if (entry.action === 'update' && entry.after) {
    for (const field of Object.keys(entry.after)) {
      if (HISTORY_SKIP.has(field)) continue;
      const labelKey = 'f.' + (field === 'tariff_id' ? 'cuota' : field);
      const label = Object.prototype.hasOwnProperty.call(S.dict, labelKey) ? t(labelKey)
        : (field === 'activo' ? t('card.activo') : field === 'acceso_denegado' ? t('card.acceso_denegado') : field);
      const show = (v) => (v === null || v === '' || v === undefined) ? '—' : (v === true ? t('app.yes') : v === false ? t('app.no') : String(v));
      details.push(label + ': ' + show((entry.before || {})[field]) + ' → ' + show(entry.after[field]));
    }
  }
  return h('div', null, h('b', null, title), details.map((d) => h('div', { class: 'hist-change' }, d)));
}

async function showHistory() {
  try {
    const data = await api('GET', '/api/members/' + S.cur.id + '/audit');
    const body = data.entries.length
      ? h('div', { class: 'scroll' }, h('table', { class: 'tbl' },
          h('thead', null, h('tr', null, h('th', null, t('history.when')), h('th', null, t('history.who')), h('th', null, t('history.what')))),
          h('tbody', null, data.entries.map((entry) =>
            h('tr', null, h('td', null, formatDate(entry.at)), h('td', null, entry.actor), h('td', null, describeAudit(entry)))))))
      : h('p', null, t('history.empty'));
    openModal({ title: t('history.title'), body, wide: true, buttons: [{ label: t('app.close'), primary: true }] });
  } catch (err) {
    showError(err);
  }
}

// ------------------------------------------------------ photos, documents

function renderPhoto() {
  const btn = $('photoBtn');
  const m = S.cur.view.member;
  if (S.cur.id && m.photo_version > 0) {
    btn.style.backgroundImage = 'url("/api/members/' + S.cur.id + '/photo?v=' + m.photo_version + '")';
    setChildren($('photoIcon'));
  } else {
    btn.style.backgroundImage = '';
    $('photoIcon').innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zm0 2c-4 0-8 2-8 5v1h16v-1c0-3-4-5-8-5z"/></svg>';
  }
}

function closePhotoMenu() {
  const menu = document.querySelector('.photo-menu');
  if (menu) menu.remove();
}

function togglePhotoMenu(event) {
  event.stopPropagation();
  if (document.querySelector('.photo-menu')) { closePhotoMenu(); return; }
  if (!S.cur.id) { toast(t('photo.save_first'), true); return; }
  const menu = h('div', { class: 'photo-menu' },
    h('button', { type: 'button', onclick: () => { closePhotoMenu(); $('photoFile').click(); } }, t('photo.upload')),
    h('button', { type: 'button', onclick: () => { closePhotoMenu(); openCamera(); } }, t('photo.camera')),
    S.cur.view.member.photo_version > 0
      ? h('button', { type: 'button', onclick: () => { closePhotoMenu(); removePhoto(); } }, t('photo.remove'))
      : null);
  document.querySelector('.photo-wrap').append(menu);
}

async function uploadPhoto(blob) {
  try {
    const result = await api('POST', '/api/members/' + S.cur.id + '/photo', undefined, blob);
    S.cur.view.member.photo_version = result.photo_version;
    renderPhoto();
    toast(t('app.saved'));
  } catch (err) {
    showError(err);
  }
}

async function removePhoto() {
  try {
    const result = await api('DELETE', '/api/members/' + S.cur.id + '/photo');
    S.cur.view.member.photo_version = result.photo_version;
    renderPhoto();
  } catch (err) {
    showError(err);
  }
}

function openCamera() {
  const video = h('video', { autoplay: true, playsinline: true, muted: true });
  const canvas = h('canvas', { hidden: true });
  let stream = null;
  let shot = null;
  const stop = () => { if (stream) stream.getTracks().forEach((track) => track.stop()); };
  const close = openModal({
    title: t('photo.camera'),
    body: h('div', { class: 'camera' }, video, canvas),
    buttons: [
      { label: t('app.cancel'), value: null },
      {
        label: t('photo.capture'), primary: true, keepOpen: true,
        onclick: () => {
          if (shot) {
            const blob = shot;
            close('used');
            uploadPhoto(blob);
            return;
          }
          if (!video.videoWidth) return;
          canvas.width = video.videoWidth;
          canvas.height = video.videoHeight;
          canvas.getContext('2d').drawImage(video, 0, 0);
          canvas.toBlob((blob) => {
            shot = blob;
            video.hidden = true;
            canvas.hidden = false;
            const primary = document.querySelector('.modal-foot .primary');
            if (primary) primary.textContent = t('photo.use');
          }, 'image/jpeg', 0.92);
        },
      },
    ],
    onClose: stop,
  });
  navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1280 }, height: { ideal: 720 } }, audio: false })
    .then((s) => { stream = s; video.srcObject = s; })
    .catch((err) => { close(null); toast(t('photo.camera_error', { error: err.message || err.name }), true); });
}

function renderDocs() {
  const box = $('docsBox');
  if (!box) return;
  if (!S.cur.id) { setChildren(box); return; }
  const docs = S.cur.view.docs || [];
  setChildren(box, 
    h('span', { class: 'unit' }, t('card.documents') + ':'),
    docs.map((name) => h('button', {
      class: 'doc-thumb', type: 'button', title: name,
      style: 'background-image:url("/api/members/' + S.cur.id + '/docs/' + name + '")',
      onclick: () => viewDoc(name),
    })),
    h('button', { class: 'btn small', type: 'button', title: t('docs.add'), onclick: () => $('docFile').click() }, '+'));
}

function viewDoc(name) {
  const url = '/api/members/' + S.cur.id + '/docs/' + name;
  openModal({
    title: t('card.documents'),
    body: h('div', { class: 'viewer' }, h('img', { src: url, alt: name })),
    buttons: [
      {
        label: t('app.delete'), danger: true, keepOpen: true,
        onclick: async (close) => {
          if (!(await confirmModal(t('app.delete'), t('docs.delete_confirm'), t('app.delete')))) return;
          try {
            const result = await api('DELETE', url);
            S.cur.view.docs = result.docs;
            renderDocs();
            close(null);
          } catch (err) { showError(err); }
        },
      },
      { label: t('app.close'), primary: true },
    ],
  });
}

async function uploadDocs(files) {
  for (const file of files) {
    try {
      const result = await api('POST', '/api/members/' + S.cur.id + '/docs', undefined, file);
      S.cur.view.docs = result.docs;
    } catch (err) {
      showError(err);
    }
  }
  renderDocs();
}

// ------------------------------------------------------------- statistics

function svgEl(tag, attrs, text) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const key of Object.keys(attrs || {})) el.setAttribute(key, attrs[key]);
  if (text !== undefined) el.textContent = text;
  return el;
}

function monthLabel(stat) {
  return S.months[stat.month - 1] + (stat.month === 1 ? ' ' + String(stat.year).slice(2) : '');
}

function revenueChart(months) {
  const W = 640, H = 150, top = 20, bottom = 22, side = 8;
  const max = Math.max(1, ...months.map((x) => x.revenue_cents));
  const slot = (W - side * 2) / months.length;
  const barW = Math.min(36, slot * 0.68);
  const svg = svgEl('svg', { class: 'chart', viewBox: '0 0 ' + W + ' ' + H, role: 'img', 'aria-label': t('stats.revenue') });
  svg.append(svgEl('line', { x1: side, x2: W - side, y1: H - bottom, y2: H - bottom, stroke: '#e5e5ea' }));
  months.forEach((stat, i) => {
    const x = side + slot * i + (slot - barW) / 2;
    const barH = Math.round((H - top - bottom) * stat.revenue_cents / max);
    const y = H - bottom - barH;
    const last = i === months.length - 1;
    svg.append(svgEl('rect', { x, y, width: barW, height: Math.max(barH, 1), rx: 4, fill: last ? '#007aff' : '#a9d1ff' }));
    if (stat.revenue_cents > 0) {
      svg.append(svgEl('text', { x: x + barW / 2, y: y - 4, 'text-anchor': 'middle', class: 'val' }, moneyShort(stat.revenue_cents)));
    }
    svg.append(svgEl('text', { x: x + barW / 2, y: H - 7, 'text-anchor': 'middle' }, monthLabel(stat)));
  });
  return svg;
}

function altasBajasChart(months) {
  const W = 640, H = 112, top = 16, bottom = 22, side = 8;
  const max = Math.max(1, ...months.map((x) => Math.max(x.altas, x.bajas)));
  const slot = (W - side * 2) / months.length;
  const barW = Math.min(16, slot * 0.32);
  const svg = svgEl('svg', { class: 'chart', viewBox: '0 0 ' + W + ' ' + H, role: 'img', 'aria-label': t('stats.altas_bajas') });
  svg.append(svgEl('line', { x1: side, x2: W - side, y1: H - bottom, y2: H - bottom, stroke: '#e5e5ea' }));
  months.forEach((stat, i) => {
    const center = side + slot * i + slot / 2;
    [['altas', '#34c759', center - barW - 1], ['bajas', '#c7c7cc', center + 1]].forEach(([key, color, x]) => {
      const value = stat[key];
      const barH = Math.round((H - top - bottom) * value / max);
      const y = H - bottom - barH;
      if (value > 0) {
        svg.append(svgEl('rect', { x, y, width: barW, height: barH, rx: 3, fill: color }));
        svg.append(svgEl('text', { x: x + barW / 2, y: y - 3, 'text-anchor': 'middle', class: 'val' }, String(value)));
      }
    });
    svg.append(svgEl('text', { x: center, y: H - 7, 'text-anchor': 'middle' }, monthLabel(stat)));
  });
  return svg;
}

// Members who still owe the fee of each month; a bar opens their names.
function unpaidChart(months) {
  const W = 640, H = 112, top = 16, bottom = 22, side = 8;
  const max = Math.max(1, ...months.map((x) => x.impagos.length));
  const slot = (W - side * 2) / months.length;
  const barW = Math.min(36, slot * 0.68);
  const svg = svgEl('svg', { class: 'chart', viewBox: '0 0 ' + W + ' ' + H, role: 'img', 'aria-label': t('stats.unpaid') });
  svg.append(svgEl('line', { x1: side, x2: W - side, y1: H - bottom, y2: H - bottom, stroke: '#e5e5ea' }));
  months.forEach((stat, i) => {
    const count = stat.impagos.length;
    const x = side + slot * i + (slot - barW) / 2;
    if (count > 0) {
      const barH = Math.max(Math.round((H - top - bottom) * count / max), 3);
      const y = H - bottom - barH;
      const bar = svgEl('rect', { x, y, width: barW, height: barH, rx: 4, fill: '#ff3b30', class: 'bar-click', tabindex: '0', role: 'button' });
      bar.append(svgEl('title', null, t('stats.unpaid_bar', { month: monthLabel(stat), n: count, amount: money(stat.impago_cents) })));
      bar.addEventListener('click', () => showUnpaid(stat));
      bar.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); showUnpaid(stat); } });
      svg.append(bar);
      svg.append(svgEl('text', { x: x + barW / 2, y: y - 4, 'text-anchor': 'middle', class: 'val' }, String(count)));
    }
    svg.append(svgEl('text', { x: x + barW / 2, y: H - 7, 'text-anchor': 'middle' }, monthLabel(stat)));
  });
  return svg;
}

// Who has not paid one month, with a click through to the member.
function showUnpaid(stat) {
  let close = null;
  const rows = stat.impagos.map((u) =>
    h('tr', { class: 'click', onclick: () => { close(null); openMember(u.id); } },
      h('td', null, fullName(u)),
      h('td', null, u.id),
      h('td', { class: 'num' }, money(u.owed_cents))));
  close = openModal({
    title: t('stats.unpaid_title', { month: S.monthsLong[stat.month - 1], year: stat.year }),
    body: h('div', null,
      h('p', { class: 'set-help' }, t('stats.unpaid_total', { n: stat.impagos.length, amount: money(stat.impago_cents) })),
      h('div', { class: 'scroll', style: 'max-height:340px;min-width:380px' }, h('table', { class: 'tbl' },
        h('thead', null, h('tr', null,
          h('th', null, t('stats.member')), h('th', null, t('stats.card_no')), h('th', { class: 'num' }, t('stats.amount')))),
        h('tbody', null, rows)))),
    buttons: [{ label: t('app.close'), primary: true }],
  });
}

async function renderStats() {
  const pane = $('statsPane');
  try {
    const stats = await api('GET', '/api/stats');
    const expected = stats.esperado_mes_cents;
    const collected = stats.cobrado_mes_cents;
    const percent = expected > 0 ? Math.min(100, Math.round(collected * 100 / expected)) : 0;
    const debtRows = stats.debtors.map((d) =>
      h('tr', { class: 'click', onclick: () => openMember(d.id) },
        h('td', null, fullName(d) + (d.activo ? '' : ' (' + t('status.baja') + ')')),
        h('td', null, d.id),
        h('td', { class: 'num' }, d.debt_months),
        h('td', { class: 'num' }, money(d.debt_cents))));
    setChildren(pane, h('div', { class: 'stats' },
      h('div', { class: 'stats-left' },
        h('div', { class: 'panel' }, h('h2', null, t('stats.revenue')), revenueChart(stats.months)),
        h('div', { class: 'panel' },
          h('h2', null, t('stats.altas_bajas')),
          h('div', { class: 'legend' },
            h('span', null, h('i', { style: 'background:#34c759' }), t('stats.altas')),
            h('span', null, h('i', { style: 'background:#c7c7cc' }), t('stats.bajas'))),
          altasBajasChart(stats.months)),
        h('div', { class: 'panel' },
          h('h2', { title: t('stats.unpaid_help') }, t('stats.unpaid')),
          unpaidChart(stats.months))),
      h('div', { class: 'stats-left' },
        h('div', { class: 'panel' },
          h('h2', null, t('stats.this_month')),
          h('div', { class: 'month-box' },
            h('div', null, h('div', { class: 'k' }, t('stats.expected')), h('div', { class: 'v' }, money(expected))),
            h('div', null, h('div', { class: 'k' }, t('stats.collected')), h('div', { class: 'v' }, money(collected)))),
          h('div', { class: 'progress', title: percent + ' %' }, h('i', { style: 'width:' + percent + '%' }))),
        h('div', { class: 'panel' },
          h('h2', null, t('stats.debtors') + ' · ' + t('stats.debt_total') + ': ' + money(stats.debt_total_cents)),
          stats.debtors.length
            ? h('div', { class: 'scroll' }, h('table', { class: 'tbl' },
                h('thead', null, h('tr', null,
                  h('th', null, t('stats.member')), h('th', null, t('stats.card_no')),
                  h('th', { class: 'num' }, t('stats.months_owed')), h('th', { class: 'num' }, t('stats.amount')))),
                h('tbody', null, debtRows)))
            : h('p', null, t('stats.no_debtors'))))));
  } catch (err) {
    showError(err);
  }
}

function toggleStats(open, silent) {
  S.statsOpen = open === undefined ? !S.statsOpen : open;
  $('statsPane').hidden = !S.statsOpen;
  $('cardPane').hidden = S.statsOpen;
  const btn = $('statsToggle');
  btn.textContent = S.statsOpen ? t('top.stats_hide') : t('top.stats');
  btn.classList.toggle('active', S.statsOpen);
  if (S.statsOpen && !silent) renderStats();
}

// --------------------------------------------------------------- settings

const SETTINGS_SECTIONS = [];

function registerSettings(key, labelKey, render) {
  SETTINGS_SECTIONS.push({ key, labelKey, render });
}

function openSettings(sectionKey) {
  const content = h('div');
  const nav = h('div', { class: 'set-nav' });
  const show = (key) => {
    const section = SETTINGS_SECTIONS.find((s) => s.key === key) || SETTINGS_SECTIONS[0];
    nav.querySelectorAll('button').forEach((b) => b.classList.toggle('active', b.dataset.key === section.key));
    setChildren(content, h('p', null, t('app.loading')));
    Promise.resolve(section.render(content, () => show(section.key))).catch(showError);
  };
  // "General" closes the list, whichever script registered it.
  const ordered = SETTINGS_SECTIONS.filter((x) => x.key !== 'general').concat(SETTINGS_SECTIONS.filter((x) => x.key === 'general'));
  for (const section of ordered) {
    nav.append(h('button', { type: 'button', dataset: { key: section.key }, onclick: () => show(section.key) }, t(section.labelKey)));
  }
  openModal({
    title: t('set.title'),
    wide: true,
    body: h('div', { class: 'set' }, nav, content),
    onClose: async () => {
      // Catalog edits change drop-downs, prices and statuses.
      await loadCatalogs();
      await loadOverview();
      if (S.cur && !isDirty()) {
        if (S.cur.id) {
          S.cur.view = await api('GET', '/api/members/' + S.cur.id);
          S.cur.grids = {};
          await loadGrid(S.cur.year);
        }
        renderCard();
      }
    },
  });
  show(sectionKey || SETTINGS_SECTIONS[0].key);
}

registerSettings('tariffs', 'set.tariffs', async (box, reload) => {
  const data = await api('GET', '/api/catalogs');
  const line = (tariff) => {
    const name = h('input', { class: 'grow', type: 'text', value: tariff ? tariff.name : '', placeholder: t('set.tariff_name') });
    const price = h('input', { class: 'price', type: 'text', inputmode: 'decimal', value: tariff ? plainAmount(tariff.price_cents) || '0' : '', placeholder: t('set.tariff_price') });
    const save = async () => {
      const cents = parseMoney(price.value);
      if (cents === null) { toast(t('error.amount_invalid'), true); return; }
      try {
        const body = { name: name.value, price_cents: cents };
        if (tariff) await api('PUT', '/api/tariffs/' + tariff.id, body);
        else await api('POST', '/api/tariffs', body);
        toast(t('app.saved'));
        reload();
      } catch (err) { showError(err); }
    };
    const remove = async () => {
      try { await api('DELETE', '/api/tariffs/' + tariff.id); reload(); } catch (err) { showError(err); }
    };
    [name, price].forEach((el) => el.addEventListener('keydown', (e) => { if (e.key === 'Enter') save(); }));
    return h('div', { class: 'set-line' }, name, price, h('span', { class: 'unit' }, '€'),
      h('span', { class: 'used' }, tariff ? t('set.tariff_members') + ': ' + tariff.members : ''),
      h('button', { class: 'btn small', type: 'button', onclick: save }, tariff ? t('app.save') : t('app.add')),
      tariff ? h('button', { class: 'btn small danger', type: 'button', onclick: remove }, t('app.delete')) : null);
  };
  setChildren(box, ...data.tariffs.map(line), h('hr'), line(null));
});

function lookupSection(kind) {
  return async (box, reload) => {
    const data = await api('GET', '/api/catalogs');
    const add = h('input', { class: 'grow', type: 'text', placeholder: t('set.new_value') });
    const create = async () => {
      try { await api('POST', '/api/lookups', { kind, value: add.value }); reload(); } catch (err) { showError(err); }
    };
    add.addEventListener('keydown', (e) => { if (e.key === 'Enter') create(); });
    setChildren(box, 
      ...data[kind].map((item) => h('div', { class: 'set-line' },
        h('input', { class: 'grow', type: 'text', value: item.value, readonly: true }),
        h('button', {
          class: 'btn small danger', type: 'button',
          onclick: async () => { try { await api('DELETE', '/api/lookups/' + item.id); reload(); } catch (err) { showError(err); } },
        }, t('app.delete')))),
      h('hr'),
      h('div', { class: 'set-line' }, add, h('button', { class: 'btn small', type: 'button', onclick: create }, t('app.add'))));
  };
}
registerSettings('profesion', 'set.profesiones', lookupSection('profesion'));
registerSettings('motivo_alta', 'set.motivos', lookupSection('motivo_alta'));

// Folder chooser. A web page cannot learn a real path from the browser's
// own file dialog, so the program lists the folders and the operator picks.
// Resolves with the chosen path, or null.
function chooseFolder() {
  return new Promise((resolve) => {
    let current = '';
    let chosen = null;
    let close = null;
    const pathLine = h('div', { class: 'fs-path' });
    const list = h('div', { class: 'fs-list' });
    const pick = h('button', { class: 'btn primary', type: 'button', disabled: true }, t('fs.choose'));
    const newBtn = h('button', { class: 'btn', type: 'button', disabled: true }, t('fs.new_folder'));
    const nameInput = h('input', { type: 'text', class: 'grow', placeholder: t('fs.new_folder_name'), maxlength: '100' });
    const createBtn = h('button', { class: 'btn', type: 'button' }, t('fs.create'));
    const newLine = h('div', { class: 'set-line', hidden: true }, nameInput, createBtn);
    const entry = (label, target, up) =>
      h('button', { class: 'fs-row' + (up ? ' up' : ''), type: 'button', onclick: () => load(target) },
        h('span', { class: 'fs-icon' }), h('span', { class: 'fs-name' }, label));
    const load = async (target) => {
      try {
        const data = await api('GET', '/api/fs/dirs?path=' + encodeURIComponent(target));
        current = data.path;
        pathLine.textContent = current || t('fs.roots');
        pick.disabled = !current;
        newBtn.disabled = !current;
        newLine.hidden = true;
        const rows = [];
        if (data.parent !== null && data.parent !== undefined) rows.push(entry(t('fs.up'), data.parent, true));
        for (const dir of data.dirs) rows.push(entry(dir.name, dir.path, false));
        if (!data.dirs.length) rows.push(h('div', { class: 'list-empty' }, t('fs.empty')));
        setChildren(list, ...rows);
        list.scrollTop = 0;
      } catch (err) {
        showError(err);
      }
    };
    const create = async () => {
      try {
        const made = await api('POST', '/api/fs/mkdir', { path: current, name: nameInput.value });
        nameInput.value = '';
        load(made.path);
      } catch (err) {
        showError(err);
      }
    };
    newBtn.addEventListener('click', () => { newLine.hidden = !newLine.hidden; if (!newLine.hidden) nameInput.focus(); });
    createBtn.addEventListener('click', create);
    nameInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); create(); } });
    pick.addEventListener('click', () => { chosen = current; close(null); });
    close = openModal({
      title: t('fs.title'),
      body: h('div', { class: 'fs' },
        pathLine, list, newLine,
        h('div', { class: 'set-line fs-foot' }, newBtn, h('span', { class: 'grow' }),
          h('button', { class: 'btn', type: 'button', onclick: () => close(null) }, t('app.cancel')), pick)),
      onClose: () => resolve(chosen),
    });
    load('');
  });
}

registerSettings('backup', 'set.backup', async (box, reload) => {
  const status = await api('GET', '/api/backup/status');
  const folders = status.dirs.map((d) => d.dir);
  // Every change is written to settings.json and applies at once.
  const save = async (changes) => {
    const body = Object.assign({ dirs: folders, hour: status.hour, keep_daily: status.keep_daily, keep_monthly: status.keep_monthly }, changes);
    try {
      await api('PUT', '/api/backup/settings', body);
      toast(t('app.saved'));
    } catch (err) {
      showError(err);
    }
    refreshStatus();
    reload();
  };

  const runNow = h('button', { class: 'btn primary', type: 'button', disabled: !folders.length }, t('set.backup_now'));
  runNow.addEventListener('click', async () => {
    runNow.disabled = true;
    runNow.textContent = t('set.backup_running');
    try {
      const outcome = await api('POST', '/api/backup/run');
      toast(outcome.ok ? t('set.backup_done') : t('error.backup_failed'), !outcome.ok);
    } catch (err) { showError(err); }
    refreshStatus();
    reload();
  });
  const fileInput = h('input', { type: 'file', accept: '.zip', hidden: true });
  const restoreBtn = h('button', { class: 'btn', type: 'button', onclick: () => fileInput.click() }, t('set.restore'));
  fileInput.addEventListener('change', async () => {
    const file = fileInput.files[0];
    fileInput.value = '';
    if (!file) return;
    const yes = await confirmModal(t('set.restore_confirm_title'), t('set.restore_confirm', { file: file.name }), t('set.restore'));
    if (!yes) return;
    restoreBtn.disabled = true;
    restoreBtn.textContent = t('set.restore_running');
    try {
      const summary = await api('POST', '/api/backup/restore', undefined, file);
      openModal({
        title: t('set.restore_confirm_title'),
        body: h('p', null, t('set.restore_done', { members: summary.members, photos: summary.photos, docs: summary.docs, safety: summary.safety_copy })),
        buttons: [{ label: t('app.ok'), primary: true }],
        // Everything on screen is stale after a restore.
        onClose: () => { S.cur = null; location.reload(); },
      });
    } catch (err) {
      showError(err);
      restoreBtn.disabled = false;
      restoreBtn.textContent = t('set.restore');
    }
  });

  const dirLines = status.dirs.length
    ? status.dirs.map((d) => h('div', { class: 'set-line' },
        h('span', { class: 'badge ' + (d.ok ? 'ok' : 'blocked') }, t(d.ok ? 'set.backup_dir_ok' : 'set.backup_dir_bad')),
        h('code', { class: 'grow', title: d.error || '' }, d.dir),
        h('button', { class: 'btn small danger', type: 'button', onclick: () => save({ dirs: folders.filter((x) => x !== d.dir) }) }, t('set.backup_remove'))))
    : [h('p', { class: 'set-help' }, t('set.backup_none'))];
  const addDir = h('button', { class: 'btn', type: 'button' }, t('set.backup_add_dir'));
  addDir.addEventListener('click', async () => {
    const dir = await chooseFolder();
    if (dir && !folders.includes(dir)) save({ dirs: folders.concat([dir]) });
  });

  const hour = h('select', null, Array.from({ length: 24 }, (_, i) => h('option', { value: String(i) }, String(i).padStart(2, '0') + ':00')));
  hour.value = String(status.hour);
  const keepDaily = h('input', { type: 'number', class: 'price', min: '1', max: '365', step: '1', value: String(status.keep_daily) });
  const keepMonthly = h('input', { type: 'number', class: 'price', min: '0', max: '120', step: '1', value: String(status.keep_monthly) });
  const saveSchedule = () => save({ hour: Number(hour.value), keep_daily: Number(keepDaily.value), keep_monthly: Number(keepMonthly.value) });

  setChildren(box,
    h('div', { class: 'set-line' }, runNow, restoreBtn, fileInput),
    h('h3', { style: 'margin:12px 0 6px;font-size:13px' }, t('set.backup_dirs')),
    ...dirLines,
    h('div', { class: 'set-line' }, addDir),
    h('h3', { style: 'margin:12px 0 6px;font-size:13px' }, t('set.backup_schedule_title')),
    h('div', { class: 'kv' },
      h('span', { class: 'k' }, t('set.backup_hour')), h('div', null, hour),
      h('span', { class: 'k' }, t('set.backup_keep_daily')), h('div', null, keepDaily),
      h('span', { class: 'k' }, t('set.backup_keep_monthly')), h('div', null, keepMonthly)),
    h('div', { class: 'set-line', style: 'margin-top:8px' },
      h('button', { class: 'btn', type: 'button', onclick: saveSchedule }, t('app.save'))),
    h('div', { class: 'kv', style: 'margin-top:10px' },
      h('span', { class: 'k' }, t('set.backup_last')),
      h('span', null, status.last_ok ? formatDate(status.last_ok) : t('set.backup_never')),
      status.last_error ? h('span', { class: 'k' }, t('set.backup_last_error')) : null,
      status.last_error ? h('span', null, status.last_error) : null),
    status.encrypted_zip ? h('p', { class: 'set-help' }, t('set.backup_zip_password')) : null,
    status.demo ? h('p', { class: 'set-help' }, t('set.backup_demo_note')) : null);
});

// Language of the interface and the logo.
registerSettings('general', 'set.general', async (box) => {
  const select = h('select', null, S.boot.languages.map((lang) => h('option', { value: lang.code }, lang.name)));
  select.value = S.boot.language;
  select.addEventListener('change', async () => {
    if (isDirty()) {
      toast(t('card.save_first'), true);
      select.value = S.boot.language;
      return;
    }
    try {
      await api('PUT', '/api/language', { code: select.value });
      // Every text on screen changes: start the interface again.
      location.reload();
    } catch (err) {
      select.value = S.boot.language;
      showError(err);
    }
  });
  setChildren(box,
    h('div', { class: 'kv' },
      h('span', { class: 'k' }, t('set.language')), h('div', null, select),
      h('span', null), h('span', { class: 'set-help', style: 'margin:0' }, t('set.language_help')),
      h('span', { class: 'k' }, t('set.gym_name')), h('span', null, S.boot.gym_name + ' · ' + t('set.file_only')),
      h('span', { class: 'k' }, t('set.logo')),
      h('span', { style: 'display:flex;align-items:center;gap:10px' },
        h('img', { class: 'brand-icon', src: 'logo?' + Date.now(), alt: '' }), h('code', null, S.boot.logo_path)),
      h('span', null), h('span', { class: 'set-help', style: 'margin:0' }, t('set.logo_help'))));
});

// --------------------------------------------------------------- keyboard

function isTyping(target) {
  return target && (/^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName) || target.isContentEditable);
}

function onGlobalKey(event) {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
    event.preventDefault();
    if (document.activeElement && document.activeElement.blur && document.activeElement.closest && document.activeElement.closest('#payGrid')) {
      document.activeElement.blur();
    }
    saveAll();
    return;
  }
  if (event.key === 'Escape') {
    if (S.modals.length) { S.modals[S.modals.length - 1].close(null); return; }
    if (document.querySelector('.photo-menu')) { closePhotoMenu(); return; }
    if (document.activeElement === $('search')) { $('search').blur(); $('list').focus(); }
    return;
  }
  if (S.modals.length) return;
  if (event.key === '/' && !isTyping(event.target)) {
    event.preventDefault();
    $('search').focus();
    $('search').select();
  }
}

function onListKey(event) {
  if (event.key === 'ArrowDown') { event.preventDefault(); moveCursor(1); }
  else if (event.key === 'ArrowUp') { event.preventDefault(); moveCursor(-1); }
  else if (event.key === 'PageDown') { event.preventDefault(); moveCursor(10); }
  else if (event.key === 'PageUp') { event.preventDefault(); moveCursor(-10); }
  else if (event.key === 'Enter') {
    const target = S.visible[S.cursor >= 0 ? S.cursor : 0];
    if (target) { event.preventDefault(); openMember(target.id); }
  }
}

// ------------------------------------------------------------------ start

async function start() {
  S.boot = await api('GET', '/api/bootstrap');
  S.dict = S.boot.dict || {};
  document.documentElement.lang = S.boot.language || 'es';
  S.months = t('months.short').split(',');
  S.monthsLong = t('months.long').split(',');
  moneyFormat = new Intl.NumberFormat('es-ES', { style: 'currency', currency: S.boot.currency || 'EUR', useGrouping: 'always' });
  moneyFormatShort = new Intl.NumberFormat('es-ES', { style: 'currency', currency: S.boot.currency || 'EUR', maximumFractionDigits: 0, useGrouping: 'always' });

  document.title = S.boot.gym_name;
  $('gymName').textContent = S.boot.gym_name;
  $('demoBadge').hidden = !S.boot.demo;
  $('demoBadge').textContent = t('app.demo');
  $('search').placeholder = t('list.search');
  $('newMember').textContent = t('list.new');
  $('settingsBtn').title = t('top.settings');
  $('settingsBtn').setAttribute('aria-label', t('top.settings'));

  $('search').addEventListener('input', (e) => { S.query = e.target.value; S.cursor = S.query ? 0 : -1; renderList(true); });
  $('list').addEventListener('scroll', () => drawRows());
  window.addEventListener('resize', () => drawRows());
  $('search').addEventListener('keydown', onListKey);
  $('list').addEventListener('keydown', onListKey);
  $('list').addEventListener('click', (e) => {
    const row = e.target.closest('.row');
    if (!row) return;
    S.cursor = Number(row.dataset.index);
    openMember(Number(row.dataset.id));
  });
  $('newMember').addEventListener('click', newMember);
  $('printList').title = t('list.print');
  $('printList').setAttribute('aria-label', t('list.print'));
  $('printList').addEventListener('click', printList);
  $('statsToggle').addEventListener('click', () => toggleStats());
  $('settingsBtn').addEventListener('click', () => openSettings());
  // An indicator that asks for attention leads to its settings section.
  $('gateIndicator').addEventListener('click', (e) => { if (e.currentTarget.classList.contains('action')) openSettings('gate'); });
  $('backupIndicator').addEventListener('click', (e) => { if (e.currentTarget.classList.contains('action')) openSettings('backup'); });
  $('photoFile').addEventListener('change', (e) => { if (e.target.files[0]) uploadPhoto(e.target.files[0]); e.target.value = ''; });
  $('docFile').addEventListener('change', (e) => { uploadDocs(Array.from(e.target.files)); e.target.value = ''; });
  document.addEventListener('keydown', onGlobalKey);
  document.addEventListener('click', closePhotoMenu);
  window.addEventListener('beforeunload', (e) => { if (isDirty()) { e.preventDefault(); e.returnValue = ''; } });

  await loadCatalogs();
  await loadOverview();
  toggleStats(false, true);
  renderCard();
  refreshStatus();
  refreshIntake();

  // Statuses change on their own (deadlines, midnight, reader): refresh quietly.
  setInterval(() => { loadOverview().catch(() => {}); refreshStatus(); refreshIntake(); }, 60000);
}

start().catch((err) => {
  document.getElementById('cardPane').textContent = String(err.message || err);
});
