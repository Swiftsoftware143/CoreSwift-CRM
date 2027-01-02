/* CoreSwift console module: automation
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// ── Automation rule builder (kanban t_990c386e) ──────────────────────────────────────────────────
// The engine's own vocabulary: trigger_type is validated by src/automation/handlers.rs::create_rule,
// the wait is read from trigger_config.delay_minutes, the no-reply condition from
// trigger_config.condition (src/automation/engine.rs), and the action's config from
// action_config.template_id / tag_id / list_id (src/automation/actions.rs).
//
// DRAFTS FIRST. "Save as draft" always sends is_active:false, and the engine's every filter is
// `is_active IS NOT FALSE`, so a draft can never fire, enrol anyone or send mail. Nothing on this
// screen arms a rule behind the operator's back: only their own "Save & activate" does.
const RULE_TRIGGERS = [
  ['TagAdded', 'Tag added'],
  ['TagRemoved', 'Tag removed'],
  ['ListAdded', 'Added to a list'],
  ['ListRemoved', 'Removed from a list'],
  ['StageChanged', 'Deal stage changed'],
  ['ScoreChanged', 'Lead score changed'],
  ['contact.created', 'Contact created (new lead)'],
  // The open the mail provider reports (src/mail_compliance::record_event fans it out to the
  // contact). Accepted by src/automation/handlers.rs::create_rule since 2026-12-04.
  ['email.opened', 'Email opened'],
  ['date.renewal', 'A date is coming up (renewal)'],
  ['contact.inactive', 'No activity for N days'],
  // kanban t_30de16b1: a real (non-bot) click on a tracked link. Bot/scanner clicks never fire it.
  ['LinkClicked', 'Link clicked'],
  // kanban t_1f2acf89: the two reply triggers, plus the two the preset engine/booking door emits.
  ['EmailReplied', 'Email replied'],
  ['TextReplied', 'Text replied'],
  ['AppointmentBooked', 'Appointment booked'],
  ['PurchaseMade', 'Purchase made'],
  // audit gap 12.8: which milestone comes with the type; the Milestones screen edits the details.
  ['Milestone', 'A milestone is reached'],
  // kanban t_7b2f3629: the "Mark job done" button on a deal or a booking starts it.
  ['JobDone', 'Job marked done'],
  // kanban t_1064fdee (Card 19): the booking calendar's own events. Each can be limited to ONE
  // calendar with the "Only this calendar" list beside it.
  ['AppointmentBooked', 'Appointment booked'],
  ['BookingRescheduled', 'Appointment rescheduled'],
  ['BookingCanceled', 'Appointment cancelled'],
  ['BookingNoShow', 'Appointment missed (no-show)'],
  ['BookingCompleted', 'Appointment completed'],
  // kanban t_6adfc57b (Card 4 QUOTES): quote triggers — sent, viewed, accepted, declined,
  // expired, and "not accepted after the chosen number of days".
  ['QuoteSent', 'Quote sent'],
  ['QuoteViewed', 'Quote viewed'],
  ['QuoteAccepted', 'Quote accepted'],
  ['QuoteDeclined', 'Quote declined'],
  ['QuoteExpired', 'Quote expired'],
  ['QuoteNotAccepted', 'Quote not accepted after N days'],
  // kanban t_f606caf8 (Card 5 E-SIGNATURES): sent, signed, declined, and not signed after the
  // number of days chosen on the document.
  ['EsignSent', 'Signature request sent'],
  ['EsignSigned', 'Document signed'],
  ['EsignDeclined', 'Document declined to sign'],
  ['EsignNotSigned', 'Document not signed after the chosen days'],
  // kanban t_b921e0e6 (Card 6 INVOICES AND PAYMENTS): sent, paid, partly paid, and overdue by
  // the chosen number of days past the due date (days in the trigger settings).
  ['InvoiceSent', 'Invoice sent'],
  ['InvoicePaid', 'Invoice paid'],
  ['InvoicePartlyPaid', 'Invoice partly paid'],
  ['InvoiceOverdue', 'Invoice overdue after N days'],
  // kanban t_c90937c7 (Card 6B DISCOUNT CODES): the code was applied on a checkout or invoice,
  // and the code was redeemed (the invoice holding it was paid in full).
  ['CouponApplied', 'Discount code applied'],
  ['CouponRedeemed', 'Discount code redeemed']
];
const RULE_ACTIONS = [
  ['send_email', 'Send an email template'],
  ['send_sms', 'Send an SMS template'],
  ['AddTag', 'Add a tag'],
  ['RemoveTag', 'Remove a tag'],
  ['AddToList', 'Add to a list'],
  ['RemoveFromList', 'Remove from a list'],
  ['NotifyUser', 'Notify a user'],
  ['Webhook', 'Call a webhook'],
  // 1. HAND THE WORK TO A PERSON (kanban t_95b5125d): a notification is read and forgotten; a task
  // has an owner and a due date.
  ['CreateTask', 'Create a task for a person'],
  // kanban t_30de16b1: enter or stop another automation for the same contact (entered once).
  ['StartAutomation', 'Start another automation'],
  ['StopAutomation', 'Stop an automation'],
  // kanban t_1064fdee (Card 19): send a booking link for the calendar picked by NAME below.
  ['SendCalendarLink', 'Send a booking link']
];
let RULE_PICKERS = { tags: [], lists: [], templates: [], signatures: [], links: [], rules: [], calendars: [], products: [] };

function rulePickerOpts(kind, selected) {
  const rows = RULE_PICKERS[kind] || [];
  if (!rows.length) return '<option value="">(none yet — create one first)</option>';
  return rows.map(o => '<option value="' + escapeHtmlAttr(o.id) + '"' + (selected === o.id ? ' selected' : '') + '>' + escapeHtml(o.name || o.subject || o.id) + '</option>').join('');
}

async function loadRulePickers(force) {
  if (RULE_PICKERS.loaded && !force) return RULE_PICKERS;
  const grab = async (path, key) => { try { return famList(await API.get(path), key); } catch (e) { return []; } };
  const [tags, lists, templates, signatures, links, rules, calendars, products] = await Promise.all([
    grab('/tags', 'tags'), grab('/lists', 'lists'), grab('/comms/templates', 'templates'),
    // The signature LIBRARY (kanban t_f88afff0): each automation may carry its own signature, so it
    // is picked here and stored on the rule's action_config.
    grab('/signatures', 'signatures'),
    // Link-clicked trigger + start/stop automation targets (kanban t_30de16b1).
    grab('/tracked-links', 'links'), grab('/automation/rules', 'rules'),
    // THE CALENDAR DROPDOWN (kanban t_1064fdee): this account's own calendars by NAME, active
    // first. A calendar created a second ago is in it — nothing else to set up.
    grab('/automation/calendar-options', 'calendars'),
    // THE PRODUCT PICKER for "Purchase made" (kanban t_aa197a08): this account's own products by
    // NAME, so a rule can be limited to one product without typing an id or a slug.
    grab('/products', 'products')
  ]);
  RULE_PICKERS = { tags: tags || [], lists: lists || [], templates: templates || [], signatures: signatures || [], links: links || [], rules: rules || [], calendars: calendars || [], products: products || [], loaded: true };
  return RULE_PICKERS;
}

// The product a purchase rule is limited to, by NAME: the value may be the product's id, its
// web-address name (slug), its SKU, or its name written the way the rule matcher normalises it.
function ruleProductName(val) {
  const want = String(val || '').trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
  const row = (RULE_PICKERS.products || []).find(function (p) {
    if (!p) return false;
    if (p.id === val || p.slug === val) return true;
    return [p.name, p.slug, p.sku].some(function (v) {
      return v && String(v).trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') === want;
    });
  });
  return row ? (row.name || val) : val;
}

// Show only the config rows that matter for the chosen trigger/action.
function ruleConfigChanged() {
  const t = (document.getElementById('newRuleTrigger') || {}).value || '';
  const a = (document.getElementById('newRuleAction') || {}).value || '';
  const show = (id, on) => { const el = document.getElementById(id); if (el) el.style.display = on ? '' : 'none'; };
  show('ruleCfgTags', t === 'TagAdded' || t === 'TagRemoved');
  show('ruleCfgList', t === 'ListAdded' || t === 'ListRemoved');
  show('ruleCfgScore', t === 'ScoreChanged');
  show('ruleCfgRenewal', t === 'date.renewal');
  show('ruleCfgInactive', t === 'contact.inactive');
  show('ruleCfgQuoteDays', t === 'QuoteNotAccepted');
  // kanban t_aa197a08: "Purchase made" can be limited to one product (any product by default).
  show('ruleCfgProduct', t === 'PurchaseMade');
  show('ruleCfgTemplate', a === 'send_email' || a === 'send_sms');
  show('ruleCfgSignature', a === 'send_email');
  show('ruleCfgActionTag', a === 'AddTag' || a === 'RemoveTag');
  show('ruleCfgActionList', a === 'AddToList' || a === 'RemoveFromList');
  show('ruleCfgNotify', a === 'NotifyUser');
  show('ruleCfgTask', a === 'CreateTask');
  show('ruleCfgWebhook', a === 'Webhook');
  show('ruleCfgLink', t === 'LinkClicked');
  show('ruleCfgAutomation', a === 'StartAutomation' || a === 'StopAutomation');
  // kanban t_1064fdee: the booking calendar's own triggers and the Send-a-booking-link action.
  show('ruleCfgCalendarTrigger', ['AppointmentBooked', 'BookingRescheduled', 'BookingCanceled', 'BookingNoShow', 'BookingCompleted'].indexOf(t) >= 0);
  show('ruleCfgCalendarAction', a === 'SendCalendarLink');
  show('ruleCfgTemplate', a === 'send_email' || a === 'send_sms' || a === 'SendCalendarLink');
  show('ruleCfgSignature', a === 'send_email' || a === 'SendCalendarLink');
  const tpl = document.getElementById('ruleTplSubject');
  if (tpl) {
    const sel = document.getElementById('ruleTemplate');
    const row = (RULE_PICKERS.templates || []).find(x => sel && x.id === sel.value);
    tpl.textContent = row ? ('Subject: ' + (row.subject || '(no subject — the template body is used as-is)')) : '';
  }
}

// A shortcut from another module (tracked-links.js / email-templates.js, kanban t_8a0575be): a
// brand-new tag starts with no automation, so its "Use this tag to start an automation" button
// calls this with {trigger_type:'TagAdded', trigger_config:{tag_id}} to land on a rule pre-set to
// that trigger and tag.
function openNewRuleWithPreset(preset) {
  window.AUTO_RULE_PRESET = preset || null;
  showAddRuleModal();
}

function showAddRuleModal(){
  const preset = window.AUTO_RULE_PRESET;
  window.AUTO_RULE_PRESET = null;
  showModal('New Rule',
    // kanban t_1f2acf89: the required automation TYPE picker (12 presets + the account's own).
    '<div class="form-group"><label>What kind of automation?</label>' +
      '<select id="newRuleType" onchange="presetTypeChanged()"><option value="">Choose a type…</option></select>' +
      '<small id="presetSummary" style="color:var(--text-secondary)"></small>' +
      '<div id="presetChangedNote" style="color:#1F4FBF;font-size:13px;font-weight:600"></div>' +
      '<small style="color:var(--text-secondary);display:block;margin-top:4px">Always on: opt-outs, do-not-contact and consent checks. These can never be turned off.</small>' +
      '<div style="display:flex;gap:8px;margin-top:8px">' +
        '<button type="button" class="btn btn-ghost btn-sm" onclick="presetReset()">Reset to preset</button>' +
        '<button type="button" class="btn btn-ghost btn-sm" onclick="presetSaveOwn()">Save as my preset</button>' +
      '</div></div>' +
    '<div id="presetFields" style="display:none;border:1px solid var(--border);border-radius:8px;padding:12px;margin-bottom:12px">' +
      '<div class="form-group"><label>Starts when <span class="preset-mark" id="markStarts" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<input type="text" id="presetStarts" readonly style="opacity:.75"></div>' +
      '<div class="form-group"><label>Sends <span class="preset-mark" id="markSends" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<input type="text" id="presetSends" oninput="presetCheckChanged()"></div>' +
      '<div class="form-group"><label>Stops when <span class="preset-mark" id="markStops" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<input type="text" id="presetStops" oninput="presetCheckChanged()"></div>' +
      '<div class="form-group"><label>Sending hours in the contact&#39;s time zone <span class="preset-mark" id="markHours" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<div style="display:flex;gap:8px"><input type="time" id="presetHoursStart" oninput="presetCheckChanged()" style="flex:1">' +
        '<input type="time" id="presetHoursEnd" oninput="presetCheckChanged()" style="flex:1"></div></div>' +
      '<div class="form-group"><label>Message cap <span class="preset-mark" id="markCap" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<select id="presetCap" onchange="presetCheckChanged()"><option value="counts">Counts toward the message cap</option><option value="no">Does not count</option></select></div>' +
      '<div class="form-group"><label>First message — subject <span class="preset-mark" id="markMsg" style="color:#1F4FBF;font-weight:600"></span></label>' +
        '<input type="text" id="presetSubject" oninput="presetCheckChanged()">' +
        '<label style="margin-top:6px">Message</label>' +
        '<textarea id="presetBody" rows="4" oninput="presetCheckChanged()"></textarea>' +
        '<small id="presetStepNote" style="color:var(--text-secondary)"></small></div>' +
    '</div>' +
    '<div class="form-group"><label>Rule name</label><input type="text" id="newRuleName" placeholder="e.g. New lead: first follow-up"></div>' +
    '<div class="form-group"><label>When</label><select id="newRuleTrigger" onchange="ruleConfigChanged()">' +
      RULE_TRIGGERS.map(t => '<option value="' + t[0] + '">' + t[1] + '</option>').join('') +
    '</select></div>' +
    '<div class="form-group" id="ruleCfgTags" style="display:none"><label>Which tag (hold Ctrl/Cmd to pick several)</label>' +
      '<select id="ruleTagIds" multiple size="4">' + rulePickerOpts('tags') + '</select>' +
      '<small style="color:var(--text-secondary)">The rule fires when one of these tags is added or removed.</small></div>' +
    '<div class="form-group" id="ruleCfgList" style="display:none"><label>Which list</label>' +
      '<select id="ruleListId">' + rulePickerOpts('lists') + '</select></div>' +
    '<div class="form-group" id="ruleCfgScore" style="display:none"><label>Minimum score (optional)</label>' +
      '<input type="number" id="ruleMinScore" placeholder="e.g. 50"></div>' +
    '<div class="form-group" id="ruleCfgRenewal" style="display:none"><label>Date field (on the contact)</label>' +
      '<input type="text" id="ruleRenewalField" value="renewal_date">' +
      '<small style="color:var(--text-secondary)">A date stored on the contact, e.g. renewal_date. Fires when it is this many days away.</small>' +
      '<label style="margin-top:8px">Days before</label><input type="number" id="ruleRenewalDays" value="30" min="0"></div>' +
    '<div class="form-group" id="ruleCfgInactive" style="display:none"><label>Days without activity</label>' +
      '<input type="number" id="ruleInactiveDays" value="30" min="1"></div>' +
    // kanban t_6adfc57b (Card 4 QUOTES): "not accepted after N days" — the chosen number of days.
    '<div class="form-group" id="ruleCfgQuoteDays" style="display:none"><label>Days after the quote was sent</label>' +
      '<input type="number" id="ruleQuoteDays" value="3" min="1">' +
      '<small style="color:var(--text-secondary)">The rule starts when a quote is still not accepted this many days after it was sent. 3 days is the default for Quote follow-up.</small></div>' +
    // kanban t_30de16b1: Link clicked trigger — any tracked link, or one specific link.
    // kanban t_aa197a08: a "Purchase made" rule can be limited to ONE product. Any product = every
    // purchase fires it; picking one fires it only when that product is bought.
    '<div class="form-group" id="ruleCfgProduct" style="display:none"><label>Only this product</label>' +
      '<select id="ruleProductId"><option value="">Any product</option></select>' +
      '<small style="color:var(--text-secondary)">Any product = every purchase fires this rule. Pick one to fire it only when that product is bought &mdash; the purchase is matched on the product&rsquo;s name, web address or SKU, and a paid invoice on its first line item.</small></div>' +
    '<div class="form-group" id="ruleCfgLink" style="display:none"><label>Which link</label>' +
      '<select id="ruleLinkId"><option value="">Any tracked link</option></select>' +
      '<small style="color:var(--text-secondary)">Any = fires on every real click; pick one link to be specific. Bot and scanner clicks never fire it.</small></div>' +
    // kanban t_1064fdee (Card 19): the booking calendar triggers, limited to one calendar if chosen.
    '<div class="form-group" id="ruleCfgCalendarTrigger" style="display:none"><label>Only this calendar</label>' +
      '<select id="ruleTriggerCalendar"><option value="">Any calendar</option>' +
        (RULE_PICKERS.calendars || []).map(function (c) { return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(c.name) + (c.is_active ? '' : ' (switched off)') + '</option>'; }).join('') +
      '</select><small style="color:var(--text-secondary)">Any calendar = every booking calendar on this account. Pick one to fire only on that calendar.</small></div>' +
    '<div class="form-group"><label>Then</label><select id="newRuleAction" onchange="ruleConfigChanged()">' +
      RULE_ACTIONS.map(a => '<option value="' + a[0] + '">' + a[1] + '</option>').join('') +
    '</select></div>' +
    '<div class="form-group" id="ruleCfgTemplate" style="display:none"><label>Email/SMS template</label>' +
      '<select id="ruleTemplate" onchange="ruleConfigChanged()">' + rulePickerOpts('templates') + '</select>' +
      '<small id="ruleTplSubject" style="color:var(--text-secondary)"></small></div>' +
    // EACH AUTOMATION CAN CARRY ITS OWN SIGNATURE (David, 2026-12-08). Blank = the account default,
    // which is what most rules want; a sales rule and a support rule can now end differently.
    '<div class="form-group" id="ruleCfgSignature" style="display:none"><label>Signature</label>' +
      '<select id="ruleSignature"><option value="">Account default</option>' +
        (RULE_PICKERS.signatures || []).map(function (sg) { return '<option value="' + escapeHtmlAttr(sg.id) + '">' + escapeHtml(sg.name) + (sg.is_default ? ' (default)' : '') + '</option>'; }).join('') +
      '</select><small style="color:var(--text-secondary)">Only for email. Each automation may use a different signature.</small></div>' +
    '<div class="form-group" id="ruleCfgActionTag" style="display:none"><label>Tag to apply</label>' +
      '<select id="ruleActionTag">' + rulePickerOpts('tags') + '</select></div>' +
    '<div class="form-group" id="ruleCfgActionList" style="display:none"><label>List</label>' +
      '<select id="ruleActionList">' + rulePickerOpts('lists') + '</select></div>' +
    '<div class="form-group" id="ruleCfgNotify" style="display:none"><label>Notification text</label>' +
      '<input type="text" id="ruleNotifyMsg" placeholder="e.g. Call this new lead back today"></div>' +
    '<div class="form-group" id="ruleCfgWebhook" style="display:none"><label>Webhook URL</label>' +
      '<input type="text" id="ruleWebhookUrl" placeholder="https://..."></div>' +
    // kanban t_30de16b1: Start/Stop another automation for this contact.
    // kanban t_1064fdee (Card 19): the Send-a-booking-link action. Pick the calendar BY NAME; the
    // rule saves its ID, so renaming the calendar keeps the link right and switching it off parks
    // the automation instead of mailing a dead link.
    '<div class="form-group" id="ruleCfgCalendarAction" style="display:none"><label>Which calendar</label>' +
      '<select id="ruleCalendarId"><option value="">Choose a calendar…</option>' +
        (RULE_PICKERS.calendars || []).map(function (c) { return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(c.name) + (c.is_active ? '' : ' (switched off)') + '</option>'; }).join('') +
      '</select>' +
      '<label style="margin-top:8px">Send as</label>' +
      '<select id="ruleCalendarChannel"><option value="email">Email</option><option value="sms">Text message</option></select>' +
      '<small style="color:var(--text-secondary)">The message links to this calendar&#39;s booking page. Renaming the calendar keeps the link right; switching the calendar off pauses this automation and sends nothing.</small></div>' +
    '<div class="form-group" id="ruleCfgAutomation" style="display:none"><label>Automation to start / stop</label>' +
      '<select id="ruleAutomationId">' + rulePickerOpts('rules') + '</select>' +
      '<small style="color:var(--text-secondary)">An automation is entered once per contact unless its own rule allows re-entry. Stopping cancels its waiting steps.</small></div>' +
    // The task the rule hands to a person (kanban t_95b5125d). Written by the same task writer the
    // Tasks screen uses, so the row looks identical however it was created.
    '<div class="form-group" id="ruleCfgTask" style="display:none"><label>Task title</label>' +
      '<input type="text" id="ruleTaskTitle" placeholder="e.g. Call this new lead back today">' +
      '<label style="margin-top:8px">Notes (optional)</label>' +
      '<input type="text" id="ruleTaskNotes" placeholder="What the person needs to know">' +
      '<div style="display:flex;gap:8px;margin-top:8px">' +
      '<input type="number" id="ruleTaskDays" value="1" min="0" style="flex:1" placeholder="Due in days">' +
      '<select id="ruleTaskPriority" style="flex:1"><option value="normal">Normal priority</option><option value="high">High priority</option><option value="low">Low priority</option></select></div>' +
      '<label style="margin-top:8px">Assign to (optional)</label>' +
      '<select id="ruleTaskAssignee"><option value="">Nobody in particular</option></select>' +
      '<small style="color:var(--text-secondary)">The task is linked to the contact that fired the rule, carries this person and due date, and appears on the Tasks screen.</small></div>' +
    '<div class="form-group"><label>Wait before acting</label>' +
      '<div style="display:flex;gap:8px"><input type="number" id="ruleDelayValue" value="0" min="0" style="flex:1">' +
      '<select id="ruleDelayUnit" style="flex:1"><option value="minutes">minutes</option><option value="hours">hours</option><option value="days">days</option></select></div>' +
      '<small style="color:var(--text-secondary)">0 = act as soon as the rule fires. A wait is queued, never sent early.</small></div>' +
    '<div class="form-group"><label><input type="checkbox" id="ruleNoReply" style="width:auto"> Only if they have NOT replied</label>' +
      '<small style="color:var(--text-secondary)">Checked: when the wait ends, the step is skipped for any contact who has replied or emailed since the trigger.</small></div>' +
    // MESSAGE CAP PRIORITY (kanban t_3381e438): if several messages WAIT for room for the same person,
    // the High ones go first, then Normal, then Low — oldest first inside each.
    '<div class="form-group"><label>Priority when messages are waiting</label>' +
      '<select id="newRulePriority"><option value="high">High</option><option value="normal" selected>Normal</option><option value="low">Low</option></select>' +
      '<small style="color:var(--text-secondary)">When the message cap holds several messages for the same person: High goes first, then Normal, then Low, and the oldest first inside each.</small></div>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:0">Draft rules never run. A rule only acts on what happens after you switch it on — nothing is sent for events from before that. An email step sends only when this account&#39;s own sending is set up; if it is not, the notice at the top of this page says what to fix.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-ghost" id="newRuleDraft" onclick="createAutomationRule(true)">Save as draft</button>' +
    '<button class="btn btn-primary" id="newRuleActivate" onclick="createAutomationRule(false)">Save &amp; activate</button>');
  // A preset tag was just created elsewhere (kanban t_8a0575be): force a fresh tag list so it is
  // already in the picker, instead of waiting on whatever loadRulePickers last cached.
  loadRulePickers(!!preset).then(() => {
    ['ruleTagIds','ruleListId','ruleTemplate','ruleActionTag','ruleActionList'].forEach(id => {
      const el = document.getElementById(id);
      if (!el) return;
      const kind = id === 'ruleTagIds' || id === 'ruleActionTag' ? 'tags' : (id === 'ruleListId' || id === 'ruleActionList' ? 'lists' : 'templates');
      el.innerHTML = rulePickerOpts(kind);
    });
    const linkSel = document.getElementById('ruleLinkId');
    if (linkSel) linkSel.innerHTML = '<option value="">Any tracked link</option>' + rulePickerOpts('links');
    const autoSel = document.getElementById('ruleAutomationId');
    if (autoSel) autoSel.innerHTML = rulePickerOpts('rules');
    // The calendar dropdowns, filled from the same list (kanban t_1064fdee).
    const calOpts = (RULE_PICKERS.calendars || []).map(function (c) { return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(c.name) + (c.is_active ? '' : ' (switched off)') + '</option>'; }).join('');
    const calActSel = document.getElementById('ruleCalendarId');
    if (calActSel) calActSel.innerHTML = '<option value="">Choose a calendar…</option>' + calOpts;
    const calTrigSel = document.getElementById('ruleTriggerCalendar');
    if (calTrigSel) calTrigSel.innerHTML = '<option value="">Any calendar</option>' + calOpts;
    const prodSel = document.getElementById('ruleProductId');
    if (prodSel) prodSel.innerHTML = '<option value="">Any product</option>' + (RULE_PICKERS.products || []).map(function (p) {
      return '<option value="' + escapeHtmlAttr(p.id) + '">' + escapeHtml(p.name || p.slug || p.id) + '</option>';
    }).join('');
    if (preset && preset.trigger_type) {
      const trigSel = document.getElementById('newRuleTrigger');
      if (trigSel) trigSel.value = preset.trigger_type;
      if (preset.trigger_config && preset.trigger_config.calendar_id && calTrigSel) calTrigSel.value = String(preset.trigger_config.calendar_id);
      if (preset.action_type) { const asel = document.getElementById('newRuleAction'); if (asel) asel.value = preset.action_type; }
      if (preset.calendar_id && calActSel) calActSel.value = String(preset.calendar_id);
      ruleConfigChanged();
      const tagId = preset.trigger_config && preset.trigger_config.tag_id;
      if (tagId) {
        const tagSel = document.getElementById('ruleTagIds');
        if (tagSel) Array.from(tagSel.options).forEach(o => { o.selected = (o.value === String(tagId)); });
      }
    } else {
      ruleConfigChanged();
    }
    if (typeof presetInit === 'function') presetInit();
  }).catch(() => ruleConfigChanged());
  // The people a rule may hand work to (kanban t_95b5125d). Same list the Tasks screen offers,
  // so a task raised by a rule can be assigned the moment the rule is saved.
  API.get('/auth/team/members').then(d => {
    const el = document.getElementById('ruleTaskAssignee');
    if (!el) return;
    const people = (d && d.members) || [];
    el.innerHTML = '<option value="">Nobody in particular</option>' + people
      .filter(p => p.is_active !== false)
      .map(p => '<option value="' + escapeHtml(p.id) + '">' + escapeHtml(p.name || p.email || p.id) + '</option>')
      .join('');
  }).catch(() => {});
}
// Wired to the real backend (POST /api/automation/rules -> src/automation/handlers.rs::create_rule).
// This control used to close the modal and toast "Rule created" with NO request, so the operator was
// told an automation existed while automation_rules held nothing. Body:
// {name, trigger_type, trigger_config, action_type, action_config, is_active}; POST answers 201 with
// the created rule. The panel refreshes from TAB_LOADERS['rules'].
async function createAutomationRule(saveAsDraft){
  const name=((document.getElementById('newRuleName')||{}).value||'').trim();
  const trigger_type=((document.getElementById('newRuleTrigger')||{}).value||'').trim();
  const action_type=((document.getElementById('newRuleAction')||{}).value||'').trim();
  if(!name){ toast('Rule name is required','error'); return; }
  const automation_type=((document.getElementById('newRuleType')||{}).value||'').trim();
  if(!automation_type){ toast('Choose what kind of automation this is','error'); return; }
  if(!trigger_type||!action_type){ toast('A trigger and an action are required','error'); return; }

  const trigger_config = {};
  if (trigger_type === 'TagAdded' || trigger_type === 'TagRemoved') {
    const sel = document.getElementById('ruleTagIds');
    const ids = sel ? Array.from(sel.selectedOptions).map(o => o.value).filter(Boolean) : [];
    if (!ids.length) { toast('Pick at least one tag for this trigger','error'); return; }
    if (ids.length === 1) trigger_config.tag_id = ids[0]; else trigger_config.tag_ids = ids;
  } else if (trigger_type === 'ListAdded' || trigger_type === 'ListRemoved') {
    const lid = ((document.getElementById('ruleListId')||{}).value||'').trim();
    if (!lid) { toast('Pick a list for this trigger','error'); return; }
    trigger_config.list_id = lid;
  } else if (trigger_type === 'ScoreChanged') {
    const min = ((document.getElementById('ruleMinScore')||{}).value||'').trim();
    if (min) trigger_config.min_score = parseInt(min, 10);
  } else if (trigger_type === 'date.renewal') {
    trigger_config.field = ((document.getElementById('ruleRenewalField')||{}).value||'renewal_date').trim() || 'renewal_date';
    trigger_config.days_before = parseInt(((document.getElementById('ruleRenewalDays')||{}).value||'30'), 10) || 0;
  } else if (trigger_type === 'contact.inactive') {
    trigger_config.days = parseInt(((document.getElementById('ruleInactiveDays')||{}).value||'30'), 10) || 30;
  } else if (trigger_type === 'QuoteNotAccepted') {
    trigger_config.days = parseInt(((document.getElementById('ruleQuoteDays')||{}).value||'3'), 10) || 3;
  } else if (trigger_type === 'LinkClicked') {
    const lid = ((document.getElementById('ruleLinkId')||{}).value||'').trim();
    if (lid) trigger_config.link_id = lid;
  } else if (trigger_type === 'PurchaseMade') {
    // kanban t_aa197a08: one product limits the rule; left on "Any product" the rule fires on
    // every purchase. The product's web-address name (slug) when it has one, else its id.
    const pid = ((document.getElementById('ruleProductId')||{}).value||'').trim();
    if (pid) {
      const row = (RULE_PICKERS.products || []).find(x => x.id === pid);
      if (row && row.slug) trigger_config.product_slug = row.slug;
      else trigger_config.product_id = pid;
    }
  }
  if (['AppointmentBooked', 'BookingRescheduled', 'BookingCanceled', 'BookingNoShow', 'BookingCompleted'].indexOf(trigger_type) >= 0) {
    const tcid = ((document.getElementById('ruleTriggerCalendar')||{}).value||'').trim();
    if (tcid) trigger_config.calendar_id = tcid;
  }

  const dval = parseInt(((document.getElementById('ruleDelayValue')||{}).value||'0'), 10) || 0;
  const dunit = ((document.getElementById('ruleDelayUnit')||{}).value||'minutes');
  const mult = dunit === 'days' ? 1440 : (dunit === 'hours' ? 60 : 1);
  const delay_minutes = dval * mult;
  if (delay_minutes > 0) trigger_config.delay_minutes = delay_minutes;
  if ((document.getElementById('ruleNoReply')||{}).checked) trigger_config.condition = { type: 'no_reply' };

  const action_config = {};
  if (action_type === 'send_email' || action_type === 'send_sms') {
    const tpl = ((document.getElementById('ruleTemplate')||{}).value||'').trim();
    const hasPresetMessages = automation_type && typeof presetPayload === 'function' && (presetPayload() || {}).steps && presetPayload().steps.length;
    if (!tpl && !hasPresetMessages) { toast('Pick a template — an email step needs one','error'); return; }
    if (tpl) action_config.template_id = tpl;
    if (action_type === 'send_email') {
      const sig = ((document.getElementById('ruleSignature')||{}).value||'').trim();
      if (sig) action_config.signature_id = sig;
    }
  } else if (action_type === 'AddTag' || action_type === 'RemoveTag') {
    const tid = ((document.getElementById('ruleActionTag')||{}).value||'').trim();
    if (!tid) { toast('Pick the tag to apply','error'); return; }
    action_config.tag_id = tid;
  } else if (action_type === 'AddToList' || action_type === 'RemoveFromList') {
    const lid = ((document.getElementById('ruleActionList')||{}).value||'').trim();
    if (!lid) { toast('Pick the list','error'); return; }
    action_config.list_id = lid;
  } else if (action_type === 'NotifyUser') {
    const msg = ((document.getElementById('ruleNotifyMsg')||{}).value||'').trim();
    if (!msg) { toast('Notification text is required','error'); return; }
    action_config.message = msg;
  } else if (action_type === 'Webhook') {
    const url = ((document.getElementById('ruleWebhookUrl')||{}).value||'').trim();
    if (!url) { toast('Webhook URL is required','error'); return; }
    action_config.url = url;
  } else if (action_type === 'CreateTask') {
    const title = ((document.getElementById('ruleTaskTitle')||{}).value||'').trim();
    if (!title) { toast('A task title is required','error'); return; }
    action_config.title = title;
    const notes = ((document.getElementById('ruleTaskNotes')||{}).value||'').trim();
    if (notes) action_config.notes = notes;
    action_config.due_in_days = parseInt(((document.getElementById('ruleTaskDays')||{}).value||'1'), 10) || 0;
    action_config.priority = (document.getElementById('ruleTaskPriority')||{}).value || 'normal';
    const assignee = ((document.getElementById('ruleTaskAssignee')||{}).value||'').trim();
    if (assignee) action_config.assignee_id = assignee;
  } else if (action_type === 'SendCalendarLink') {
    const calId = ((document.getElementById('ruleCalendarId')||{}).value||'').trim();
    if (!calId) { toast('Pick the calendar this automation sends a link to','error'); return; }
    action_config.calendar_id = calId;
    action_config.channel = ((document.getElementById('ruleCalendarChannel')||{}).value||'email');
    const tplC = ((document.getElementById('ruleTemplate')||{}).value||'').trim();
    if (tplC) action_config.template_id = tplC;
    const sigC = ((document.getElementById('ruleSignature')||{}).value||'').trim();
    if (sigC && action_config.channel === 'email') action_config.signature_id = sigC;
  } else if (action_type === 'StartAutomation' || action_type === 'StopAutomation') {
    const rid = ((document.getElementById('ruleAutomationId')||{}).value||'').trim();
    if (!rid) { toast('Pick the automation to ' + (action_type === 'StartAutomation' ? 'start' : 'stop'),'error'); return; }
    action_config.rule_id = rid;
  }

  const pp = (typeof presetPayload === 'function') ? presetPayload() : null;
  if (pp && !pp.counts_toward_cap && AUTO_PRESET_CUR && AUTO_PRESET_CUR.group !== 'sales') {
    const txt = ((pp.steps || []).map(s => (s.subject || '') + ' ' + (s.body || '')).join(' ') || '').toLowerCase();
    const offerSig = ['% off','discount','special offer','offer ends','buy now','order now','sale price','coupon','limited time','deal'];
    if (offerSig.some(x => txt.includes(x))) {
      if (confirm('This type does not count toward the message cap, and these messages look like a sales offer. Use a Sales type instead? (Cancel keeps this type.)')) {
        const sel = document.getElementById('newRuleType');
        const sales = presetByType('new-lead-follow-up');
        if (sel && sales) { sel.value = sales.type; AUTO_PRESET_CUR = sales; presetFill(); }
        return;
      }
    }
  }
  const btn=document.getElementById(saveAsDraft?'newRuleDraft':'newRuleActivate');
  if(btn){ btn.disabled=true; btn.textContent = saveAsDraft ? 'Saving draft...' : 'Saving...'; }
  try {
    const body = {
      name: name, trigger_type: trigger_type, trigger_config: trigger_config,
      action_type: action_type, action_config: action_config, is_active: !saveAsDraft,
      priority: ((document.getElementById('newRulePriority') || {}).value || 'normal')
    };
    if (pp) {
      body.automation_type = pp.automation_type;
      body.steps = pp.steps;
      body.sending_hours = pp.sending_hours;
      body.counts_toward_cap = pp.counts_toward_cap;
      body.stop_rules = pp.stop_rules;
      body.trigger_type = pp.trigger_type || trigger_type;
    }
    const res = await API.post('/automation/rules', body);
    if (res && res.warnings && res.warnings.length) alert(res.warnings.join('\n'));
    closeModal();
    toast(saveAsDraft ? 'Rule saved as draft — it will not run until you activate it' : 'Rule created and active','success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['rules']) TAB_LOADERS['rules']();
  } catch(e){
    toast('Could not create rule: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent = saveAsDraft ? 'Save as draft' : 'Save & activate'; }
  }
}

// Pause / resume from the rules list (PATCH /api/automation/rules/:id {is_active}).
// Pausing cancels a step that is still WAITING in the queue (the server answers
// cancelled_pending), so the sentence names the number instead of promising a blanket "it will
// not fire" the queue disagreed with.
async function toggleAutomationRule(id, currentlyActive){
  try {
    let res;
    try {
      res = await API.patch('/automation/rules/' + id, { is_active: !currentlyActive });
    } catch (e1) {
      const msg = ((e1 && e1.message) || '');
      if (currentlyActive && /renewal/i.test(msg)) {
        if (!confirm(msg + ' Turn it off anyway?')) return;
        res = await API.patch('/automation/rules/' + id, { is_active: false, confirm_renewal_off: true });
      } else { throw e1; }
    }
    const cancelled = (res && typeof res.cancelled_pending === 'number') ? res.cancelled_pending : 0;
    toast(currentlyActive
      ? ('Rule paused — it will not fire again' + (cancelled
          ? ', and ' + cancelled + ' waiting step' + (cancelled === 1 ? ' was' : 's were') + ' cancelled'
          : '') + '. Anything already sent is untouched.')
      : 'Rule resumed — it fires on new triggers only; a step cancelled while paused stays cancelled',
      'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['rules']) TAB_LOADERS['rules']();
  } catch (e) { toast('Could not change the rule: ' + ((e && e.message) || e), 'error'); }
}
function setRulePriority(id, val){
  if (!['high','normal','low'].includes(val)) return;
  API.patch('/automation/rules/' + id, { priority: val }).then(function () {
    toast('Priority saved — when the message cap holds several messages for one person, ' +
      (val === 'high' ? 'this one goes before Normal and Low' : (val === 'low' ? 'this one goes after High and Normal' : 'this one goes after High and before Low')) + '.', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['rules']) TAB_LOADERS['rules']();
  }).catch(function (e) {
    toast('Could not save the priority: ' + ((e && e.message) || e), 'error');
  });
}
function ruleNameOf(kind, id) {
  const row = (RULE_PICKERS[kind] || []).find(x => x.id === id);
  return row ? (row.name || row.subject || id) : id;
}
function ruleHumanDelay(mins) {
  if (!mins) return 'no wait';
  if (mins % 1440 === 0) return (mins / 1440) + ' day' + (mins / 1440 === 1 ? '' : 's');
  if (mins % 60 === 0) return (mins / 60) + ' hour' + (mins / 60 === 1 ? '' : 's');
  return mins + ' min';
}
// Live list for the Automation Rules panel. GET /api/automation/rules answers
// {"rules":[{name,trigger_type,action_type,is_active,...}]} (src/automation/handlers.rs::list_rules).
async function loadRulesTab(){
  // Picker names make the config readable ("tag VIP" not "tag 4f2c...").
  try { await loadRulePickers(); } catch (e) {}
  // A rule that sends email needs the automation lane; say so before they build one that cannot run.
  try {
    const mrReady = await loadMailReadiness();
    const mrBanner = mailLaneBanner(mrReady, 'automation', 'Email actions in these rules cannot send yet.');
    const mrPanel = document.getElementById('tabPanels');
    if (mrBanner && mrPanel) mrPanel.insertAdjacentHTML('afterbegin', mrBanner);
  } catch (e) {}
  const el=document.getElementById('rulesList');
  if(!el) return;
  try {
    const rules=famList(await API.get('/automation/rules'), 'rules');
    let rows=[];
    if(Array.isArray(rules)) rows=rules.map(r=>{
      const active = r.is_active !== false;
      // THE ACCOUNT WELCOME (kanban t_13b56431): ONE per account, shown once here and edited in its
      // own screen — it is not a sequence step, and no list has a welcome of its own any more.
      const wc = r.trigger_config || {};
      if (wc.account_welcome === true) {
        const bits = [r.action_type === 'send_sms' ? 'text message' : 'email'];
        bits.push('one welcome per person in this account');
        bits.push(wc.audience === 'lists'
          ? ('only people on ' + ((wc.list_ids || []).length) + ' chosen list' + (((wc.list_ids || []).length) === 1 ? '' : 's'))
          : 'every new contact, any list or source');
        if (Number(wc.delay_seconds || 0) > 0) bits.push('waits ' + ruleHumanDelay(Math.round(Number(wc.delay_seconds) / 60)));
        return '<div class="config-item"><div class="config-info"><div class="config-label">'+escapeHtml(r.name||'Account welcome')+
          ' <span style="font-size:11px;padding:1px 8px;border-radius:10px;background:var(--bg-secondary);color:var(--text-secondary);border:1px solid var(--border)">'+(active?'Active':'Draft')+'</span></div>'+
          '<div class="config-desc">New contact \u2192 '+escapeHtml(bits.join(' \u00b7 '))+'</div></div>'+
          '<div class="config-actions"><button class="btn btn-secondary btn-sm" onclick="lsWelcome()">Edit welcome</button> '+
          '<button class="btn btn-ghost btn-sm" onclick="toggleAutomationRule(\''+escapeHtmlAttr(r.id)+'\','+(active?'true':'false')+')">'+(active?'Pause':'Resume')+'</button></div></div>';
      }
      const tc = r.trigger_config || {};
      const bits = [];
      if (tc.tag_id) bits.push('tag: ' + ruleNameOf('tags', tc.tag_id));
      if (Array.isArray(tc.tag_ids) && tc.tag_ids.length) bits.push('tags: ' + tc.tag_ids.map(id=>ruleNameOf('tags', id)).join(', '));
      if (tc.list_id) bits.push('list: ' + ruleNameOf('lists', tc.list_id));
      // kanban t_aa197a08: which product a Purchase made rule is limited to, by name.
      if (tc.service) bits.push('product: ' + ruleProductName(tc.service));
      if (tc.product_slug) bits.push('product: ' + ruleProductName(tc.product_slug));
      if (tc.product_id) bits.push('product: ' + ruleProductName(tc.product_id));
      if (tc.days_before !== undefined) bits.push('field ' + (tc.field || 'renewal_date') + ', ' + tc.days_before + ' days before');
      if (tc.days !== undefined) bits.push(tc.days + ' days quiet');
      if (tc.min_score !== undefined) bits.push('score \u2265 ' + tc.min_score);
      if (tc.delay_minutes) bits.push('wait ' + ruleHumanDelay(tc.delay_minutes));
      if (tc.condition && tc.condition.type === 'no_reply') bits.push('only if no reply');
      const ac = r.action_config || {};
      if (ac.template_id) bits.push('template: ' + ruleNameOf('templates', ac.template_id));
      if (ac.signature_id) bits.push('signature: ' + ruleNameOf('signatures', ac.signature_id));
      // kanban t_1064fdee (Card 19): the calendar this rule listens to and the one it links to,
      // by NAME — the ID is what is stored.
      const calName = id => { const c = (RULE_PICKERS.calendars || []).find(x => x.id === id); return c ? (c.name + (c.is_active ? '' : ' (switched off)')) : 'this calendar'; };
      if (tc.calendar_id) bits.push('calendar: ' + calName(tc.calendar_id));
      if (ac.calendar_id) bits.push('sends the link for: ' + calName(ac.calendar_id));
      if (r.paused_reason) bits.push('PAUSED \u2014 ' + r.paused_reason);
      // MESSAGE CAP PRIORITY (kanban t_3381e438): High / Normal / Low, editable on the row.
      const prio = ['high', 'normal', 'low'].includes(r.priority) ? r.priority : 'normal';
      const prioSel = '<select title="Priority when the message cap holds several messages for one person" onchange="setRulePriority(\'' + escapeHtmlAttr(r.id) + '\', this.value)" style="width:auto;padding:2px 6px;font-size:12px">' +
        '<option value="high"' + (prio === 'high' ? ' selected' : '') + '>High priority</option>' +
        '<option value="normal"' + (prio === 'normal' ? ' selected' : '') + '>Normal priority</option>' +
        '<option value="low"' + (prio === 'low' ? ' selected' : '') + '>Low priority</option></select>';
      return '<div class="config-item"><div class="config-info"><div class="config-label">'+escapeHtml(r.name||'\u2014')+
        ' <span style="font-size:11px;padding:1px 8px;border-radius:10px;background:'+(active?'var(--bg-secondary)':'var(--bg-secondary)')+';color:'+(active?'var(--text-primary)':'var(--text-secondary)')+';border:1px solid var(--border)">'+(active?'Active':'Draft')+'</span></div>'+
        '<div class="config-desc">'+escapeHtml(String(r.trigger_type||''))+' \u2192 '+escapeHtml(String(r.action_type||''))+(bits.length?' \u00b7 '+escapeHtml(bits.join(' \u00b7 ')):'')+'</div></div>'+
        '<div class="config-actions">'+prioSel+' <button class="btn btn-ghost btn-sm" onclick="toggleAutomationRule(\''+escapeHtmlAttr(r.id)+'\','+(active?'true':'false')+')">'+(active?'Pause':'Resume')+'</button></div></div>';
    });
    el.innerHTML=rows.length?('<div class="config-list">'+rows.join('')+'</div>'):'<p style="color:var(--text-secondary)">No rules yet. Use &ldquo;+ New Rule&rdquo;.</p>';
  } catch(e){
    if (e && e.planGate) {
      // THE BUILDER'S OWN GATE, STATED IN PLACE (measured 2026-12-06 on a Free account: the screen
      // offered "+ New Rule" and the full How-It-Works explainer, and a rule authored there was
      // refused 402 ONLY at save — so the form looked usable and could never work). The cadence panel
      // ABOVE is not plan-gated and keeps running on every plan, so the two builder controls are
      // removed and the gate is said where the list would have been, with the server's own sentence.
      const wrap = document.getElementById('newRuleWrap'); if (wrap) wrap.remove();
      const bb = document.getElementById('ruleBuilderBlock'); if (bb) bb.remove();
      el.innerHTML = card('Build your own rules — not on this plan',
        '<p style="color:var(--text-secondary);margin-bottom:10px">' + escapeHtml(planGateText(e)) + '</p>' +
        '<p style="color:var(--text-secondary);margin-bottom:12px">Your follow-up cadence above is included on every plan and keeps running — pause it or change a wait there any time. Writing rules of your own is a paid capability.</p>' +
        '<button class="btn btn-primary btn-sm" onclick="openUpgradeModal()">See plans</button>', '');
      return;
    }
    el.innerHTML = (e && e.planGate)
      ? '<p style="color:var(--text-secondary)">🔒 '+escapeHtml(planGateText(e))+'</p>'
      : '<p style="color:var(--text-secondary)">Rules unavailable: '+escapeHtml(planGateText(e))+'</p>';
  }
}

// ── Monitoring: the If-Not-Then delay queue (GET list + DELETE cancel) ──────
async function ruleLoadScheduled() {
  const el = document.getElementById('ruleScheduled');
  if (!el) return;
  let d;
  try { d = await API.get('/events/delayed?per_page=25'); }
  catch (e) { el.innerHTML = icErr('Could not read the scheduled follow-up queue', e.message); return; }
  // The STATE comes from the API, which derives it from what actually happened: a row whose
  // condition was evaluated but whose action failed is "failed", never "executed" (measured
  // 2026-12-11 — a CreateTask that never wrote a task read as done, and the reason shown was the
  // CONDITION's, not the failure's). Keep the fallback for an older server so the panel still
  // renders while a deploy is rolling.
  const STATE_BADGE = {
    pending: '<span class="badge badge-success">pending</span>',
    executed: '<span class="badge badge-muted">executed</span>',
    failed: '<span class="badge badge-danger" style="background:#fee2e2;color:#991b1b;border:1px solid #fca5a5">failed</span>',
    skipped: '<span class="badge badge-muted" title="The condition was not met, so nothing was attempted">skipped</span>',
    cancelled: '<span class="badge badge-muted">cancelled</span>'
  };
  const rows = ((d && d.delayed_actions) || []).map(function (a) {
    const state = a.state || (a.cancelled ? 'cancelled' : (a.executed ? 'executed' : 'pending'));
    // Why it did not happen, in the row's own words: the failure when the action failed, otherwise
    // the dispatcher's reason (e.g. "contact replied since the trigger — not sent").
    const why = a.error ? String(a.error) : (state === 'failed' || state === 'skipped' ? String(a.reason || '') : '');
    return [
      escapeHtml(String(a.condition_type || '')),
      escapeHtml(String(a.action_type || '')) +
        (why ? '<div style="font-size:11px;color:' + (a.error ? '#991b1b' : 'var(--text-secondary)') + ';margin-top:2px">' + escapeHtml(why) + '</div>' : ''),
      a.execute_at ? new Date(a.execute_at).toLocaleString() : '—',
      STATE_BADGE[state] || '<span class="badge badge-muted">' + escapeHtml(state) + '</span>',
      a.cancelled ? '' :
        '<button class="btn btn-ghost btn-xs" onclick="monCancelDelayed(\'' + escapeHtmlAttr(a.id) + '\')">Cancel</button>'
    ];
  });
  const pending = (d && typeof d.pending_total === 'number') ? d.pending_total : null;
  const failed = (d && typeof d.failed_total === 'number') ? d.failed_total : 0;
  const count = pending === null ? ((d && d.total) || 0) : pending;
  el.innerHTML = card('⏱ Scheduled follow-ups (' + count + ' waiting)',
    '<p style="color:var(--text-secondary);margin:0">The If-Not-Then delay queue. Account-health monitoring schedules these; ' +
    'cancelling one stops the follow-up before it fires.</p>' +
    (failed > 0
      ? '<p style="margin:6px 0 0;padding:8px 10px;border:1px solid #fca5a5;background:#fef2f2;border-radius:6px;color:#991b1b;font-size:12px">' +
        failed + ' follow-up' + (failed === 1 ? '' : 's') + ' ran but did NOT happen — the reason is on the row. ' +
        'The rule stayed on; the next trigger will try again.</p>'
      : '') +
    dataTable(['Condition', 'Action', 'Runs at', 'State', ''], rows, 'Nothing scheduled.'), '');
}
/* tab registry entry moved out of the base literal */
// ── Your follow-up cadence: ON by default, rules not AI (David, 2026-12-04) ─────────────────────
// The product point, in his words: "a CRM should not make a customer BUILD a workflow to get
// ordinary sales behaviour." Every account arrives with these steps already running; the screen
// exists so the customer can SEE that, retime it, pause it — and see which steps cost AI credits
// (none of the defaults do) and why.
//
// Wired to the real backend: GET /api/cadence, PATCH /api/cadence/steps/:id,
// POST /api/cadence/steps/restore (src/cadence/handlers.rs). That router is deliberately NOT behind
// the automation plan gate, so a free account can read and edit its cadence even though building
// its own rules is a paid capability.
let CADENCE_CACHE = null;

function cadenceStepRow(st) {
  const active = st.is_active !== false;
  const badge = '<span style="font-size:11px;padding:1px 8px;border-radius:10px;background:var(--bg-secondary);color:' +
    (active ? 'var(--text-primary)' : 'var(--text-secondary)') + ';border:1px solid var(--border)">' +
    (active ? 'Running' : 'Paused') + '</span>';
  const cost = '<span style="font-size:11px;padding:1px 8px;border-radius:10px;background:var(--bg-secondary);color:var(--text-secondary);border:1px solid var(--border)" title="A rule decides by comparing facts, so it spends no AI credits.">Rule &middot; no AI credits</span>';
  const ran = st.runs
    ? ('Ran ' + st.runs + ' time' + (st.runs === 1 ? '' : 's') + (st.last_run_at ? ' - last ' + new Date(st.last_run_at).toLocaleString() : ''))
    : 'Not triggered yet';
  const canRetime = st.step === 'no_reply_3d' || st.step === 'quiet_30d';
  return '<div class="config-item"><div class="config-info">' +
    '<div class="config-label">' + escapeHtml(st.name || st.step || '—') + ' ' + badge + ' ' + cost + '</div>' +
    '<div class="config-desc">When: ' + escapeHtml(st.when || '') + ' &rarr; ' + escapeHtml(st.then || '') +
      ' &middot; ' + escapeHtml(ran) + '</div></div>' +
    '<div class="config-actions">' +
      (canRetime ? '<button class="btn btn-ghost btn-sm" onclick="cadenceRetime(\'' + escapeHtmlAttr(String(st.id)) + '\',\'' + escapeHtmlAttr(st.step) + '\')">Change wait</button> ' : '') +
      '<button class="btn btn-ghost btn-sm" onclick="cadenceToggle(\'' + escapeHtmlAttr(String(st.id)) + '\',' + (active ? 'true' : 'false') + ')">' + (active ? 'Pause' : 'Resume') + '</button>' +
    '</div></div>';
}

function cadencePanelHtml(c) {
  const steps = (c && c.steps) || [];
  const body = steps.length
    ? '<div class="config-list">' + steps.map(cadenceStepRow).join('') + '</div>'
    : '<p style="color:var(--text-secondary)">No cadence steps on this account yet.</p>';
  const missing = (c && c.missing_steps) || [];
  const restore = missing.length
    ? '<p style="margin-top:10px;color:var(--text-secondary)">' + missing.length + ' default step' + (missing.length === 1 ? ' is' : 's are') +
      ' missing from this account. <button class="btn btn-secondary btn-sm" onclick="cadenceRestore()">Put the default steps back</button></p>'
    : '';
  return card('Your follow-up cadence — already running',
    '<p style="color:var(--text-secondary);margin:0 0 12px">CoreSwift starts every account with these steps switched on. Each one is a <strong>rule</strong>: it checks something that already happened (a new contact, ' +
    'three days passing, a reply that did not arrive, an email opened) and, when the answer is yes, puts a task in front of a person. Nothing here uses AI credits, and you never have to build anything — change a wait or pause a step if you want to.</p>' +
    body + restore, '');
}

function cadenceCostHtml(c) {
  const ai = (c && c.ai) || {};
  const aiRows = (ai.steps || []).map(s => '<li><strong>' + escapeHtml(s.name) + '</strong> — ' + escapeHtml(s.where) +
    '<br><span style="color:var(--text-secondary);font-size:12px">' + escapeHtml(s.why) + '</span></li>').join('');
  const sent = (c && c.sentiment) || {};
  return card('What uses AI credits and what does not',
    '<div class="grid-2">' +
      '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)">' +
        '<strong>&#10003; No AI credits — decisions a rule can make</strong>' +
        '<ul style="margin:8px 0 0;padding-left:18px;color:var(--text-secondary);font-size:13px">' +
          '<li>The four cadence steps above</li>' +
          '<li>Lead score points and thresholds (add the points, compare the total)</li>' +
          '<li>' + escapeHtml(sent.name || 'Ticket sentiment') + ' — ' + escapeHtml(sent.how || 'word matches on the message') + '</li>' +
        '</ul></div>' +
      '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)">' +
        '<strong>&#9670; Uses AI — where something has to be understood</strong>' +
        '<ul style="margin:8px 0 0;padding-left:18px;color:var(--text-secondary);font-size:13px">' + aiRows + '</ul></div>' +
    '</div>' +
    '<p style="margin:12px 0 0;color:var(--text-secondary)">The divide is the point. &ldquo;Has this client got the tag?&rdquo; is a yes/no check, so a rule answers it and no credit is spent. ' +
    '&ldquo;Is this client unhappy with us?&rdquo; needs something to understand what they meant — that is where AI earns its keep. AI sits on top of the rules, never instead of them.</p>', '');
}

function cadenceByokHtml(c) {
  const ai = (c && c.ai) || {};
  const state = ai.own_key
    ? 'This account already has its own AI key: AI steps run on your key and your provider bills you directly.'
    : 'This account has no AI key of its own yet, so ' + escapeHtml(ai.no_key_sentence || 'AI features need an AI provider key on this account.');
  return card('Bring your own AI key — we do not mark up or resell credits',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Add your own AI key under <strong>Settings &rarr; AI</strong>. We do not resell AI credits and we add no markup: ' +
    'when a step uses AI it runs on <strong>your</strong> key, at your provider&rsquo;s price, and you can see every call — its tokens and which key paid — on the <strong>AI usage</strong> panel of the AI Assistant screen. ' +
    'That is why the cheap path stays cheap: the rules cost nothing, and the few steps that do need AI cost you what they cost.</p>' +
    '<p style="margin:0 0 12px">' + state + '</p>' +
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'ai-settings\')">Open AI providers</button> ' +
    '<button class="btn btn-ghost btn-sm" onclick="switchTab(\'ai-assistant\')">See AI usage</button>', '');
}

async function loadCadencePanel() {
  const el = document.getElementById('cadencePanel');
  if (!el) return;
  let c = null;
  try {
    const d = await API.get('/cadence');
    c = (d && d.cadence) || null;
    CADENCE_CACHE = c;
  } catch (e) {
    el.innerHTML = card('Your follow-up cadence', '<p style="color:var(--text-secondary)">Could not read the cadence: ' + escapeHtml(e && e.message || String(e)) + '</p>', '');
    return;
  }
  el.innerHTML = cadencePanelHtml(c) + '<br>' + cadenceCostHtml(c) + '<br>' + cadenceByokHtml(c);
}

async function cadenceToggle(id, currentlyActive) {
  try {
    const res = await API.patch('/cadence/steps/' + encodeURIComponent(id), { is_active: !currentlyActive });
    const cancelled = res && typeof res.cancelled_pending === 'number' ? res.cancelled_pending : 0;
    toast(currentlyActive
      ? ('Step paused — it will not fire again' + (cancelled ? ', and ' + cancelled + ' waiting task' + (cancelled === 1 ? ' was' : 's were') + ' cancelled' : '') + '.')
      : 'Step resumed — it fires on new events only.', 'success');
    loadCadencePanel();
  } catch (e) { toast('Could not change the step: ' + ((e && e.message) || e), 'error'); }
}

// The wait is a number the operator states. This used to be a browser prompt() box — unlabelled,
// and silently doing nothing wherever a browser blocks prompts (kanban t_9d56667e).
function cadenceRetime(id, step) {
  const label = step === 'quiet_30d' ? 'Days of silence before the win-back' : 'Days to wait before the nudge';
  const current = step === 'quiet_30d' ? '30' : '3';
  showModal('Change the wait',
    '<p class="config-desc">How long the step waits before it fires. Any whole number of days from 1 to 90.</p>' +
    '<div class="form-group"><label for="cadenceDays">' + escapeHtml(label) + '</label>' +
    '<input type="number" id="cadenceDays" min="1" max="90" step="1" value="' + current + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cadenceRetimeSave(\'' + escapeHtmlAttr(String(id)) + '\')">Save wait</button>');
  const el = document.getElementById('cadenceDays');
  if (el) { el.focus(); if (el.select) el.select(); }
}

async function cadenceRetimeSave(id) {
  const el = document.getElementById('cadenceDays');
  const raw = ((el && el.value) || '').trim();
  const days = parseInt(raw, 10);
  if (!/^[0-9]+$/.test(raw) || !days || days < 1 || days > 90) {
    toast('Choose a whole number of days between 1 and 90.', 'error');
    if (el) el.focus();
    return;
  }
  try {
    await API.patch('/cadence/steps/' + encodeURIComponent(id), { days: days });
    closeModal();
    toast('Wait changed to ' + days + ' day' + (days === 1 ? '' : 's'), 'success');
    loadCadencePanel();
  } catch (e) { toast('Could not change the wait: ' + ((e && e.message) || e), 'error'); }
}

async function cadenceRestore() {
  try {
    const res = await API.post('/cadence/steps/restore', {});
    toast('Default steps restored' + (res && res.added ? ' (' + res.added + ' added)' : ''), 'success');
    loadCadencePanel();
  } catch (e) { toast('Could not restore the steps: ' + ((e && e.message) || e), 'error'); }
}

TAB_RENDERERS['rules'] = () => {
    return pageHeader('Automation Rules', 'IF-THIS-THEN-THAT automation engine',
      '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'templates\')">Message templates →</button> ' +
      '<button class="btn btn-secondary btn-sm" onclick="autoImportToCanvas()" title="Move these rules onto the Automation canvas">Move to the canvas</button> ' +
      '<span id="newRuleWrap"><button class="btn btn-primary btn-sm" onclick="showAddRuleModal()">+ New Rule</button></span>') +
    '<div id="rulesContent">' +
      '<div id="cadencePanel"><div class="loading-wrap"><div class="spinner"></div> Loading your cadence...</div></div>' +
      '<br>' +
      '<div id="ruleBuilderBlock">' +
      card('How It Works', '<p style="color:var(--text-secondary);margin-bottom:12px">Create powerful automations with a simple trigger → action model.</p>' +
        '<div class="grid-2" style="margin-top:12px">' +
          '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)"><strong>📥 Triggers</strong><br><small style="color:var(--text-secondary)">Tag added or removed, added to or removed from a list, deal stage changed, lead score changed, contact created, email opened, a date coming up (renewal), no activity for N days</small></div>' +
          '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)"><strong>📤 Actions</strong><br><small style="color:var(--text-secondary)">Send an email or SMS template, add or remove a tag, add to or remove from a list, notify a user, call a webhook — optionally after a wait, and only if the contact has not replied</small></div>' +
        '</div>', '') +
      '</div>' +
      '<br>' +
      card('Rules', '<div id="rulesList"><div class="loading-wrap"><div class="spinner"></div> Loading rules...</div></div>', '') +
      // THE SCHEDULED FOLLOW-UP QUEUE LIVES ON THE SCREEN A CUSTOMER OPENS (2026-12-11).
      // The render existed only inside the Monitoring tab, which is in ADMIN_MENU — platform
      // admins only — so a customer's own delayed follow-up (including one that ran and did NOT
      // happen, whose reason is on the row) was invisible to the customer who owns it. The queue
      // reads GET /events/delayed, which the plan catalogue enables on EVERY plan, the same way the
      // cadence panel above does; it needs no automation entitlement.
      '<br>' +
      '<div id="ruleScheduled"></div>' +
    '</div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['rules'] = async () => { await loadCadencePanel(); await loadRulesTab(); await ruleLoadScheduled(); };

/* MOVE THE OLD RULES ONTO THE CANVAS (CARD 22, INSTALL.md step 6). The server moves every rule
   it can build: a moved rule is switched off here as soon as the canvas copy is on, and its
   answer is shown in plain words. A rule the canvas cannot build yet keeps running here and is
   named, so nothing ever stops silently and nothing runs twice. */
window.autoImportToCanvas = async function () {
  const go = confirm('Move your existing rules onto the canvas? Rules the canvas can build are moved and switched off here. Anything it cannot build yet stays running as it is.');
  if (!go) return;
  try {
    const r = await API.post('/automation/rules/import-to-canvas', {});
    const rows = (r && r.results) || [];
    const moved = rows.filter(x => x.state === 'published').length;
    const kept = rows.filter(x => x.state !== 'published');
    let msg = rows.length === 0 ? 'There are no rules on this account to move.'
      : (moved ? moved + ' rule(s) moved to the canvas and switched off here.' : 'No rule was moved yet.');
    if (kept.length) {
      msg += '\n\nStill running here — rebuild these on the canvas:\n' +
        kept.map(x => '• ' + ((x.issues && x.issues[0] && x.issues[0].message) || 'This rule needs a look on the canvas.')).join('\n');
    }
    alert(msg);
    if (typeof loadRulesTab === 'function') await loadRulesTab();
    if (typeof loadCadencePanel === 'function') await loadCadencePanel();
  } catch (e) {
    alert((e && e.message) || 'The rules could not be moved just now. Nothing was changed.');
  }
};


// ── automation presets (kanban t_1f2acf89) ─────────────────────────────────────────────────────
let AUTO_PRESET_LIST = null;
let AUTO_PRESET_CUR = null;
let AUTO_PRESET_DIRTY = false;

async function presetInit() {
  try {
    if (!AUTO_PRESET_LIST) AUTO_PRESET_LIST = (await API.get('/automation/presets')) || { presets: [], own: [] };
  } catch (e) { AUTO_PRESET_LIST = { presets: [], own: [] }; }
  const sel = document.getElementById('newRuleType');
  if (!sel) return;
  const all = (AUTO_PRESET_LIST.presets || []).concat(AUTO_PRESET_LIST.own || []);
  sel.innerHTML = '<option value="">Choose a type…</option>' +
    all.map(p => '<option value="' + escapeHtmlAttr(p.type) + '">' + escapeHtml(p.name) + (p.is_own ? ' (my preset)' : '') + '</option>').join('');
  const trig = document.getElementById('newRuleTrigger');
  if (trig && !trig._presetBound) { trig.addEventListener('change', presetCheckChanged); trig._presetBound = true; }
}
function presetByType(t) {
  const L = AUTO_PRESET_LIST || { presets: [], own: [] };
  return (L.presets || []).concat(L.own || []).find(p => p.type === t) || null;
}
function presetDefaults(p) {
  const steps = (p.steps || []);
  const first = steps[0] || { subject: '', body: '' };
  const h = p.sending_hours || { start: '09:00', end: '20:00' };
  return {
    sends: p.send_schedule_text || '',
    stops: (p.stop_rules || []).join(', '),
    start: h.start || '09:00',
    end: h.end || '20:00',
    cap: p.counts_toward_cap ? 'counts' : 'no',
    subject: first.subject || '',
    body: first.body || '',
    starts: (p.starts_when && p.starts_when.label) || '',
    trigger_type: (p.starts_when && p.starts_when.trigger_type) || ''
  };
}
function presetFill() {
  if (!AUTO_PRESET_CUR) return;
  const d = presetDefaults(AUTO_PRESET_CUR);
  const set = (id, v) => { const el = document.getElementById(id); if (el) el.value = v; };
  set('presetStarts', d.starts); set('presetSends', d.sends); set('presetStops', d.stops);
  set('presetHoursStart', d.start); set('presetHoursEnd', d.end); set('presetCap', d.cap);
  set('presetSubject', d.subject); set('presetBody', d.body);
  const fields = document.getElementById('presetFields');
  if (fields) fields.style.display = '';
  const trig = document.getElementById('newRuleTrigger');
  if (trig && d.trigger_type) { trig.value = d.trigger_type; if (typeof ruleConfigChanged === 'function') ruleConfigChanged(); }
  const act = document.getElementById('newRuleAction');
  if (act) act.value = 'send_email';
  const steps = AUTO_PRESET_CUR.steps || [];
  const note = document.getElementById('presetStepNote');
  if (note) note.textContent = steps.length > 1 ? ('This type sends ' + steps.length + ' messages in all. The first one is above; the rest load with the preset.') : '';
  const sum = document.getElementById('presetSummary');
  if (sum) sum.textContent = 'Starts when ' + d.starts + ' · ' + d.sends + ' · Stops when ' + d.stops;
  AUTO_PRESET_DIRTY = false;
  presetCheckChanged();
}
function presetCheckChanged() {
  if (!AUTO_PRESET_CUR) return;
  const d = presetDefaults(AUTO_PRESET_CUR);
  const val = id => ((document.getElementById(id) || {}).value || '');
  const marks = [
    ['markSends', val('presetSends') !== d.sends],
    ['markStops', val('presetStops') !== d.stops],
    ['markHours', val('presetHoursStart') !== d.start || val('presetHoursEnd') !== d.end],
    ['markCap', val('presetCap') !== d.cap],
    ['markMsg', val('presetSubject') !== d.subject || val('presetBody') !== d.body]
  ];
  const trig = val('newRuleTrigger');
  marks.push(['markStarts', !!(trig && d.trigger_type && trig !== d.trigger_type)]);
  let changed = 0;
  marks.forEach(function (m) { const el = document.getElementById(m[0]); if (el) el.textContent = m[1] ? 'Changed' : ''; if (m[1]) changed++; });
  const note = document.getElementById('presetChangedNote');
  if (note) note.textContent = changed ? (changed + (changed === 1 ? ' setting' : ' settings') + ' changed from the preset') : 'Using the preset';
  AUTO_PRESET_DIRTY = changed > 0;
}
function presetTypeChanged() {
  const t = ((document.getElementById('newRuleType') || {}).value || '');
  const next = presetByType(t);
  if (!next) {
    AUTO_PRESET_CUR = null;
    const f = document.getElementById('presetFields'); if (f) f.style.display = 'none';
    const n = document.getElementById('presetChangedNote'); if (n) n.textContent = '';
    const sm = document.getElementById('presetSummary'); if (sm) sm.textContent = '';
    return;
  }
  if (AUTO_PRESET_DIRTY && AUTO_PRESET_CUR && !confirm('Replace your changes with the ' + next.name + ' preset?')) {
    const sel = document.getElementById('newRuleType'); if (sel) sel.value = AUTO_PRESET_CUR.type;
    return;
  }
  AUTO_PRESET_CUR = next;
  presetFill();
}
function presetReset() { if (AUTO_PRESET_CUR) presetFill(); }
function presetPayload() {
  if (!AUTO_PRESET_CUR) return null;
  const p = AUTO_PRESET_CUR;
  const d = presetDefaults(p);
  const val = id => ((document.getElementById(id) || {}).value || '');
  const steps = (p.steps || []).map(s => Object.assign({}, s));
  if (steps.length) { steps[0].subject = val('presetSubject') || steps[0].subject; steps[0].body = val('presetBody') || steps[0].body; }
  const sendsText = val('presetSends').trim();
  if (sendsText && sendsText !== d.sends) {
    const days = [];
    const re = /day\s*(\d+(?:\s*(?:,|and)\s*\d+)*)/gi; let m;
    while ((m = re.exec(sendsText))) { m[1].split(/[^0-9]+/).filter(Boolean).forEach(n => days.push(parseInt(n, 10))); }
    const rightAway = /right away|immediately|as soon/i.test(sendsText);
    if (days.length && steps.every(s => (s.anchor || 'trigger') === 'trigger')) {
      if (rightAway) days.unshift(0);
      const rebuilt = days.map(function (day, i) {
        const base = steps[Math.min(i, steps.length - 1)] || {};
        return { anchor: 'trigger', offset_minutes: day * 1440, subject: base.subject || '', body: base.body || '' };
      });
      steps.length = 0; steps.push.apply(steps, rebuilt);
    }
  }
  const stops = val('presetStops').split(',').map(s => s.trim()).filter(Boolean);
  return {
    automation_type: p.type,
    steps: steps,
    sending_hours: { start: val('presetHoursStart') || d.start, end: val('presetHoursEnd') || d.end, tz: 'contact' },
    counts_toward_cap: val('presetCap') !== 'no',
    stop_rules: stops,
    trigger_type: val('newRuleTrigger') || d.trigger_type
  };
}
async function presetSaveOwn() {
  if (!AUTO_PRESET_CUR) { toast('Choose a type first', 'error'); return; }
  const name = (prompt('Name this preset (only your account can see it)') || '').trim();
  if (!name) return;
  const pl = presetPayload();
  try {
    const settings = {
      group: AUTO_PRESET_CUR.group,
      starts_when: AUTO_PRESET_CUR.starts_when,
      send_schedule_text: ((document.getElementById('presetSends') || {}).value || ''),
      steps: pl.steps,
      stop_rules: pl.stop_rules,
      counts_toward_cap: pl.counts_toward_cap,
      sending_hours: pl.sending_hours,
      starter_messages: (AUTO_PRESET_CUR.starter_messages || []),
      legal_required: !!AUTO_PRESET_CUR.legal_required
    };
    const res = await API.post('/automation/presets', { name: name, based_on: AUTO_PRESET_CUR.type, settings: settings });
    AUTO_PRESET_LIST = null;
    await presetInit();
    const sel = document.getElementById('newRuleType');
    if (sel && res && res.type) { sel.value = res.type; AUTO_PRESET_CUR = presetByType(res.type) || AUTO_PRESET_CUR; }
    toast('Saved your preset "' + name + '" — only this account can see it', 'success');
  } catch (e) { toast('Could not save preset: ' + ((e && e.message) || e), 'error'); }
}
