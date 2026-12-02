/* CoreSwift ADMIN console module: comm-log
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

// Communications Log (TAB_LOADERS['comm-log']). GET /api/comms/messages answers
// {"messages":[...],"total":N,"page":..,"per_page":..} for the caller's OWN workspace
// (src/communications/handlers.rs::list_messages binds `WHERE tenant_id = claims.aid`), so this screen
// shows exactly what the store holds and nothing else. `total` — not the visible page — decides the
// empty state, and a failed request says so instead of rendering as "nothing sent", which is how a
// log screen stops being able to lie in either direction.
async function loadCommLogTab(){
  const el=document.getElementById('commLogContent');
  if(!el) return;
  try {
    const r=await API.get('/comms/messages?per_page=100');
    const arr=(r&&Array.isArray(r.messages))?r.messages:[];
    const total=(r&&typeof r.total==='number')?r.total:arr.length;
    if(!total){
      el.innerHTML='<div class="empty-state"><div class="empty-icon">\uD83D\uDCDC</div><h3>No messages yet</h3><p>This account has not sent anything. The log fills the moment the first message is stored.</p></div>';
      return;
    }
    const rows=arr.map(m=>{
      const d=m.created_at?escapeHtml(new Date(m.created_at).toLocaleString()):'';
      const ch=escapeHtml(String(m.channel||'email'));
      const to=escapeHtml(String(m.to_address||m.recipient||''));
      const sub=escapeHtml(String(m.subject||'(no subject)'));
      const st=String(m.status||'');
      const err=m.error_message?('<div class="config-desc">'+escapeHtml(String(m.error_message))+'</div>'):'';
      const badge=(st==='failed')?'<span class="badge badge-error">failed</span>'
        :(st==='sent')?'<span class="badge badge-success">sent</span>'
        :'<span class="badge badge-muted">'+escapeHtml(st||'unknown')+'</span>';
      // GET /api/comms/messages/:id — one message in full. The log could list a subject and a
      // failure reason and never show the body that was actually sent.
      const mid=escapeHtmlAttr(String(m.id||''));
      const open=mid?('<button type="button" class="btn btn-ghost btn-xs" data-commlog-open="'+mid+'">Open</button>'):'';
      return '<tr><td>'+d+'</td><td>'+ch+'</td><td>'+to+'</td><td>'+sub+err+'</td><td>'+badge+'</td><td style="text-align:right">'+open+'</td></tr>';
    });
    el.innerHTML='<p style="color:var(--text-secondary);margin:0 0 8px">Showing '+arr.length+' of '+total+' recorded message'+(total===1?'':'s')+'</p>'+
      '<div class="table-wrap"><table><thead><tr><th>Date (UTC)</th><th>Channel</th><th>Recipient</th><th>Subject</th><th>Status</th><th></th></tr></thead><tbody>'+rows.join('')+'</tbody></table></div>';
  } catch(e){
    el.innerHTML='<p style="color:var(--error)">Could not load the communications log: '+escapeHtml(String((e&&e.message)||e))+'</p>';
  }
}
// One message, in full. GET /api/comms/messages/:id is scoped to the caller's own workspace by the
// handler, so opening a row cannot reach another tenant's mail.
async function commLogOpen(id){
  if(!id){ toast('That message has no id','error'); return; }
  let m=null;
  try{ m=await API.get('/comms/messages/'+encodeURIComponent(id)); }
  catch(e){ toast('Could not open the message: '+((e&&e.message)||e),'error'); return; }
  const row=(m&&m.message)?m.message:m;
  if(!row){ toast('That message is gone','error'); return; }
  const line=function(k,v){ return '<div class="form-group"><label>'+k+'</label><div>'+(v===null||v===undefined||v===''?'\u2014':escapeHtml(String(v)))+'</div></div>'; };
  showModal(escapeHtml(String(row.subject||'(no subject)')),
    line('To', row.to_address||row.recipient)+line('From', row.from_address)+line('Channel', row.channel)+
    line('Status', row.status)+line('When', row.created_at?new Date(row.created_at).toLocaleString():'')+
    (row.error_message?line('Error', row.error_message):'')+
    '<div class="form-group"><label>Body</label><pre style="white-space:pre-wrap;max-height:340px;overflow:auto;margin:0">'+escapeHtml(String(row.body||''))+'</pre></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
}
document.addEventListener('click',function(ev){
  const t=ev.target&&ev.target.closest?ev.target.closest('[data-commlog-open]'):null;
  if(!t) return;
  ev.preventDefault();
  commLogOpen(t.getAttribute('data-commlog-open'));
});
TAB_RENDERERS['comm-log'] = () => {
    return pageHeader('Communications Log', 'Every message this account has sent, newest first',
      '<button class="btn btn-secondary btn-sm" onclick="loadCommLogTab()">\uD83D\uDD04 Reload</button>') +
    card('Sent Messages', '<div id="commLogContent"><div class="loading-wrap"><div class="spinner"></div> Loading the communications log...</div></div>');
  };

TAB_LOADERS['comm-log'] = async () => { await loadCommLogTab(); };
