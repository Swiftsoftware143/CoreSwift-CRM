/* CoreSwift ADMIN console module: messages
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showComposeModal(){ showModal('Compose Message', '<div class="form-group"><label>To (contact)</label><select id="composeContact"><option value="">Select a contact&#8230;</option></select></div><div class="form-group"><label>Subject</label><input type="text" id="composeSubject"></div><div class="form-group"><label>Message</label><textarea rows="5" id="composeBody"></textarea></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="composeSend" onclick="submitCompose()">Send</button>'); loadComposeContacts(); }
// Populate the recipient select from the tenant's own contacts (GET /api/contacts -> {contacts:[...]}).
async function loadComposeContacts(){
  const sel=document.getElementById('composeContact');
  if(!sel) return;
  try {
    const contacts=famList(await API.get('/contacts'), 'contacts');
    if (Array.isArray(contacts)) contacts.slice(0,200).forEach(c=>{
      const o=document.createElement('option');
      o.value=c.id||'';
      o.textContent=(c.name||c.full_name||c.email||'contact')+(c.email?' <'+c.email+'>':'');
      sel.appendChild(o);
    });
  } catch(e){ /* leave the placeholder option; the send path still records the message */ }
}
// Wired to the real backend (POST /api/messages -> src/messages/handlers.rs::create). This control used
// to close the modal and toast "Message sent" with NO request, so the operator was told a message went
// out while cs_messages held nothing. The route records an OUTBOUND message in the unified inbox with
// channel 'manual' / status 'new' — it does not deliver anything — so the toast now says "saved to the
// inbox" instead of "sent". Body: {contact_id (optional), sender_name (required, the logged-in user),
// sender_email, subject, body (required)}; POST answers 201 with {message:{...}}. The list refreshes
// from TAB_LOADERS['messages'].
async function submitCompose(){
  const contact_id=((document.getElementById('composeContact')||{}).value||'');
  const subject=((document.getElementById('composeSubject')||{}).value||'').trim();
  const body=((document.getElementById('composeBody')||{}).value||'').trim();
  const user=(typeof STATE!=='undefined'&&STATE&&STATE.user)?STATE.user:null;
  const sender_name=(user&&(user.name||user.email))||'operator';
  const sender_email=(user&&user.email)||null;
  if(!body){ toast('A message body is required','error'); return; }
  const btn=document.getElementById('composeSend');
  if(btn){ btn.disabled=true; btn.textContent='Sending...'; }
  try {
    await API.post('/messages', { contact_id: contact_id||null, sender_name: sender_name, sender_email: sender_email, subject: subject||null, body: body });
    closeModal();
    toast('Message saved to the inbox','success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['messages']) TAB_LOADERS['messages']();
  } catch(e){
    toast('Could not save message: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Send'; }
  }
}
// Live inbox list. GET /api/messages answers {"messages":[...],"page":..,"per_page":..,"total":..}
// (src/messages/handlers.rs::list).
async function loadMessagesTab(){
  const el=document.getElementById('messagesList');
  if(!el) return;
  try {
    const r=await API.get('/messages');
    const arr=(r&&Array.isArray(r.messages))?r.messages:[];
    let rows=arr.map(m=>{
      const sub=escapeHtml(String(m.subject||'(no subject)'));
      const st=escapeHtml(String(m.status||''));
      const d=m.created_at?escapeHtml(new Date(m.created_at).toLocaleString()):'';
      return '<div class="config-item"><div class="config-info"><div class="config-label">'+sub+'</div><div class="config-desc">'+(d||'')+(st?' \u00b7 '+st:'')+'</div></div></div>';
    });
    el.innerHTML=rows.length?('<div class="config-list">'+rows.join('')+'</div>'):'<p style="color:var(--text-secondary)">No messages yet. Use &ldquo;Compose&rdquo;.</p>';
  } catch(e){
    el.innerHTML='<p style="color:var(--text-secondary)">Messages unavailable: '+escapeHtml(planGateText(e))+'</p>';
  }
}
TAB_RENDERERS['messages'] = () => {
    return pageHeader('Messages', 'Send and manage communications',
      '<button class="btn btn-primary btn-sm" onclick="showComposeModal()">✏️ Compose</button>') +
    '<div id="messagesContent">' +
      card('Recent Messages', '<div id="messagesList"><div class="loading-wrap"><div class="spinner"></div> Loading messages...</div></div>',
        '<button class="btn btn-secondary btn-sm" onclick="switchTab(&#39;integrations&#39;)">🔌 Integration Center</button>') +
    '</div>';
  };

TAB_LOADERS['messages'] = async () => { await loadMessagesTab(); };
