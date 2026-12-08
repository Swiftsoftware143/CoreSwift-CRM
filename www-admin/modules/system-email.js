/* CoreSwift ADMIN console module: system-email
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ========== PLATFORM EMAIL (System Email panel) ==========
// kanban t_6a330ed2 — the platform mail transport (the credential CoreSwift itself sends through
// when an account has none of its own) was environment-only, so it could not be seen or rotated
// from here. Everything below reads GET /api/admin/email-config and writes PUT / DELETE on the
// same route, and re-renders from the RESPONSE — so the screen is the database's state, never the
// payload this page just sent.
async function loadSystemEmail() {
  const wrap = document.getElementById('sysEmailWrap');
  if (!wrap) return;                       // the tab was switched away mid-load
  wrap.innerHTML = '<div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the platform email transport…</div>';
  try {
    renderSystemEmail(await API.get('/admin/email-config'));
  } catch (e) {
    wrap.innerHTML = '<div class="card" style="text-align:center;padding:40px">' +
      '<p style="color:var(--error)">Failed to load the platform email transport: ' + escapeHtml(e.message) + '</p>' +
      '<button class="btn btn-secondary btn-sm" onclick="loadSystemEmail()">Retry</button></div>';
  }
}

function renderSystemEmail(d) {
  const wrap = document.getElementById('sysEmailWrap');
  if (!wrap) return;
  const cfg = d.config || {};
  const eff = d.effective || null;
  const env = d.env || {};
  const row = (label, value, hint) =>
    '<div class="config-item"><div class="config-info"><div class="config-label">' + label + '</div>' +
    (hint ? '<div class="config-desc">' + hint + '</div>' : '') + '</div>' +
    '<div style="font-size:.86rem;color:var(--text-primary);text-align:right;word-break:break-all">' + value + '</div></div>';

  let html = '<div class="card" style="margin-bottom:20px"><div class="card-header">📤 Platform transport</div><div class="card-body">';
  html += '<div class="config-list">';
  html += row('Status', d.configured ? '<span class="badge badge-success">● configured</span>' : '<span class="badge badge-error">● not configured</span>',
    'Whether a delivery attempt can be made on the platform transport at all.');
  // At-rest state of the saved key (kanban t_d1fcda7e). A key saved from this panel is encrypted
  // before it is written; a row that arrived another way (a restored backup, a direct database
  // write, a key-rotation tool) can be sitting in the clear until the app's next start, which seals
  // it automatically. The panel says which of the two it is showing instead of implying that
  // "saved" also means "encrypted".
  html += row('Stored credential', !d.stored ? '—' : (d.sealed
      ? '<span class="badge badge-success">● encrypted at rest</span>'
      : '<span class="badge badge-warning">● stored in the clear</span>'),
    !d.stored
      ? 'Nothing is saved here — the server environment is carrying platform mail.'
      : (d.sealed
          ? 'The saved key is encrypted in the database, so a copy of the database cannot yield it.'
          : 'This key is not encrypted yet. The app encrypts it automatically the next time it starts.'));
  html += row('Carried by', eff ? '<span class="badge badge-primary">' + escapeHtml(eff.source) + '</span>' : '—',
    eff ? escapeHtml(eff.note) : 'Nothing is configured on either store.');
  html += row('Sending domain', escapeHtml((eff && eff.domain) || '—'), 'The Mailgun domain the send endpoint posts to.');
  html += row('From', escapeHtml((eff && eff.from) || '—'), 'What a receiver sees — the address must be on the sending domain.');
  html += row('Server environment', 'API URL ' + (env.api_url_set ? '<span class="badge badge-muted">set</span>' : '<span class="badge badge-muted">unset</span>') +
    ' · API key ' + (env.api_key_set ? '<span class="badge badge-muted">set</span>' : '<span class="badge badge-muted">unset</span>'),
    'EMAIL_API_URL / EMAIL_API_KEY / EMAIL_FROM in the container. Used for any field the saved credential does not carry.');
  if (cfg.updated_at) html += row('Last saved', escapeHtml(String(cfg.updated_at)) + (cfg.updated_by ? ' by ' + escapeHtml(String(cfg.updated_by)) : ''), '');
  // Bounces and complaints report themselves (2026-11-23). A hard bounce or a spam complaint arrives
  // at the receiver on its own — the safety net is ours, the fleet registers the three event types per
  // sending domain — and `last_event_at` says whether a verified report has actually arrived. Nobody
  // pastes this address into anything; it stays on screen for support only.
  const hook = d.events_webhook || null;
  if (hook && hook.url) {
    const hookedAt = hook.last_event_at ? String(hook.last_event_at).slice(0, 16).replace('T', ' ') : '';
    html += row('Delivery events', '<code data-provider-events-address="' + escapeHtmlAttr(hook.url) + '" style="word-break:break-all">' + escapeHtml(hook.url) + '</code> ' +
      '<button class="btn btn-secondary btn-sm" aria-label="Copy the delivery-events address" onclick="copyProviderEventsAddress(this)">Copy</button>',
      (hookedAt
        ? '<strong>Connected.</strong> The mail service sends its problem reports here — the most recent arrived ' + escapeHtml(hookedAt) + ' — so a hard-bounced or complained address is withheld by itself. '
        : '<strong>Connected, waiting for its first report.</strong> When a message hard-bounces, is marked as spam or unsubscribes, the mail service tells this install and the address is withheld by itself. ') +
      'The address beside this line is for support only — there is nothing to set up.');
  }
  // THE ADDRESS MAIL IS FORWARDED TO (2026-12-08). A Mailgun route is what turns arrived mail into
  // messages in this install, and the token in the address is the only credential a domain without
  // the dashboard's signing key has. The setup page used to print the address WITHOUT the token, so
  // a route built from it delivered nothing on those domains (five support inboxes received silence).
  const inbound = d.inbound_webhook || null;
  if (inbound && inbound.url) {
    html += row('Incoming mail',
      '<code data-provider-inbound-address="' + escapeHtmlAttr(inbound.url) + '" style="word-break:break-all">' + escapeHtml(inbound.url) + '</code> ' +
      '<button class="btn btn-secondary btn-sm" aria-label="Copy the incoming-mail address" onclick="copyProviderInboundAddress(this)">Copy</button>',
      'Point the mail service&rsquo;s inbound route for each receiving domain at this exact address &mdash; Mailgun &rarr; Receiving &rarr; Routes. The token at the end is what proves a delivery came from the mail service when the domain has no signing key of its own.');
  }
  html += '</div></div></div>';

  html += '<div class="card"><div class="card-header">🔐 Provider + credential</div><div class="card-body">';
  html += '<div class="form-group"><label>Provider</label><select id="se_provider">';
  (d.providers || []).forEach(p => {
    html += '<option value="' + escapeHtmlAttr(p.value) + '"' + ((p.value === cfg.provider) ? ' selected' : '') + '>' + escapeHtml(p.label) + '</option>';
  });
  html += '</select><div class="form-hint">This is the transport CoreSwift itself sends through. A workspace\'s own SMTP/SendGrid credentials live in that account\'s Integration Center.</div></div>';
  html += '<div class="form-group"><label>Send endpoint (api_url)</label><input type="text" id="se_api_url" value="' + escapeHtmlAttr(cfg.api_url || '') + '" placeholder="https://api.mailgun.net/v3/mg.yourdomain.com/messages"><div class="form-hint">The full Mailgun send endpoint. Leave empty to use EMAIL_API_URL.</div></div>';
  html += '<div class="form-group"><label>From name</label><input type="text" id="se_from_name" value="' + escapeHtmlAttr(cfg.from_name || '') + '" placeholder="CoreSwift CRM"></div>';
  html += '<div class="form-group"><label>From address</label><input type="text" id="se_from_address" value="' + escapeHtmlAttr(cfg.from_address || '') + '" placeholder="noreply@mg.yourdomain.com"><div class="form-hint">Must be an address on the sending domain, or receivers will reject the message.</div></div>';
  html += '<div class="form-group"><label>API key</label><input type="password" id="se_api_key" value="' + escapeHtmlAttr(cfg.api_key || '') + '" placeholder="paste the provider key">' +
    '<div class="form-hint">' + (cfg.api_key_set
      ? 'A key is saved (' + (cfg.api_key_len === null || cfg.api_key_len === undefined ? 'length unknown' : cfg.api_key_len + ' characters') + '). Leave the dots to keep it, or clear the field to remove it.'
      : 'No key saved here — the server environment is carrying mail.') + '</div></div>';
  html += '<div class="form-group"><label>Send a test to</label><input type="text" id="se_test_to" value="" placeholder="' + escapeHtmlAttr(STATE.user && STATE.user.email ? STATE.user.email : 'you@yourdomain.com') + '"><div class="form-hint">A real message is sent and recorded in the Communications Log. Empty = your own account address.</div></div>';
  // 2026-11-09: the destination for "a customer wrote to support" alerts. The public contact page
  // files the request into the ticket queue either way; without an address here nobody is TOLD about
  // it, which is exactly the state a locked-out customer cannot escape from. Empty = no alert sent.
  html += '<div class="form-group"><label>Operator alert address</label><input type="text" id="se_operator_alert_email" value="' + escapeHtmlAttr(cfg.operator_alert_email || '') + '" placeholder="you@yourcompany.com"><div class="form-hint">Where a support request from the public contact page is emailed to you. Leave empty and no alert is sent — the request still lands in Support &rarr; Tickets.</div></div>';
  html += '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
    '<button class="btn btn-primary" onclick="saveSystemEmail()">💾 Save credential</button>' +
    '<button class="btn btn-secondary" onclick="sendSystemEmailTest()">✉️ Send test email</button>' +
    '<button class="btn btn-danger" onclick="clearSystemEmail()">↩️ Use server environment</button>' +
    '</div></div></div>';

  wrap.innerHTML = html;
}

function copyProviderInboundAddress(btn) {
  const code = document.querySelector('[data-provider-inbound-address]');
  const url = code ? code.getAttribute('data-provider-inbound-address') : '';
  if (!url) return;
  try {
    navigator.clipboard.writeText(url);
    if (btn) { const t = btn.textContent; btn.textContent = 'Copied'; setTimeout(function () { btn.textContent = t; }, 1500); }
  } catch (e) {
    toast('Select the address and copy it from the field.', 'warning');
  }
}

function copyProviderEventsAddress(btn) {
  const code = document.querySelector('[data-provider-events-address]');
  const url = code ? code.getAttribute('data-provider-events-address') : '';
  if (!url) return;
  try {
    navigator.clipboard.writeText(url);
    if (btn) { const t = btn.textContent; btn.textContent = 'Copied'; setTimeout(function () { btn.textContent = t; }, 1500); }
  } catch (e) {
    toast('Select the address and copy it from the field.', 'warning');
  }
}

async function saveSystemEmail() {
  const v = id => { const el = document.getElementById(id); return el ? el.value : ''; };
  const payload = {
    provider: v('se_provider'),
    api_url: v('se_api_url'),
    from_name: v('se_from_name'),
    from_address: v('se_from_address'),
    api_key: v('se_api_key'),
    operator_alert_email: v('se_operator_alert_email')
  };
  try {
    const r = await API.put('/admin/email-config', payload);
    toast(r.configured
      ? 'Platform email saved — mail can be sent through it now (no redeploy needed).'
      : 'Saved, but the transport is still incomplete — the server environment carries mail.', r.configured ? 'success' : 'warning');
    renderSystemEmail(r);
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

async function sendSystemEmailTest() {
  const el = document.getElementById('se_test_to');
  const to = el ? el.value.trim() : '';
  toast('Sending a test message…', 'info');
  try {
    const r = await API.post('/admin/email-config/test', to ? { to: to } : {});
    if (r.success) {
      toast('Provider accepted the message — sent to ' + r.to + ' (log status: ' + (r.status || 'sent') + ')', 'success');
    } else {
      toast('The provider refused the message: ' + (r.error || r.detail || 'unknown error'), 'error');
    }
    loadSystemEmail();
  } catch (e) {
    toast('Test failed: ' + e.message, 'error');
  }
}

async function clearSystemEmail() {
  if (!confirm('Remove the saved platform credential and let the server environment (EMAIL_API_URL / EMAIL_API_KEY / EMAIL_FROM) carry platform mail?')) return;
  try {
    await API.del('/admin/email-config');
    toast('Stored credential removed — platform mail now comes from the server environment.', 'success');
    loadSystemEmail();
  } catch (e) {
    toast('Could not remove the stored credential: ' + e.message, 'error');
  }
}
TAB_RENDERERS['system-email'] = () => {
    return pageHeader('System Email', 'The provider and credential every workspace without its own sending identity sends through',
      '<button class="btn btn-secondary btn-sm" onclick="loadSystemEmail()">🔄 Reload</button>') +
      '<div id="sysEmailWrap"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the platform email transport…</div></div>';
  };

TAB_LOADERS['system-email'] = async () => { await loadSystemEmail(); };
