/* CoreSwift console module: approvals
 *
 * THE OPERATOR AGENTS' ONE QUEUE (kanban t_ab92eb5a). Every draft an agent has written lands here —
 * content, outreach, podcast or ads, on any channel — with who wrote it, what it says and when. A
 * person presses Approve or Decline. APPROVING IS THE ONLY THING THAT SENDS: email and newsletter
 * queue through the app's one mail path (so delivery status shows on this same screen), and every
 * other channel is approved as copy-out and says so in words.
 *
 * Every control calls the same /api/agent-drafts route an issued `csk_` key reaches, so the console
 * is the first door and never a second implementation. Nothing here is a mock: a failed call paints
 * the app's own sentence.
 */

/* The per-screen guide lives in modules/guide.js beside every other screen's entry: guide.js
 * ASSIGNS `window.appGuidePages`, so an entry set here would be wiped when it loads. */

const APPROVALS = { drafts: [], agents: [], loaded: false };

function apChannelLabel(ch) {
  const map = {
    email: 'Email', newsletter: 'Newsletter', linkedin: 'LinkedIn',
    blog: 'Blog', podcast: 'Podcast', ads: 'Ad copy'
  };
  return map[ch] || ch;
}

/* Does approving this draft send something? Only these two channels have a transport in this app;
   every other channel is copy-out, which the screen says in words so nobody waits for a post. */
function apChannelSends(ch) { return ch === 'email' || ch === 'newsletter'; }

function apAudience(a) {
  if (!a || typeof a !== 'object') return 'No audience';
  if (a.label) return String(a.label);
  if (a.contact_id) return 'Contact ' + String(a.contact_id).slice(0, 8);
  if (a.list_id) return 'List ' + String(a.list_id).slice(0, 8);
  if (Array.isArray(a.recipients)) {
    const n = a.recipients.length;
    return n === 1 ? String(a.recipients[0]) : n + ' recipients';
  }
  return 'No audience';
}

function apWhen(iso) {
  if (!iso) return '—';
  try {
    const d = new Date(iso);
    return d.toLocaleString(undefined, {
      month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'
    });
  } catch (_) { return String(iso); }
}

function apDelivery(row) {
  if (!apChannelSends(row.channel)) {
    return row.status === 'approved'
      ? '<span class="badge badge-success">approved — copy-out, nothing sent</span>'
      : '<span class="badge badge-muted">' + fh(row.status) + '</span>';
  }
  if (!row.sent_message_id) return '<span class="badge badge-muted">not queued</span>';
  const s = (row.delivery_status || 'queued').toLowerCase();
  const badge = (s === 'sent' || s === 'delivered')
    ? '<span class="badge badge-success">' + fh(s) + '</span>'
    : (s === 'failed' || s === 'bounced' || s === 'error')
      ? '<span class="badge badge-danger">' + fh(s) + '</span>'
      : '<span class="badge badge-warning">' + fh(s) + '</span>';
  return badge + (row.delivered_at ? ' <span style="color:var(--text-secondary)">' + fh(apWhen(row.delivered_at)) + '</span>' : '') +
    (row.delivery_error ? '<div style="color:var(--bad);font-size:12px">' + fh(row.delivery_error) + '</div>' : '');
}

function apAgentStrip() {
  if (!APPROVALS.agents.length) return '';
  const rows = APPROVALS.agents.map(function (a) {
    const capLeft = Math.max(0, a.daily_cap - a.drafts_24h);
    return [
      '<strong>' + fh(a.display_name) + '</strong>' + (a.enabled ? '' : ' <span class="badge badge-muted">off</span>'),
      a.drafts_24h + ' / ' + a.daily_cap + ' drafts (24h)',
      capLeft + ' left today',
      a.waiting + ' waiting',
      a.approved_today + ' approved',
      a.sent_today + ' sent',
      a.declined_today + ' declined',
      a.tokens_today.toLocaleString() + ' / ' + a.monthly_token_cap.toLocaleString() + ' tokens this month',
      (a.est_spend_usd >= 0.01 ? '≈ $' + a.est_spend_usd.toFixed(2)
        : (a.tokens_today > 0 ? '< $0.01' : '≈ $0.00')) + ' today'
    ];
  });
  return card('Your agents — what each one may write today',
    '<p style="margin:0 0 8px;color:var(--text-secondary);font-size:13px">' +
      'The caps here are the caps the app enforces: an agent that has used its daily drafts, or its monthly tokens, is refused with a sentence instead of writing another one.' +
    '</p>' +
    dataTable(['Agent', 'Drafts (24h)', 'Cap left', 'Waiting', 'Approved today', 'Sent today', 'Declined today', 'Tokens this month', 'Est. spend today'], rows, 'No agents configured for this workspace.'),
    '', 'apAgentStrip');
}

function apRowActions(row) {
  if (row.status !== 'draft') {
    return '';
  }
  return '<button class="btn btn-primary btn-xs" onclick="apApprove(\'' + row.id + '\')">Approve</button> ' +
    '<button class="btn btn-ghost btn-xs" onclick="apDecline(\'' + row.id + '\')">Decline</button>';
}

function apDraftTable(list, emptyMsg) {
  const rows = list.map(function (row) {
    const copy = '<details><summary style="cursor:pointer">' + fh(row.title) + '</summary>' +
      '<div style="margin-top:6px;white-space:pre-wrap;font-size:13px;color:var(--text-secondary)">' + fh(row.body) + '</div>' +
      (row.subject ? '<div style="font-size:12px;color:var(--text-secondary)">Subject: ' + fh(row.subject) + '</div>' : '') + '</details>';
    return [
      fh(row.agent),
      apChannelSends(row.channel)
        ? '<span class="badge badge-success">' + fh(apChannelLabel(row.channel)) + '</span>'
        : '<span class="badge badge-muted">' + fh(apChannelLabel(row.channel)) + ' · copy-out</span>',
      copy,
      apAudience(row.audience),
      apWhen(row.created_at),
      apDelivery(row),
      apRowActions(row)
    ];
  });
  return dataTable(['Agent', 'Channel', 'Draft', 'Audience', 'Drafted', 'Delivery', ''], rows, emptyMsg);
}

TAB_RENDERERS['approvals'] = function approvalsRenderer() {
  return pageHeader('Approvals',
      'Every draft the operator agents have written, in one queue. Approving is what sends — an email or newsletter goes onto your own mail lane, and everything else is handed back to you as copy.',
      '<button class="btn btn-secondary btn-sm" onclick="apLoad(true)">\uD83D\uDD04 Reload</button>') +
    '<div class="card"><div class="card-body">' +
      '<p style="margin:0;font-size:13px"><strong>Approval is what sends.</strong> ' +
      'An agent writes a draft and stops there. Unless a person presses Approve, nothing is mailed, posted or published — and for LinkedIn, blog, podcast and ad copy, approving marks it ready without sending anything at all.</p>' +
    '</div></div>' +
    '<div id="apAgents">' + apAgentStrip() + '</div>' +
    '<div id="apQueue"><div class="loading-wrap"><div class="spinner"></div> Loading the queue…</div></div>' +
    '<div id="apDone" style="margin-top:16px"></div>';
};

TAB_LOADERS['approvals'] = function approvalsLoader() { apLoad(false); };

async function apLoad(force) {
  const q = document.getElementById('apQueue');
  const done = document.getElementById('apDone');
  if (!q) return;
  if (APPROVALS.loaded && !force) { apPaint(); return; }
  q.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading the queue…</div>';
  try {
    const [draftsRes, summaryRes] = await Promise.all([
      API.get('/agent-drafts?status=all'),
      API.get('/agent-drafts/summary').catch(function () { return { agents: [] }; })
    ]);
    APPROVALS.drafts = famList(draftsRes, 'drafts');
    APPROVALS.agents = famList(summaryRes, 'agents');
    APPROVALS.loaded = true;
    const strip = document.getElementById('apAgents');
    if (strip) strip.innerHTML = apAgentStrip();
    apPaint();
  } catch (e) {
    q.innerHTML = card('The queue could not be read', '<p style="color:var(--bad)">' + fh(e.message) + '</p>');
    if (done) done.innerHTML = '';
  }
}

function apPaint() {
  const q = document.getElementById('apQueue');
  const done = document.getElementById('apDone');
  if (!q) return;
  const waiting = APPROVALS.drafts.filter(function (d) { return d.status === 'draft'; });
  const closed = APPROVALS.drafts.filter(function (d) { return d.status !== 'draft'; });
  q.innerHTML = card('Waiting for you — ' + waiting.length,
    apDraftTable(waiting, 'Nothing is waiting for approval. An agent writes a draft here, and nothing it writes is sent until you approve it.'),
    '', 'apWaitingCard');
  if (done) {
    done.innerHTML = card('Approved & sent — ' + closed.length,
      apDraftTable(closed, 'No draft has been approved or declined yet.'),
      '', 'apClosedCard');
  }
}

async function apApprove(id) {
  const row = APPROVALS.drafts.filter(function (d) { return d.id === id; })[0];
  if (!row) return;
  const sends = apChannelSends(row.channel);
  const ask = sends
    ? 'Approve "' + row.title + '"? It will be queued on your mail lane and sent. This is the step that sends it.'
    : 'Approve "' + row.title + '"? Nothing is posted — this channel has no transport, so the copy is marked approved for you to use.';
  if (!window.confirm(ask)) return;
  try {
    const res = await API.post('/agent-drafts/' + id + '/approve');
    toast(res && res.sentence ? res.sentence : 'Approved.');
    APPROVALS.loaded = false;
    await apLoad(true);
    if (res && res.status === 'approved') {
      // Copy-out: hand the person the text they just approved, so "approved" is immediately useful.
      try { await navigator.clipboard.writeText(String(row.body || '')); } catch (_) {}
    }
  } catch (e) {
    toast(e.message, 'error');
  }
}

async function apDecline(id) {
  const row = APPROVALS.drafts.filter(function (d) { return d.id === id; })[0];
  if (!row) return;
  const reason = window.prompt('Why decline "' + row.title + '"? The reason is kept with the draft.');
  if (reason === null) return;
  try {
    await API.post('/agent-drafts/' + id + '/decline', { reason: reason });
    toast('Declined — the reason is on the draft.');
    APPROVALS.loaded = false;
    await apLoad(true);
  } catch (e) {
    toast(e.message, 'error');
  }
}
