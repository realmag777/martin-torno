'use strict';

/* Settings sections: import from the old program and export. Uses the
 * helpers of app.js. */

// "import.warn_date|05/13/2019" -> translated text with the value inserted.
function importMessage(code) {
  const [key, value] = String(code).split('|');
  return t(key, { v: value === undefined ? '' : value });
}

function fieldLabel(field) {
  return t(field.label);
}

// "tlf: 600 → 611" -> "Tlf: 600 → 611": show the card label of the field.
function importChange(change) {
  const at = change.indexOf(': ');
  if (at < 0) return change;
  const field = change.slice(0, at);
  const known = { activo: 'card.activo' };
  const key = known[field] || 'f.' + field;
  return (Object.prototype.hasOwnProperty.call(S.dict, key) ? t(key) : field) + change.slice(at);
}

registerSettings('import', 'set.import', async (box) => {
  const state = { step: 'choose', info: null, targets: [], preview: null };

  const fileInput = h('input', { type: 'file', accept: '.csv,.txt,.xls,.xlsx', hidden: true });
  fileInput.addEventListener('change', async () => {
    const file = fileInput.files[0];
    fileInput.value = '';
    if (!file) return;
    try {
      const url = '/api/import/upload?kind=members&name=' + encodeURIComponent(file.name);
      state.info = await api('POST', url, undefined, file);
      // One target (or none) per file column.
      state.targets = state.info.headers.map(() => '');
      for (const field of Object.keys(state.info.mapping)) state.targets[state.info.mapping[field]] = field;
      state.step = 'map';
      render();
    } catch (err) { showError(err); }
  });

  const mappingBody = () => {
    const mapping = {};
    state.targets.forEach((field, column) => { if (field) mapping[field] = column; });
    return { session: state.info.session, mapping };
  };

  const renderChoose = () => {
    setChildren(box, 
      h('p', { class: 'set-help' }, t('import.intro')),
      h('div', { class: 'set-line', style: 'margin-top:10px' },
        h('button', { class: 'btn primary', type: 'button', onclick: () => fileInput.click() }, t('import.choose_file')),
        fileInput));
  };

  const renderMap = () => {
    const info = state.info;
    const rows = info.headers.map((header, column) => {
      const select = h('select', null,
        h('option', { value: '' }, t('import.ignore')),
        info.fields.map((field) => h('option', { value: field.key }, fieldLabel(field))));
      select.value = state.targets[column];
      select.addEventListener('change', () => {
        // A target field can come from one column only.
        if (select.value) state.targets = state.targets.map((field) => (field === select.value ? '' : field));
        state.targets[column] = select.value;
        renderMap();
      });
      const sample = info.sample.map((row) => row[column]).filter(Boolean).slice(0, 2).join(' · ');
      return h('tr', null, h('td', null, h('b', null, header || '—')), h('td', { class: 'hist-change' }, sample), h('td', null, select));
    });
    setChildren(box, 
      h('p', null, h('b', null, t('import.file_info', { file: info.file_name, rows: info.rows }))),
      h('p', { class: 'set-help' }, t('import.mapping_title')),
      h('div', { class: 'scroll', style: 'max-height:300px' }, h('table', { class: 'tbl' },
        h('thead', null, h('tr', null, h('th', null, t('import.column')), h('th', null, t('import.sample')), h('th', null, t('import.target')))),
        h('tbody', null, rows))),
      h('div', { class: 'set-line', style: 'margin-top:10px' },
        h('button', { class: 'btn', type: 'button', onclick: () => { state.step = 'choose'; render(); } }, t('import.back')),
        h('button', {
          class: 'btn primary', type: 'button',
          onclick: async () => {
            try {
              state.preview = await api('POST', '/api/import/preview', mappingBody());
              state.step = 'preview';
              render();
            } catch (err) { showError(err); }
          },
        }, t('import.preview'))));
  };

  const renderPreview = () => {
    const preview = state.preview;
    const badge = { create: 'ok', update: 'gracia', skip: 'baja' };
    const rows = preview.rows.map((row) =>
      h('tr', null,
        h('td', { class: 'num' }, row.line),
        h('td', null, h('span', { class: 'badge ' + badge[row.action] }, t('import.action_' + row.action))),
        h('td', null, row.title),
        h('td', { class: 'hist-change' },
          row.changes.map((change) => h('div', null, importChange(change))),
          row.warnings.map((warning) => h('div', { style: 'color:var(--warn-text)' }, importMessage(warning))))));
    const nothing = preview.summary.created + preview.summary.updated === 0;
    setChildren(box, 
      h('p', null, h('b', null, t('import.summary', preview.summary))),
      preview.truncated ? h('p', { class: 'set-help' }, t('import.truncated')) : null,
      h('div', { class: 'scroll', style: 'max-height:300px' }, h('table', { class: 'tbl' },
        h('thead', null, h('tr', null,
          h('th', { class: 'num' }, t('import.line')), h('th', null, t('import.action')),
          h('th', null, t('import.row')), h('th', null, t('import.detail')))),
        h('tbody', null, rows))),
      h('div', { class: 'set-line', style: 'margin-top:10px' },
        h('button', { class: 'btn', type: 'button', onclick: () => { state.step = 'map'; render(); } }, t('import.back')),
        h('button', {
          class: 'btn primary', type: 'button', disabled: nothing,
          onclick: async (event) => {
            event.target.disabled = true;
            try {
              const summary = await api('POST', '/api/import/apply', mappingBody());
              state.step = 'done';
              state.done = summary;
              render();
            } catch (err) { showError(err); event.target.disabled = false; }
          },
        }, t('import.apply'))));
  };

  const renderDone = () => {
    setChildren(box, 
      h('p', null, h('b', null, t('import.done', state.done))),
      h('div', { class: 'set-line' },
        h('button', { class: 'btn', type: 'button', onclick: () => { state.step = 'choose'; state.info = null; render(); } }, t('import.back'))));
  };

  function render() {
    if (state.step === 'map') renderMap();
    else if (state.step === 'preview') renderPreview();
    else if (state.step === 'done') renderDone();
    else renderChoose();
  }
  render();
});

// Export: CSV files for Excel and the full copy in JSON.
registerSettings('export', 'set.export', async (box) => {
  const which = h('select', null, [
    ['todos', t('export.which_all')], ['activos', t('export.which_active')], ['deudores', t('list.deudores')],
    ['bloqueados', t('list.bloqueados')], ['bajas', t('list.bajas')],
  ].map(([value, label]) => h('option', { value }, label)));
  const thisYear = Number(S.boot.today.slice(0, 4));
  const year = h('select', null, Array.from({ length: 8 }, (_, i) => h('option', { value: String(thisYear + 1 - i) }, String(thisYear + 1 - i))));
  year.value = String(thisYear);
  const membersLink = h('a', { class: 'btn primary', download: '' }, t('export.download'));
  const paymentsLink = h('a', { class: 'btn primary', download: '' }, t('export.download'));
  const refresh = () => {
    membersLink.href = '/api/export/members.csv?which=' + encodeURIComponent(which.value);
    paymentsLink.href = '/api/export/payments.csv?year=' + encodeURIComponent(year.value);
  };
  which.addEventListener('change', refresh);
  year.addEventListener('change', refresh);
  refresh();
  const title = (key) => h('h3', { style: 'margin:12px 0 6px;font-size:13px' }, t(key));
  setChildren(box,
    h('p', { class: 'set-help', style: 'margin-top:0' }, t('export.intro')),
    title('export.members_title'),
    h('div', { class: 'set-line' }, which, membersLink),
    h('p', { class: 'set-help' }, t('export.members_help')),
    title('export.payments_title'),
    h('div', { class: 'set-line' }, year, paymentsLink),
    h('p', { class: 'set-help' }, t('export.payments_help')),
    title('export.all_title'),
    h('div', { class: 'set-line' }, h('a', { class: 'btn', href: '/api/backup/export-json', download: '' }, t('set.export_json'))),
    h('p', { class: 'set-help' }, t('set.export_help')));
});
