/* CoreSwift console module: trash
 * THE TRASH (David 2026-12-31): deleted contacts and deals stay restorable for 30 days.
 * One screen: what was deleted, who deleted it, when it goes for good, and one Restore button.
 * Admin-only, and a machine credential is refused by the server (an API key cannot open this).
 */

let TR_ROWS = [];
let TR_MSG = '';
let TR_ERR = '';
let TR_RETENTION = 30;

function trWhen(iso) {
  if (!iso) return '—';
  try { return new Date(iso).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }); }
  catch (_) { return String(iso); }
}

function trDays(iso) {
  if (!iso) return '';
  try {
    const d = Math.ceil((new Date(iso).getTime() - Date.now()) / 86400000);
    return d > 0 ? d + ' day' + (d === 1 ? '' : 's') + ' left' : 'gone';
  } catch (_) { return ''; }
}

function trashShell() {
  return '<h2>Trash</h2>' +
    '<p class="config-desc" id="trGuideLine">Everything deleted from Contacts or Deals in the last 30 days: what it was called, who deleted it, when it goes for good — and a Restore button. Restoring puts the record back; it does not restart the automations the delete stopped.</p>' +
    '<div id="trWrap" data-ops="trash"><div class="loading-wrap"><div class="spinner"></div> Loading the Trash...</div></div>';
}

async function trashLoad() {
  const wrap = document.getElementById('trWrap');
  if (!wrap) return;
  TR_ERR = '';
  try {
    const res = await API.get('/trash');
    TR_ROWS = res.records || [];
    TR_RETENTION = res.retention_days || 30;
    trashRender();
  } catch (e) {
    TR_ERR = e.message || 'The Trash could not be read';
    TR_ROWS = [];
    trashRender();
  }
}

function trashRender() {
  const wrap = document.getElementById('trWrap');
  if (!wrap) return;
  let html = '';
  if (TR_MSG) html += '<div class="card" style="margin-bottom:12px"><div class="card-body"><p style="margin:0" data-ops="trash-message">' + escapeHtml(TR_MSG) + '</p></div></div>';
  if (TR_ERR) html += '<div class="card" style="margin-bottom:12px;border-left:4px solid var(--error,#ef4444)"><div class="card-body"><p style="margin:0" data-ops="trash-error">' + escapeHtml(TR_ERR) + '</p></div></div>';

  let rows = '';
  if (!TR_ROWS.length) {
    rows = '<p style="margin:0;color:var(--text-secondary)">Nothing deleted in the last ' + TR_RETENTION + ' days.</p>';
  } else {
    rows = '<div style="display:grid;gap:6px">' + TR_ROWS.map(function (r) {
      return '<div data-ops="trash-row" data-id="' + escapeHtmlAttr(r.id) + '" data-kind="' + escapeHtmlAttr(r.kind) + '" style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid var(--border,#eee)">' +
        '<div><b>' + escapeHtml(r.label || '(no name)') + '</b> <span style="color:var(--text-secondary);font-size:12px">· ' + escapeHtml(r.kind === 'deal' ? 'Deal' : 'Contact') + '</span>' +
          '<div style="font-size:12px;color:var(--text-secondary)">Deleted ' + escapeHtml(trWhen(r.deleted_at)) +
            (r.deleted_by_name ? ' by ' + escapeHtml(r.deleted_by_name) : '') +
            ' · ' + escapeHtml(trDays(r.purge_after)) + '</div></div>' +
        '<div><button class="btn btn-secondary btn-sm" data-ops="trash-restore" onclick="trRestore(\'' + escapeHtmlAttr(r.id) + '\')">Restore</button></div>' +
      '</div>';
    }).join('') + '</div>';
  }
  html += card('🗑 Deleted in the last ' + TR_RETENTION + ' days', rows);
  wrap.innerHTML = html;
}

async function trRestore(id) {
  try {
    const res = await API.post('/trash/' + id + '/restore', {});
    TR_MSG = 'Restored: ' + (res.label || 'the record') + '. It is back where it was.';
    await trashLoad();
  } catch (e) { TR_MSG = e.message || 'That record could not be restored'; trashRender(); }
}

TAB_RENDERERS['trash'] = trashShell;
TAB_LOADERS['trash'] = trashLoad;
