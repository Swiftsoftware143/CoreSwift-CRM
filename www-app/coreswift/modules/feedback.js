/* CoreSwift console module: feedback
 *
 * The backend has shipped since kanban B209 (t_2b4e36f9): POST /api/feedback records kind, screen
 * and message with the ACCOUNT + PERSON taken from the session (src/feedback.rs), and GET is
 * platform-operator only so the team can read the queue.
 *
 * Measured 2026-12-04, a walk of all 56 tenant screens: the `feedback` tab had NO renderer (it
 * answered "This feature is under development"), it had NO sidebar entry in any menu, and the only
 * working door was a floating "💬 Feedback" button that inbox-mail.js injects into every page. So
 * the screen a customer would look for was a placeholder, and the feature table held 0 rows.
 *
 * This module is the navigable door: a Settings screen with the kind, the screen they were on
 * (prefilled) and the message, posting to the same route. It also registers its own sidebar entry
 * so the feature ships as one unit — the nav list is read when the sidebar paints, which happens
 * after this script loads.
 */

const FB_KINDS = [
  { v: 'idea', label: 'Idea — something you would like us to build' },
  { v: 'bug', label: 'Bug — something is broken' },
  { v: 'complaint', label: 'Complaint — you are not happy with how this works' }
];

// The screen's own sidebar entry (Settings group). Registered from this module so the feature
// ships as one unit: the nav list is read when the sidebar paints, which happens after this
// script loads. Without it the screen is reachable only by typing its tab into the URL.
if (typeof SETTINGS_MENU !== 'undefined' && !SETTINGS_MENU.some(function (it) { return it.id === 'feedback'; })) {
  SETTINGS_MENU.push({ id: 'feedback', icon: '💬', label: 'Send feedback' });
}

TAB_RENDERERS['feedback'] = () => {
  // The screen the caller is looking at when they press Send. getTabLabel falls back to a
  // capitalised id, so this is always a readable word even for a tab with no menu label.
  const here = (typeof getTabLabel === 'function' && STATE && STATE.activeTab) ? getTabLabel(STATE.activeTab) : '';
  return pageHeader('Send feedback',
      'An idea, a bug or a complaint — it reaches our team with the screen you were on, so we look at the right thing.') +
    '<div class="card" style="max-width:760px"><div class="card-body">' +
      '<div class="form-group"><label for="fbKind">What kind of message is this?</label>' +
        '<select id="fbKind">' +
          FB_KINDS.map(k => '<option value="' + k.v + '">' + escapeHtml(k.label) + '</option>').join('') +
        '</select></div>' +
      '<div class="form-group"><label for="fbScreen">Which screen is it about?</label>' +
        '<input id="fbScreen" type="text" maxlength="120" value="' + escapeHtml(here === 'Feedback' ? '' : here) +
        '" placeholder="e.g. Contacts"></div>' +
      '<div class="form-group"><label for="fbMessage">Your message</label>' +
        '<textarea id="fbMessage" rows="7" maxlength="4000" ' +
        'placeholder="Tell us what happened, or what you would like to see."></textarea></div>' +
      '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 14px">' +
        'Your name and account travel with this message — there is no address to type and no ticket number to keep.' +
      '</p>' +
      '<button class="btn btn-primary" type="button" onclick="submitFeedback()">Send to the team</button>' +
      '<span id="fbResult" style="margin-left:12px;font-size:13px" role="status" aria-live="polite"></span>' +
    '</div></div>';
};

async function submitFeedback() {
  const kindEl = document.getElementById('fbKind');
  const screenEl = document.getElementById('fbScreen');
  const msgEl = document.getElementById('fbMessage');
  const out = document.getElementById('fbResult');
  const btn = document.querySelector('#tabPanels button.btn-primary');
  const message = (msgEl && msgEl.value ? msgEl.value : '').trim();
  if (!message) {
    if (out) { out.textContent = 'Write your message first.'; out.style.color = 'var(--error)'; }
    return;
  }
  if (btn) { btn.disabled = true; btn.textContent = 'Sending…'; }
  try {
    await API.post('/feedback', {
      kind: (kindEl && kindEl.value) || 'idea',
      screen: ((screenEl && screenEl.value) || '').trim() || 'Feedback',
      message: message
    });
    if (msgEl) msgEl.value = '';
    if (out) { out.textContent = 'Sent — thank you. It is with our team.'; out.style.color = 'var(--success)'; }
    toast('Feedback sent', 'success');
  } catch (e) {
    if (out) {
      out.textContent = 'Could not send: ' + ((e && e.message) ? e.message : 'please try again.');
      out.style.color = 'var(--error)';
    }
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Send to the team'; }
  }
}
window.submitFeedback = submitFeedback;
