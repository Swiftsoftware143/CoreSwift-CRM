/* CoreSwift ADMIN console module: notifications
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

// Notifications (TAB_LOADERS['notifications']). GET /api/notifications answers
// {"notifications":[{"id","message","read","created_at"}],"total":N,...} scoped to BOTH the caller's
// workspace and the caller's own user id (src/notifications/handlers.rs::list), and
// GET /api/notifications/unread-count answers {"unread_count":N}. Both routes existed with no caller
// in this console; the tenant console has driven them for a while. `read === false` is the unread
// signal the API serialises, and every write here is one of the app's own two routes — no optimistic
// state, the list is re-read after each mark.
async function loadNotifFeedTab(){
  const el=document.getElementById('notifFeed');
  if(!el) return;
  try {
    const d=await API.get('/notifications?per_page=50');
    const items=(d&&Array.isArray(d.notifications))?d.notifications:[];
    let count='';
    try {
      const c=await API.get('/notifications/unread-count');
      const n=(c&&typeof c.unread_count==='number')?c.unread_count:0;
      count='<p style="color:var(--text-secondary);margin:0 0 8px">'+(n?(n+' unread · '):'Nothing unread · ')+items.length+' shown</p>';
    } catch(_) {}
    if(!items.length){
      el.innerHTML=count+'<div class="empty-state"><div class="empty-icon">\uD83D\uDD14</div><h3>No notifications</h3><p>Nothing has been recorded for this account yet. This is the real feed — it fills when the app notifies you.</p></div>';
      return;
    }
    const rows=items.map(n=>{
      const unread=(n.read===false);
      const msg=escapeHtml(String(n.message||'(notification)'));
      const when=n.created_at?escapeHtml(new Date(n.created_at).toLocaleString()):'';
      return '<div class="config-item"'+(unread?' style="cursor:pointer" onclick="markNotifRead(\''+n.id+'\')"':'')+'>'+
        '<div class="config-info"><div class="config-label">'+msg+(unread?' <span class="badge badge-primary">new</span>':'')+'</div>'+
        (when?'<div class="config-desc">'+when+'</div>':'')+'</div>'+
        (unread?'<span class="config-desc">Mark read</span>':'<span class="badge badge-muted">read</span>')+
      '</div>';
    });
    el.innerHTML=count+'<div class="config-list">'+rows.join('')+'</div>';
  } catch(e){
    el.innerHTML='<p style="color:var(--error)">Could not load notifications: '+escapeHtml(String((e&&e.message)||e))+'</p>';
  }
}
async function markNotifRead(id){
  try { await API.post('/notifications/'+id+'/read'); }
  catch(e){ toast(String((e&&e.message)||e),'error'); return; }
  await loadNotifFeedTab();
}
async function markAllNotifRead(){
  try {
    const r=await API.post('/notifications/read-all');
    toast((r&&r.message)||'All marked as read','success');
  } catch(e){ toast(String((e&&e.message)||e),'error'); return; }
  await loadNotifFeedTab();
}
TAB_RENDERERS['notifications'] = () => {
    return pageHeader('Notifications', 'Everything this account has been told, newest first',
      '<button class="btn btn-secondary btn-sm" onclick="loadNotifFeedTab()">\uD83D\uDD04 Reload</button> ' +
      '<button class="btn btn-primary btn-sm" onclick="markAllNotifRead()">Mark all read</button>') +
    card('Inbox', '<div id="notifFeed"><div class="loading-wrap"><div class="spinner"></div> Loading notifications...</div></div>');
  };

TAB_LOADERS['notifications'] = async () => { await loadNotifFeedTab(); };
