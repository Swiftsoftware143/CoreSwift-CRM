/* CoreSwift console module: training
 * The CUSTOMER half of the training library (kanban t_98a8cc86). The API has shipped the three
 * routes since t_e0d1f5d5 and no customer screen called any of them, so a paid workspace could only
 * watch the course with curl. This module is the screen:
 *
 *   GET  /api/training/videos              -> the catalogue plus THIS user's progress
 *   GET  /api/training/<id>/link           -> one pre-signed URL, 180 seconds
 *   POST /api/training/<id>/progress       -> the watch position (furthest point kept)
 *
 * A link is minted only when a video is OPENED (never for the list), and when the player fails
 * because the 180 s window ran out mid-playback, one fresh link is minted and playback continues
 * from the same second. A second failure is reported honestly rather than looping.
 */

var TR_STATE = { videos: [], current: null, ticker: null, pendingSeek: 0 };

function trFmt(seconds) {
  var s = Math.max(0, Math.floor(Number(seconds) || 0));
  var h = Math.floor(s / 3600);
  var m = Math.floor((s % 3600) / 60);
  var sec = s % 60;
  var mm = (h ? (m < 10 ? '0' : '') + m : String(m)) + ':' + (sec < 10 ? '0' : '') + sec;
  return h ? h + ':' + mm : mm;
}

function trPct(v) {
  var d = Number(v.duration_seconds) || 0;
  if (v.completed) return 100;
  if (d <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((Number(v.position_seconds) || 0) * 100 / d)));
}

function trainingShell() {
  return pageHeader('Training', 'Your CoreSwift course — press a lesson to watch it, and it remembers where you stopped') +
    '<div id="trContent"><div class="loading-wrap"><div class="spinner"></div> Loading your training…</div></div>';
}

function trEmpty(message) {
  return '<div class="card"><h3>No lessons here yet</h3><p>' + escapeHtml(message) + '</p>' +
    '<p class="muted">The CoreSwift course is added to this account\'s library once the videos are published. Nothing is missing on your side.</p></div>';
}

function trRenderList() {
  var el = document.getElementById('trContent');
  if (!el) return;
  var list = TR_STATE.videos || [];
  if (!list.length) {
    el.innerHTML = trEmpty('This account\'s training library has no videos yet.');
    return;
  }
  var done = list.filter(function (v) { return v.completed; }).length;
  var h = '<div class="card"><div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">' +
    '<div><strong>' + list.length + ' lesson' + (list.length === 1 ? '' : 's') + '</strong>' +
    '<span class="muted"> &middot; ' + done + ' finished</span></div>' +
    '<span class="muted" style="font-size:12px">Links last three minutes and are made only when you press play</span></div>';
  h += '<div style="margin-top:14px">';
  list.forEach(function (v, i) {
    var pct = trPct(v);
    h += '<button type="button" onclick="trOpen(' + i + ')" style="display:flex;width:100%;text-align:left;align-items:center;gap:14px;padding:12px 10px;background:transparent;border:0;border-top:1px solid var(--border,#2d3148);cursor:pointer">' +
      '<span style="font-size:20px;flex:none">' + (v.completed ? '✅' : '▶️') + '</span>' +
      '<span style="flex:1;min-width:0">' +
        '<span style="display:block;font-weight:600;color:var(--text-primary,#e8eaed)">' + escapeHtml(v.title) + '</span>' +
        (v.description ? '<span class="muted" style="display:block;font-size:12px;margin-top:2px">' + escapeHtml(v.description) + '</span>' : '') +
        '<span style="display:block;margin-top:6px;height:5px;border-radius:3px;background:var(--border,#2d3148)">' +
          '<span style="display:block;height:5px;border-radius:3px;width:' + pct + '%;background:var(--accent,#4f46e5)"></span>' +
        '</span>' +
      '</span>' +
      '<span class="muted" style="flex:none;font-size:12px;text-align:right">' +
        (v.duration_seconds ? trFmt(v.duration_seconds) : '—') +
        '<br>' + (v.completed ? 'finished' : (v.position_seconds ? trFmt(v.position_seconds) + ' watched' : 'not started')) +
      '</span></button>';
  });
  h += '</div></div><div id="trPlayer"></div>';
  el.innerHTML = h;
}

async function loadTrainingTab() {
  var el = document.getElementById('trContent');
  if (!el) return;
  trStopTicker();
  try {
    var res = await API.get('/training/videos');
    TR_STATE.videos = (res && res.videos) || [];
    TR_STATE.current = null;
    trRenderList();
  } catch (e) {
    // TWO DIFFERENT FAILURES, TWO DIFFERENT ANSWERS (2026-12-06). This arm used to print "Training
    // is not open on this plan" for EVERY failure and offer "Try again" beside it — so a timeout or
    // a 500 told the customer a falsehood about their plan, and a real plan refusal offered a retry
    // that can never succeed. The entitlement gate now answers 402 like every other plan gate on
    // this app, and API.call marks that shape `planGate`; a genuine failure is everything else.
    if (e && e.planGate) {
      el.innerHTML = '<div class="card"><h3>Training is not open on this plan</h3>' +
        '<p>' + escapeHtml(e.planMessage || e.message) + '</p>' +
        '<button class="btn btn-primary" onclick="openUpgradeModal()">See plans</button></div>';
      return;
    }
    el.innerHTML = '<div class="card"><h3>Could not load the training library</h3>' +
      '<p>' + escapeHtml((e && e.message) || 'The library did not answer.') + '</p>' +
      '<p class="muted" style="font-size:12px">This is not a plan problem — the request failed. ' +
      'Trying again is safe.</p>' +
      '<button class="btn" onclick="loadTrainingTab()">Try again</button></div>';
  }
}

function trNote(text, bad) {
  var box = document.getElementById('trNote');
  if (!box) return;
  box.innerHTML = '<div class="' + (bad ? 'err' : 'done') + '" style="margin-top:10px;font-size:13px">' + escapeHtml(text) + '</div>';
}

async function trOpen(index) {
  var v = TR_STATE.videos[index];
  if (!v) return;
  var host = document.getElementById('trPlayer');
  if (!host) return;
  trStopTicker();
  TR_STATE.current = { id: v.id, index: index, url: '', expiresAt: 0, lastSent: 0, reminted: false };
  TR_STATE.pendingSeek = Number(v.position_seconds) || 0;
  host.innerHTML = '<div class="card" style="margin-top:16px">' +
    '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">' +
      '<h3 style="margin:0">' + escapeHtml(v.title) + '</h3>' +
      '<button class="btn btn-sm" onclick="trClose()">Close</button></div>' +
    '<video id="trVideo" controls playsinline preload="metadata" style="width:100%;max-height:70vh;background:#000;margin-top:10px;border-radius:8px"></video>' +
    '<div id="trNote"></div></div>';
  var player = document.getElementById('trVideo');
  player.addEventListener('error', function () { trOnPlayerError(); });
  player.addEventListener('loadedmetadata', function () {
    if (TR_STATE.pendingSeek > 0 && isFinite(player.duration) && TR_STATE.pendingSeek < player.duration - 3) {
      try { player.currentTime = TR_STATE.pendingSeek; } catch (_) {}
    }
    TR_STATE.pendingSeek = 0;
  });
  player.addEventListener('pause', function () { trSaveProgress(false); });
  player.addEventListener('ended', function () { trSaveProgress(true); });
  await trMint();
}

async function trMint() {
  var cur = TR_STATE.current;
  var player = document.getElementById('trVideo');
  if (!cur || !player) return;
  try {
    var link = await API.get('/training/' + encodeURIComponent(cur.id) + '/link');
    cur.url = link.url;
    cur.expiresAt = Date.parse(link.expires_at) || (Date.now() + 180000);
    player.src = link.url;
    player.load();
    var p = player.play();
    if (p && p.catch) p.catch(function () { /* autoplay may be refused; the controls are there */ });
    trStartTicker();
  } catch (e) {
    trNote(e.message || 'A play link could not be made.', true);
  }
}

async function trOnPlayerError() {
  var cur = TR_STATE.current;
  var player = document.getElementById('trVideo');
  if (!cur || !player) return;
  if (cur.reminted) {
    trNote('This lesson could not be loaded. Press Close and open it again.', true);
    return;
  }
  // The signed link lives 180 seconds. A stream that needs a new byte range after that is refused
  // by the bucket, which the player reports as an error. ONE fresh link, same position, and the
  // lesson carries on; a second failure is reported instead of looping.
  cur.reminted = true;
  TR_STATE.pendingSeek = player.currentTime || TR_STATE.pendingSeek || 0;
  trNote('The play link expired — making a fresh one.');
  await trMint();
}

function trStartTicker() {
  trStopTicker();
  TR_STATE.ticker = setInterval(function () { trSaveProgress(false); }, 15000);
}

function trStopTicker() {
  if (TR_STATE.ticker) { clearInterval(TR_STATE.ticker); TR_STATE.ticker = null; }
}

async function trSaveProgress(finished) {
  var cur = TR_STATE.current;
  var player = document.getElementById('trVideo');
  if (!cur || !player) return;
  var pos = Math.floor(Number(player.currentTime) || 0);
  var duration = Number(player.duration) || 0;
  var complete = !!finished || (duration > 0 && pos / duration >= 0.9);
  if (!complete && pos <= cur.lastSent) return;
  if (pos === 0 && !complete) return;
  cur.lastSent = pos;
  try {
    await API.post('/training/' + encodeURIComponent(cur.id) + '/progress', {
      position_seconds: pos,
      completed: complete
    });
    var v = TR_STATE.videos[cur.index];
    if (v) {
      v.position_seconds = Math.max(Number(v.position_seconds) || 0, pos);
      if (complete) v.completed = true;
      var row = document.getElementById('trContent');
      if (row && !document.getElementById('trVideo')) trRenderList();
    }
  } catch (_) { /* a progress write is best effort; the next tick retries */ }
}

function trClose() {
  trSaveProgress(false);
  trStopTicker();
  TR_STATE.current = null;
  var host = document.getElementById('trPlayer');
  if (host) host.innerHTML = '';
  trRenderList();
}

TAB_RENDERERS['training'] = trainingShell;
TAB_LOADERS['training'] = loadTrainingTab;
