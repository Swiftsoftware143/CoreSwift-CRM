// ── IN-APP SUPPORT CHAT (2026-12-25, David via Muse) ──────────────────────────────────────────
// The CoreSwift support chat/ticket belongs INSIDE the logged-in app, NewOaks stays on the public
// marketing sites only, and no page carries both widgets.
//
// A signed-in person already had the Support Tickets screen (the workspace's own desk). What they
// could not do was reach OUR desk — the desk the public help centre offers — without leaving the
// app. This embeds the SAME support widget the help centre uses (/s/<tenant>/widget.js), addressed
// to this deployment's own workspace: the tenant id is read from the public help-centre index
// (admin_settings.helpdesk_default_workspace, the very value the help centre embeds), so no id is
// hardcoded here and a different deployment resolves its own desk.
//
// Loaded by showApp() only while a session is live; removed by logout() so the bubble never sits on
// the sign-in screen. One widget per page: the console loads no NewOaks embed, and the script tag
// id makes a second load a no-op.

function csSupportChatStyle() {
  // The console already keeps the per-screen guide "?" in the bottom-right corner
  // (inline-guide-widget.js, 48px at bottom 24 / right 24). One corner, no overlap: the support
  // bubble sits directly ABOVE that button, never on top of it.
  if (document.getElementById('coreswift-support-chat-style')) return;
  var st = document.createElement('style');
  st.id = 'coreswift-support-chat-style';
  st.textContent = '.csb-fab{bottom:84px !important}';
  document.head.appendChild(st);
}

function csSupportChatLoad() {
  if (!STATE.token) return;
  if (document.getElementById('coreswift-support-chat')) return;
  function inject(tid) {
    if (!STATE.token || !tid || document.getElementById('coreswift-support-chat')) return;
    csSupportChatStyle();
    var s = document.createElement('script');
    s.id = 'coreswift-support-chat';
    s.src = '/s/' + encodeURIComponent(tid) + '/widget.js';
    s.async = true;
    document.body.appendChild(s);
  }
  if (csSupportChatLoad.tid) { inject(csSupportChatLoad.tid); return; }
  fetch('/api/public/helpdesk/kb/index')
    .then(function (r) { return r.ok ? r.json() : null; })
    .then(function (d) {
      var tid = d && d.tenant_id ? String(d.tenant_id) : '';
      if (!tid) return;
      csSupportChatLoad.tid = tid;
      inject(tid);
    })
    .catch(function () { /* the console works without the bubble */ });
}

function csSupportChatUnload() {
  var s = document.getElementById('coreswift-support-chat');
  if (s) s.remove();
  var st = document.getElementById('coreswift-support-chat-style');
  if (st) st.remove();
  var leftovers = document.querySelectorAll('.csb-fab, #crm-support-root');
  for (var i = 0; i < leftovers.length; i++) leftovers[i].remove();
}
