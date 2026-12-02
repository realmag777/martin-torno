'use strict';

/* Settings section for the access reader: state, connection test, pending
 * changes with confirmation, last commands. Uses the helpers of app.js. */

function gateStateBadge(state) {
  const cls = { connected: 'ok', offline: 'blocked', dry_run: 'gracia', disabled: 'baja' }[state] || 'baja';
  return h('span', { class: 'badge ' + cls }, t('gate.' + (state || 'disabled')));
}

registerSettings('gate', 'set.gate', async (box, reload) => {
  const data = await api('GET', '/api/gate/status');
  const status = data.status;

  const run = (label, url, onDone) => {
    const button = h('button', { class: 'btn', type: 'button' }, label);
    button.addEventListener('click', async () => {
      button.disabled = true;
      try {
        onDone(await api('POST', url));
      } catch (err) { showError(err); }
      refreshStatus();
      reload();
    });
    return button;
  };

  const testBtn = run(t('gateui.test'), '/api/gate/test', (result) => {
    if (result.ok) {
      const d = result.device;
      toast(t('gateui.test_ok', { model: d.model || '?', firmware: d.firmware || '?', users: d.users === null ? '?' : d.users }));
    } else {
      toast(t('gateui.test_fail', { error: result.error }), true);
    }
  });
  const usersBtn = run(t('gateui.read_users'), '/api/gate/refresh-users', (result) => {
    if (result.ok) toast(t('gateui.read_users_ok', { n: result.users }));
    else toast(t('gateui.test_fail', { error: result.error }), true);
  });
  const syncBtn = run(t('gateui.sync_now'), '/api/gate/sync', (report) => {
    toast(t('gateui.sync_done', { applied: report.applied, failed: report.failed, pending: report.pending }), Boolean(report.error));
  });

  const disable = status.pending.filter((p) => !p.enable);
  const enable = status.pending.filter((p) => p.enable);
  let pendingBox = null;
  if (status.pending.length) {
    const names = (list) => list.slice(0, 40).map((p) => p.name).join(', ')
      + (list.length > 40 ? '…' : '');
    pendingBox = h('div', { class: 'panel notice', style: 'margin:10px 0' },
      h('p', { style: 'margin:0 0 6px' }, h('b', null, t('gateui.pending_summary', { disable: disable.length, enable: enable.length }))),
      disable.length ? h('p', { class: 'hist-change', style: 'margin:2px 0' }, h('b', null, t('gateui.will_disable') + ': '), names(disable)) : null,
      enable.length ? h('p', { class: 'hist-change', style: 'margin:2px 0' }, h('b', null, t('gateui.will_enable') + ': '), names(enable)) : null,
      status.awaiting_confirmation
        ? h('div', { class: 'set-line', style: 'margin:8px 0 0' },
            (() => {
              const apply = run(t('gateui.apply'), '/api/gate/apply', (report) => {
                toast(t('gateui.sync_done', { applied: report.applied, failed: report.failed, pending: report.pending }), Boolean(report.error));
              });
              apply.classList.add('primary');
              return apply;
            })(),
            h('span', { class: 'set-help', style: 'margin:0' }, t('gateui.confirm_help', { n: data.bulk_confirm_from })))
        : h('p', { class: 'set-help', style: 'margin:6px 0 0' }, t('gateui.pending_retry')));
  }

  const device = status.device;
  const eventRows = data.events.map((e) =>
    h('tr', null,
      h('td', null, formatDate(e.at)),
      h('td', null, e.member || '—'),
      h('td', null, e.device_user_id),
      h('td', null, t('gateui.cmd_' + e.command)),
      h('td', null, h('span', { class: 'badge ' + ({ ok: 'ok', dry_run: 'gracia', error: 'blocked', offline: 'blocked' }[e.result] || 'baja') }, t('gateui.res_' + e.result))),
      h('td', { class: 'hist-change' }, e.detail)));

  setChildren(box, 
    h('div', { class: 'kv' },
      h('span', { class: 'k' }, t('gateui.state')), h('span', null, gateStateBadge(status.state || (data.enabled ? (data.dry_run ? 'dry_run' : 'offline') : 'disabled'))),
      h('span', { class: 'k' }, t('gateui.address')), h('span', null, data.driver + ' · ' + data.address + ' · ' + t('set.file_only')),
      device ? h('span', { class: 'k' }, t('gateui.device')) : null,
      device ? h('span', null, [device.model, device.firmware, device.serial].filter(Boolean).join(' · ')
        + (device.users !== null ? ' · ' + t('gateui.users_on_device', { n: device.users }) : '')) : null,
      status.last_ok ? h('span', { class: 'k' }, t('gateui.last_ok')) : null,
      status.last_ok ? h('span', null, formatDate(status.last_ok)) : null,
      status.last_error ? h('span', { class: 'k' }, t('gateui.last_error')) : null,
      status.last_error ? h('span', { style: 'color:var(--bad)' }, status.last_error) : null),
    !data.enabled ? h('p', { class: 'set-help' }, t('gateui.disabled_help')) : null,
    data.enabled && data.dry_run ? h('p', { class: 'set-help' }, t('gateui.dry_run_help')) : null,
    h('div', { class: 'set-line', style: 'margin-top:8px' }, testBtn, usersBtn, data.enabled ? syncBtn : null),
    pendingBox,
    h('h3', { style: 'margin:10px 0 4px;font-size:13px' }, t('gateui.events')),
    data.events.length
      ? h('div', { class: 'scroll', style: 'max-height:200px' }, h('table', { class: 'tbl' },
          h('thead', null, h('tr', null,
            h('th', null, t('history.when')), h('th', null, t('stats.member')), h('th', null, t('gateui.user')),
            h('th', null, t('gateui.command')), h('th', null, t('gateui.result')), h('th', null, t('import.detail')))),
          h('tbody', null, eventRows)))
      : h('p', { class: 'set-help' }, t('gateui.no_events')));
});
