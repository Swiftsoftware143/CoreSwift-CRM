/* CoreSwift console module: milestones (audit gap 12.8)
 * Ready-made playbooks that react to what customers actually do. Two switches sit at the top and both
 * start OFF: sending messages to customers, and closing deals nobody answered. Tasks for the team work
 * as soon as a playbook is on.
 */
const MS = { d: null, edit: null };

TAB_RENDERERS['milestones'] = function () {
  return pageHeader('Milestones', 'Follow up when something real happens: a purchase, a finished setup, a quiet account, a year together',
    '<button class="btn btn-secondary btn-sm" onclick="TAB_LOADERS[\'milestones\']()">Refresh</button>') + '<div id="msBody" style="display:grid;grid-template-columns:minmax(0,1fr);gap:14px"><div class="loading-wrap"><div class="spinner"></div></div></div>';
};
TAB_LOADERS['milestones'] = async function () {
  const el = document.getElementById('msBody');
  if (!el) return;
  let soon;
  try {
    const r = await Promise.all([API.get('/milestones'), API.get('/milestones/closing-soon')]);
    MS.d = r[0]; soon = r[1];
  } catch (e) { el.innerHTML = card('', '<p style="margin:0">' + escapeHtml(e.message) + '</p>'); return; }
  const s = MS.d.settings, list = MS.d.playbooks;
  const sw = function (id, on, title, text) {
    return '<label style="display:flex;gap:12px;align-items:flex-start;padding:8px 0"><input type="checkbox" id="' + id + '" style="width:auto;margin-top:4px"' + (on ? ' checked' : '') + ' onchange="msSwitch(this)">' +
      '<span><strong>' + title + '</strong><br><span class="config-desc">' + text + '</span></span></label>';
  };
  const cats = []; list.forEach(function (p) { if (cats.indexOf(p.category) < 0) cats.push(p.category); });
  const missing = list.some(function (p) { return !p.installed; });
  el.innerHTML =
    card('Switches', sw('msSend', s.sending_enabled, 'Send messages to customers', 'Off: playbooks run and create tasks, but no email or text goes out. On: messages go out inside your sending hours and message cap.') +
      sw('msClose', s.auto_close_enabled, 'Close deals nobody answered', 'On: a quoted deal with no answer after 21 days is marked "Lost, no response". A reply opens it again.')) +
    (soon.auto_close_enabled && soon.deals.length ? card('Closing in the next 3 days', soon.deals.map(function (x) {
      return '<div style="display:flex;gap:10px;align-items:center;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid var(--border)"><span style="flex:1;min-width:160px">' + escapeHtml(x.deal) + '<br><span class="config-desc">' + escapeHtml(new Date(x.closes_at).toLocaleDateString()) + '</span></span>' +
        '<button class="btn btn-secondary btn-sm" onclick="msDo(\'POST\',\'/milestones/runs/' + x.run_id + '/stop\',null,\'It stays open\')">Keep open</button></div>';
    }).join('')) : '') +
    cats.map(function (c) { return card(escapeHtml(c), list.filter(function (p) { return p.category === c; }).map(msRow).join('')); }).join('') +
    (missing ? '<p><button class="btn btn-primary btn-sm" onclick="msDo(\'POST\',\'/milestones/all/install\',{},\'All playbooks added as drafts\')">Add every playbook as a draft</button></p>' : '') +
    card('Your words', '<p class="config-desc" style="margin-top:0">These fill the gaps in the messages. A message with a blank gap is held and you get a task, so nothing half-written goes out.</p>' +
      MS.d.account_fields.map(function (f, i) {
        return '<div class="form-group"><label for="msF' + i + '">' + escapeHtml(f) + (f === 'Comeback offer' ? ' (optional)' : '') + '</label><textarea rows="2" id="msF' + i + '">' + escapeHtml(s.fields[f] || '') + '</textarea></div>';
      }).join('') +
      '<div class="form-group"><label for="msTopics">Topics people can choose to hear about, separated by commas</label><input type="text" id="msTopics" value="' + escapeHtmlAttr(s.topics.join(', ')) + '" placeholder="Offers, Tips, News"><small class="config-desc">Each choice is saved on the contact as a tag, such as "Topic: Offers".</small></div>' +
      '<div class="form-group"><label for="msLimit">Most new people a day for playbooks that run by the calendar</label><input type="number" id="msLimit" min="1" max="1000" style="max-width:140px" value="' + s.daily_enroll_limit + '"></div>',
      '<button class="btn btn-primary btn-sm" onclick="msSaveWords()">Save your words</button>') +
    card('What happened lately', MS.d.recent.length ? MS.d.recent.map(function (r) {
      const last = r.log[r.log.length - 1];
      return '<div style="padding:8px 0;border-bottom:1px solid var(--border)"><strong>' + escapeHtml(r.playbook) + '</strong>' + (r.who ? ' for ' + escapeHtml(r.who) : '') +
        '<div class="config-desc">' + escapeHtml(new Date(r.started_at).toLocaleString()) + '. ' + escapeHtml(r.reason ? 'Stopped: ' + r.reason : last ? last.outcome.charAt(0).toUpperCase() + last.outcome.slice(1) : 'Waiting for the first step') + '</div></div>';
    }).join('') : '<p class="config-desc" style="margin:0">Nothing yet. A playbook reacts to what happens after you turn it on, never to old records.</p>');
};
function msRow(p) {
  const badge = p.on ? '<span class="badge badge-success">On</span>' : p.installed ? '<span class="badge badge-muted">Draft</span>' : '<span class="badge badge-muted">Not added</span>';
  const btn = function (k, label, js) { return '<button class="btn btn-' + k + ' btn-sm" onclick="' + js + '">' + label + '</button>'; };
  return '<div style="padding:12px 0;border-bottom:1px solid var(--border)"><div style="display:flex;gap:10px;align-items:flex-start;flex-wrap:wrap"><div style="flex:1;min-width:220px"><strong>' + escapeHtml(p.name) + '</strong> ' + badge +
    '<div class="config-desc">' + escapeHtml(p.about) + '</div><div class="config-desc">Starts: ' + escapeHtml(p.starts.replace(/\.$/, '')) + '. Stops: ' + escapeHtml(p.stops.replace(/\.$/, '')) + '.' + (p.started_30_days ? ' ' + p.started_30_days + ' started in 30 days.' : '') + '</div>' +
    (p.installed && p.missing.length ? '<div style="font-size:13px;color:var(--warning);margin-top:4px">Fill in first: ' + escapeHtml(p.missing.join(', ')) + '</div>' : '') + '</div>' +
    '<div style="display:flex;gap:6px;flex-wrap:wrap">' + (!p.installed ? btn('secondary', 'Add', "msDo('POST','/milestones/" + p.code + "/install',{},'Added as a draft')") :
      btn('ghost', 'Edit', "msEdit('" + p.code + "')") + (p.on ? btn('secondary', 'Turn off', "msDo('POST','/milestones/" + p.code + "/turn-off',{},'Turned off')") : btn('primary', 'Turn on', "msOn('" + p.code + "')"))) + '</div></div></div>';
}
async function msDo(method, path, body, ok) {
  try { const r = await API.call(method, path, body || {}); closeModal(); toast((r && r.note) || ok, 'success'); await TAB_LOADERS['milestones'](); return true; }
  catch (e) { toast(e.message, 'error'); return false; }
}
function msOn(code) {
  const p = MS.d.playbooks.find(function (x) { return x.code === code; });
  if (!p.check) { msDo('POST', '/milestones/' + code + '/turn-on', { confirm: true }, 'On'); return; }
  showModal('Before you turn this on', '<p>' + escapeHtml(p.check) + '</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Not yet</button><button class="btn btn-primary" onclick="msDo(\'POST\',\'/milestones/' + code + '/turn-on\',{confirm:true},\'On\')">Turn on</button>');
}
async function msSwitch(el) {
  const send = el.id === 'msSend';
  if (el.checked && !confirmThen(send ? 'Playbooks that are on will start sending email and texts to customers. Turn sending on?' : 'Deals with no answer after 21 days will be marked lost by themselves. Turn this on?')) { el.checked = false; return; }
  const b = {}; b[send ? 'sending_enabled' : 'auto_close_enabled'] = el.checked;
  if (!await msDo('PUT', '/milestones/settings', b, 'Saved')) el.checked = !el.checked;
}
function msSaveWords() {
  const f = {}; MS.d.account_fields.forEach(function (n, i) { f[n] = document.getElementById('msF' + i).value; });
  msDo('PUT', '/milestones/settings', { fields: f, topics: document.getElementById('msTopics').value.split(',').map(function (x) { return x.trim(); }).filter(Boolean), daily_enroll_limit: parseInt(document.getElementById('msLimit').value, 10) || 25 }, 'Saved');
}
const MS_NUMBERS = { lead_days: 'Days before the reorder date', min_orders_for_average: 'Orders needed before using the customer\'s own rhythm', quiet_days: 'Days without activity', default_stage_limit_days: 'Days a deal may sit still', drop_percent: 'Drop in usage, in percent', compare_days: 'Days to compare', threshold: 'Lead score that counts as hot' };
function msEdit(code) {
  const p = MS.d.playbooks.find(function (x) { return x.code === code; });
  MS.edit = p;
  const nums = Object.keys(MS_NUMBERS).filter(function (k) { return k in p.settings; });
  const goals = (p.settings.goals || []).map(function (g) { return g.metric + ' = ' + g.value; }).join('\n');
  showModal('Edit ' + escapeHtml(p.name),
    '<div class="form-group"><label for="msName">Name</label><input type="text" id="msName" value="' + escapeHtmlAttr(p.name) + '"></div>' +
    nums.map(function (k) { return '<div class="form-group"><label for="msN_' + k + '">' + MS_NUMBERS[k] + '</label><input type="number" min="1" id="msN_' + k + '" style="max-width:140px" value="' + p.settings[k] + '"></div>'; }).join('') +
    (code === 'usage-goal' ? '<div class="form-group"><label for="msGoals">Goals, one per line, like: bookings = 100</label><textarea rows="3" id="msGoals">' + escapeHtml(goals) + '</textarea></div>' : '') +
    (p.steps.some(function (s) { return s.body.indexOf('[Thank-you gift]') >= 0; }) ? '<div class="form-group"><label for="msGift">Thank-you gift (optional)</label><select id="msGift"><option value="">No gift</option>' +
      MS.d.gifts.map(function (g) { return '<option value="' + g.id + '"' + (p.settings.gift && p.settings.gift.id === g.id ? ' selected' : '') + '>' + escapeHtml(g.name) + '</option>'; }).join('') + '</select>' + (MS.d.gifts.length ? '' : '<small class="config-desc">Connect IncentiveSwift to choose a gift.</small>') + '</div>' : '') +
    p.steps.map(function (s, i) {
      if (s.channel === 'close_deal' || s.channel === 'stop_marketing') return '<p class="config-desc"><strong>' + escapeHtml(s.when) + ':</strong> ' + (s.channel === 'close_deal' ? 'the deal closes as "Lost, no response", if that switch is on.' : 'marketing email stops for people who never answered.') + '</p>';
      const what = { email: 'Email', text: 'Text', task: s.to === 'manager' ? 'Task for a manager' : 'Task for the owner' }[s.channel];
      return '<fieldset style="border:1px solid var(--border);border-radius:10px;padding:12px;margin:0 0 12px"><legend style="font-size:13px;padding:0 6px"><strong>' + what + '</strong>, ' + escapeHtml(s.when) + '</legend>' +
        (s.channel === 'email' ? '<div class="form-group"><label for="msS' + i + '">Subject</label><input type="text" id="msS' + i + '" value="' + escapeHtmlAttr(s.subject) + '"></div>' : '') +
        '<div class="form-group" style="margin:0"><label for="msB' + i + '">' + (s.channel === 'task' ? 'What to do' : 'Message') + '</label><textarea rows="' + (s.channel === 'email' ? 8 : 3) + '" id="msB' + i + '">' + escapeHtml(s.body) + '</textarea></div></fieldset>';
    }).join(''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="msEditSave()">Save</button>', true);
}
function msEditSave() {
  const p = MS.edit, val = function (id) { const e = document.getElementById(id); return e ? e.value : undefined; };
  const settings = {};
  Object.keys(MS_NUMBERS).forEach(function (k) { if (val('msN_' + k) !== undefined) settings[k] = parseInt(val('msN_' + k), 10); });
  if (val('msGoals') !== undefined) {
    const bad = [];
    settings.goals = val('msGoals').split('\n').filter(function (l) { return l.trim(); }).map(function (l) {
      const m = l.match(/^\s*(.+?)\s*=\s*([0-9][0-9,.]*)\s*$/);
      if (!m) { bad.push(l); return null; }
      return { metric: m[1], value: parseFloat(m[2].replace(/,/g, '')), name: m[2] + ' ' + m[1] };
    });
    if (bad.length) { toast('Write goals like: bookings = 100', 'error'); return; }
  }
  const b = { name: val('msName'), settings: settings, steps: p.steps.map(function (s, i) { return { id: s.id, subject: val('msS' + i) || '', body: val('msB' + i) || '' }; }) };
  if (val('msGift') !== undefined) b.gift_campaign_id = val('msGift');
  msDo('PUT', '/milestones/' + p.code, b, 'Saved');
}
