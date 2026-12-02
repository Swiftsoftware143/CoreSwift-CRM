/* CoreSwift ADMIN console module: calendar
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddEventModal(){ STATE.editingEventId = null; showModal('New Event', '<div class="form-group"><label>Title</label><input type="text" id="newEventTitle"></div><div class="form-group"><label>Description</label><textarea id="newEventDesc" rows="3"></textarea></div><div class="form-group"><label>Date</label><input type="date" id="newEventDate"></div><div class="form-group"><label>Start time</label><input type="time" id="newEventStart"></div><div class="form-group"><label>End time</label><input type="time" id="newEventEnd"></div><div class="form-group"><label>Location</label><input type="text" id="newEventLocation"></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newEventCreate" onclick="submitNewEvent()">Create</button>'); }
// PATCH /api/events/{id} — open the same form filled with the row the list already holds, so the
// operator can correct a date, a time or a typo they made. Before this control existed the console
// could CREATE an event but never fix or remove one; the row's only editor was a phone's CalDAV app.
function editEvent(id){
  const ev = (STATE.calendarEvents || []).find(e => String(e.id) === String(id));
  if(!ev){ toast('That event is no longer in the list — reloading','error'); if(TAB_LOADERS['calendar']) TAB_LOADERS['calendar'](); return; }
  showAddEventModal();
  STATE.editingEventId = id;
  const set = (elId, v) => { const el = document.getElementById(elId); if(el) el.value = v || ''; };
  set('newEventTitle', ev.title || '');
  set('newEventDesc', ev.description || '');
  set('newEventDate', ev.event_date || '');
  set('newEventStart', (ev.start_time || '').slice(0, 5));
  set('newEventEnd', (ev.end_time || '').slice(0, 5));
  set('newEventLocation', ev.location || '');
  const btn = document.getElementById('newEventCreate');
  if(btn) btn.textContent = 'Save changes';
}
// DELETE /api/events/{id} — removes the row for the whole workspace (tenant-scoped server-side).
async function deleteEvent(id){
  const ev = (STATE.calendarEvents || []).find(e => String(e.id) === String(id));
  const name = (ev && ev.title) ? ev.title : 'this event';
  if(!confirm('Delete "' + name + '"? It disappears from the workspace calendar for everyone.')) return;
  try {
    await API.del('/events/' + id);
    toast('Event deleted','success');
    if (TAB_LOADERS['calendar']) TAB_LOADERS['calendar']();
  } catch(e){
    toast('Could not delete event: ' + ((e && e.message) || e), 'error');
  }
}
// Wired to the real backend (POST /api/events -> src/events/handlers.rs::create_event). This control
// used to close the modal and toast "Event created" with NO request, so the operator was told an
// event existed while the calendar table held nothing. Body: {title (required), description,
// event_date (YYYY-MM-DD), start_time/end_time (HH:MM), location}. `title` is NOT NULL on the
// calendar table, and start must not be after end. The tab refreshes from TAB_LOADERS['calendar'].
async function submitNewEvent(){
  const title=((document.getElementById('newEventTitle')||{}).value||'').trim();
  const description=((document.getElementById('newEventDesc')||{}).value||'').trim();
  const event_date=((document.getElementById('newEventDate')||{}).value||'').trim();
  const start_time=((document.getElementById('newEventStart')||{}).value||'').trim();
  const end_time=((document.getElementById('newEventEnd')||{}).value||'').trim();
  const location=((document.getElementById('newEventLocation')||{}).value||'').trim();
  if(!title){ toast('Event title is required','error'); return; }
  if(start_time && end_time && end_time < start_time){ toast('End time is before start time','error'); return; }
  const btn=document.getElementById('newEventCreate');
  const editing = STATE.editingEventId || null;
  if(btn){ btn.disabled=true; btn.textContent = editing ? 'Saving...' : 'Creating...'; }
  try {
    // A PATCH sends the empty strings the operator cleared (they mean "clear this field"); a POST
    // sends null so an untouched field is stored NULL rather than ''.
    const payload = editing
      ? { title: title, description: description, event_date: event_date || null, start_time: start_time || null, end_time: end_time || null, location: location }
      : { title: title, description: description || null, event_date: event_date || null, start_time: start_time || null, end_time: end_time || null, location: location || null };
    if (editing) { await API.patch('/events/' + editing, payload); } else { await API.post('/events', payload); }
    STATE.editingEventId = null;
    closeModal();
    toast(editing ? 'Event updated' : 'Event created','success');
    if (TAB_LOADERS['calendar']) TAB_LOADERS['calendar']();
  } catch(e){
    toast('Could not ' + (editing ? 'update' : 'create') + ' event: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent = editing ? 'Save changes' : 'Create'; }
  }
}
TAB_RENDERERS['calendar'] = () => {
    return pageHeader('Calendar', 'Schedule and manage events',
      '<button class="btn btn-primary btn-sm" onclick="showAddEventModal()">+ New Event</button>') +
    '<div id="calendarContent"><div class="loading-wrap"><div class="spinner"></div> Loading events...</div></div>';
  };

TAB_LOADERS['calendar'] = async () => {
    const calendarContentEl = document.getElementById('calendarContent');
    if (!calendarContentEl) return;
    try {
      // GET /api/calendar/events was never registered (404) — the calendar panel errors out.
      // The event store is /api/events (src/events/mod.rs), which answers {events, page, total}.
      // `?calendar=1` asks for CALENDAR rows only: the unfiltered list includes the webhook /
      // activity stream (`source='private_email'` and friends), so this tab used to paint events
      // that were never on anyone's calendar. Calendar rows also carry the `ical_uid` migration 247
      // stamps, which is what an Apple Calendar / Thunderbird sync reads (kanban t_06fe2335).
      const eRes = await API.get('/events?calendar=1&per_page=100');
      const events = Array.isArray(eRes) ? eRes : (eRes.events || []);
      let rows = [];
      if (Array.isArray(events)) {
        // The API now carries the calendar columns (title/event_date/start_time/location/
        // event_type) because src/events/models.rs::Event maps them; the names the tab used to
        // read (date/start_date/time/type) never existed in the payload, so every cell rendered
        // as a dash for every row.
        STATE.calendarEvents = events;
        rows = events.slice(0, 50).map(e => [
          escapeHtml(e.title || e.name || '—'),
          escapeHtml(e.event_date || e.date || e.start_date || '—'),
          e.start_time || e.end_time
            ? escapeHtml((e.start_time || '').slice(0, 5) + (e.end_time ? '–' + e.end_time.slice(0, 5) : ''))
            : 'All day',
          `<span class="badge badge-muted">${escapeHtml(e.event_type || e.type || 'meeting')}</span>`,
          escapeHtml(e.location || '—'),
          `<button class="btn btn-secondary btn-sm" data-ops="calendar-edit" onclick="editEvent('${escapeHtml(e.id)}')">Edit</button> ` +
          `<button class="btn btn-ghost btn-sm" data-ops="calendar-delete" onclick="deleteEvent('${escapeHtml(e.id)}')">Delete</button>`
        ]);
      }
      calendarContentEl.innerHTML = dataTable(
        ['Event','Date','Time','Type','Location','Actions'], rows,
        'No events scheduled. Add your first calendar event.'
      );
    } catch(e) {
      calendarContentEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Calendar endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
