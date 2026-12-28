/* CoreSwift console module: next step (kanban t_b1f2de71).
 *
 * The "Next step" box on the contact record: ONE suggestion, a short reason that points at real
 * records, and a drafted message, with three buttons — Approve and send, Edit, Dismiss.
 *
 * Nothing here sends by itself. The drafted message is an agent draft in the approval queue
 * (Approvals screen), and "Approve and send" calls POST /next-steps/:id/approve, which is that
 * queue's own send door. Opening the contact calls POST /next-steps/contact/:id/generate, which
 * hands back the saved suggestion while the contact has no new activity (no AI call is made).
 */

const NS_STATE = { data: null, editing: false, busy: false };

// The box as the API answers it. One function paints every state, so the screen can never show a
// suggestion beside the wrong sentence.
function nsBoxHtml(d) {
  if (!d) return '';
  const guide = '<div style="font-size:12px;color:var(--text-secondary);margin-top:8px">' +
    escapeHtml(d.guide || '') + '</div>';
  const head = '<div style="display:flex;align-items:baseline;justify-content:space-between;gap:8px">' +
    '<h4 style="margin:0 0 6px">Next step</h4>' +
    '<span style="font-size:11px;color:var(--text-secondary)">one suggestion</span></div>';

  if (d.state === 'blocked') {
    return '<div class="card" id="nsBox" style="margin-bottom:12px"><div class="card-body">' + head +
      '<p style="margin:0;color:var(--text-secondary)">' + escapeHtml(d.sentence || '') + '</p>' +
      guide + '</div></div>';
  }
  if (!d.state || d.state === 'none' || d.state === 'nothing_to_do') {
    return '<div class="card" id="nsBox" style="margin-bottom:12px"><div class="card-body">' + head +
      '<p style="margin:0;color:var(--text-secondary)">' +
      escapeHtml(d.sentence || 'Nothing to follow up on yet.') + '</p>' + guide + '</div></div>';
  }

  const draft = d.draft || null;
  const facts = (d.facts || []).map(function (f) {
    return '<li style="margin:2px 0"><span style="color:var(--text-secondary)">' +
      escapeHtml(f.label || f.kind || '') + ':</span> ' + escapeHtml(f.detail || '') + '</li>';
  }).join('');

  let actions = '';
  if (d.state === 'suggested' && draft && draft.status === 'draft' && !NS_STATE.editing) {
    actions = '<div style="display:flex;gap:8px;margin-top:12px;flex-wrap:wrap">' +
      '<button class="btn btn-primary btn-sm" data-ops="next-step-approve" onclick="nsApprove()"' +
      (NS_STATE.busy ? ' disabled' : '') + '>Approve and send</button>' +
      '<button class="btn btn-secondary btn-sm" data-ops="next-step-edit" onclick="nsStartEdit()">Edit</button>' +
      '<button class="btn btn-ghost btn-sm" data-ops="next-step-dismiss" onclick="nsDismiss()">Dismiss</button>' +
      '</div>';
  }
  if (d.state === 'suggested' && d.channel === 'phone') {
    actions = '<div style="display:flex;gap:8px;margin-top:12px;flex-wrap:wrap">' +
      '<button class="btn btn-ghost btn-sm" data-ops="next-step-dismiss" onclick="nsDismiss()">Dismiss</button>' +
      '</div>';
  }

  let message = '';
  if (draft) {
    if (NS_STATE.editing) {
      message = '<div class="form-group" style="margin:12px 0 6px"><label>Subject</label>' +
        '<input type="text" id="nsEditSubject" value="' + escapeHtmlAttr(draft.subject || '') + '"></div>' +
        '<div class="form-group"><label>Message</label>' +
        '<textarea id="nsEditBody" rows="9" style="width:100%">' + escapeHtml(draft.body || '') + '</textarea></div>' +
        '<div style="display:flex;gap:8px;margin-top:8px">' +
        '<button class="btn btn-primary btn-sm" data-ops="next-step-save" onclick="nsSaveEdit()"' +
        (NS_STATE.busy ? ' disabled' : '') + '>Save</button>' +
        '<button class="btn btn-ghost btn-sm" onclick="nsCancelEdit()">Cancel</button></div>';
    } else {
      message = '<div style="margin-top:10px;border:1px solid rgba(128,128,128,.25);border-radius:8px;padding:10px">' +
        '<div style="font-size:12px;color:var(--text-secondary)">To: ' +
        escapeHtml(d.recipient || '') + (d.channel === 'phone' ? ' (no email — call)' : '') + '</div>' +
        '<div style="font-weight:600;margin:6px 0" id="nsSubject">' + escapeHtml(draft.subject || '') + '</div>' +
        '<div style="white-space:pre-wrap" id="nsBody">' + escapeHtml(draft.body || '') + '</div>' +
        '</div>';
    }
  }

  let status = '';
  if (d.state === 'sent') {
    status = '<p style="margin:10px 0 0;color:var(--success,#16a34a)">' +
      escapeHtml(d.sentence || 'Approved and queued for sending.') + '</p>';
  } else if (d.state === 'dismissed') {
    status = '<p style="margin:10px 0 0;color:var(--text-secondary)">' +
      escapeHtml(d.sentence || 'Dismissed.') + '</p>';
  } else if (d.stale) {
    status = '<p style="margin:10px 0 0;color:var(--text-secondary)">' +
      escapeHtml(d.sentence || '') + '</p>';
  }

  const draftState = draft ? (draft.status === 'sent' ? 'sent' : draft.status === 'declined' ? 'dismissed' : 'draft') : '';
  return '<div class="card" id="nsBox" style="margin-bottom:12px" data-ns-state="' + escapeHtmlAttr(d.state || '') +
    '" data-ns-draft="' + escapeHtmlAttr(draftState) + '"><div class="card-body">' + head +
    '<div style="font-size:15px;font-weight:600;margin-bottom:4px" id="nsSuggestion">' + escapeHtml(d.suggestion || '') + '</div>' +
    '<div style="font-size:13px" id="nsReason">' + escapeHtml(d.reason || '') + '</div>' +
    (facts ? '<ul style="margin:8px 0 0;padding-left:18px;font-size:12px;color:var(--text-secondary)">' + facts + '</ul>' : '') +
    message + status +
    (d.note ? '<p style="margin:8px 0 0;font-size:12px;color:var(--text-secondary)">' + escapeHtml(d.note) + '</p>' : '') +
    actions + guide + '</div></div>';
}

function nsRerender() {
  const el = document.getElementById('nsBox');
  if (!el) return;
  const wrap = document.createElement('div');
  wrap.innerHTML = nsBoxHtml(NS_STATE.data);
  el.replaceWith(wrap.firstElementChild);
}

// Called from editContact() — opening the contact record IS opening the box.
async function nsLoadForContact(contactId) {
  const d = await API.post('/next-steps/contact/' + encodeURIComponent(contactId) + '/generate', {});
  NS_STATE.data = d;
  NS_STATE.editing = false;
  NS_STATE.busy = false;
  return nsBoxHtml(d);
}

function nsBoxError(e) {
  return '<div class="card" id="nsBox" style="margin-bottom:12px"><div class="card-body">' +
    '<h4 style="margin:0 0 6px">Next step</h4>' +
    '<p style="margin:0;color:var(--text-secondary)">The next step could not be worked out just now: ' +
    escapeHtml((e && e.message) || String(e || '')) + '. Nothing was sent.</p></div></div>';
}

async function nsApprove() {
  const d = NS_STATE.data;
  if (!d || !d.id || NS_STATE.busy) return;
  NS_STATE.busy = true;
  nsRerender();
  try {
    const out = await API.post('/next-steps/' + encodeURIComponent(d.id) + '/approve', {});
    NS_STATE.data = out;
    NS_STATE.editing = false;
    NS_STATE.busy = false;
    nsRerender();
    const sentence = (out.approval && out.approval.sentence) || out.sentence || 'Approved and queued.';
    toast(sentence, 'success');
  } catch (e) {
    NS_STATE.busy = false;
    nsRerender();
    toast('Not sent: ' + ((e && e.message) || e), 'error');
  }
}

async function nsDismiss() {
  const d = NS_STATE.data;
  if (!d || !d.id || NS_STATE.busy) return;
  NS_STATE.busy = true;
  try {
    const out = await API.post('/next-steps/' + encodeURIComponent(d.id) + '/dismiss', {});
    NS_STATE.data = out;
    NS_STATE.editing = false;
    NS_STATE.busy = false;
    nsRerender();
    toast('Dismissed — it stays hidden until this contact has new activity.', 'success');
  } catch (e) {
    NS_STATE.busy = false;
    toast('Could not dismiss: ' + ((e && e.message) || e), 'error');
  }
}

function nsStartEdit() {
  NS_STATE.editing = true;
  nsRerender();
}

function nsCancelEdit() {
  NS_STATE.editing = false;
  nsRerender();
}

async function nsSaveEdit() {
  const d = NS_STATE.data;
  if (!d || !d.id || NS_STATE.busy) return;
  const subj = document.getElementById('nsEditSubject');
  const body = document.getElementById('nsEditBody');
  if (!body || !String(body.value || '').trim()) { toast('A draft needs a message body', 'error'); return; }
  NS_STATE.busy = true;
  try {
    const out = await API.patch('/next-steps/' + encodeURIComponent(d.id), {
      subject: subj ? subj.value : '',
      body: body.value
    });
    NS_STATE.data = out;
    NS_STATE.editing = false;
    NS_STATE.busy = false;
    nsRerender();
    toast('Draft saved — nothing is sent until you approve it.', 'success');
  } catch (e) {
    NS_STATE.busy = false;
    toast('Not saved: ' + ((e && e.message) || e), 'error');
  }
}
