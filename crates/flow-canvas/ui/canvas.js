/*
 * flow-canvas screen: block-map automation editor for CoreSwift.
 * Plain JavaScript, no framework, no build step.
 *
 * Standalone page: served by the crate's ui router (auto-mounts on #flow-canvas-app).
 * Inside an existing page:
 *   <link rel="stylesheet" href=".../canvas.css"><script src=".../canvas.js"></script>
 *   FlowCanvas.mount(document.getElementById('x'), { apiBase: '/api/automations', headers: () => ({ 'X-CSRF-Token': token }) });
 */
(function () {
  'use strict';

  // ---------- small helpers ----------
  function h(tag, attrs) {
    var el = document.createElement(tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        var v = attrs[k];
        if (v == null || v === false) return;
        if (k === 'class') el.className = v;
        else if (k.slice(0, 2) === 'on') el.addEventListener(k.slice(2), v);
        else if (k === 'value') el.value = v;
        else if (k === 'checked') el.checked = !!v;
        else if (k === 'text') el.textContent = v;
        else el.setAttribute(k, v === true ? '' : String(v));
      });
    }
    for (var i = 2; i < arguments.length; i++) add(el, arguments[i]);
    return el;
  }
  function add(el, kid) {
    if (kid == null || kid === false) return;
    if (Array.isArray(kid)) { kid.forEach(function (k) { add(el, k); }); return; }
    el.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  /** Like replaceChildren/append, but skips null/false and flattens arrays. */
  function put(el) { el.replaceChildren(); for (var i = 1; i < arguments.length; i++) add(el, arguments[i]); }
  function addAll(el) { for (var i = 1; i < arguments.length; i++) add(el, arguments[i]); }
  var SVGNS = 'http://www.w3.org/2000/svg';
  function svg(tag, attrs) {
    var el = document.createElementNS(SVGNS, tag);
    Object.keys(attrs || {}).forEach(function (k) { el.setAttribute(k, attrs[k]); });
    return el;
  }
  function slug(s) {
    var out = String(s || '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '');
    return out || 'branch';
  }
  function clone(o) { return JSON.parse(JSON.stringify(o)); }
  function clamp(v, a, b) { return Math.max(a, Math.min(b, v)); }
  function fmtDate(s) { if (!s) return ''; var d = new Date(s); return isNaN(d) ? s : d.toLocaleString(); }

  var TYPE_LABELS = {
    lead_capture: 'New leads', nurture: 'Welcome and nurture', reminder: 'Reminder', follow_up: 'Follow-up',
    after_sale: 'After the sale', re_engagement: 'Win back', alert: 'Team alert', celebration: 'Birthdays and dates', custom: 'Custom'
  };
  var DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  var QKIND_LOOKUP = {
    calendar: 'calendars', incentive_campaign: 'incentive_campaigns', tag: 'tags', form: 'forms', agent: 'agents',
    pipeline: 'pipelines', stage: 'stages', link: 'links', date_field: 'date_fields', group: 'groups'
  };
  var STATUS_WORDS = { active: 'Running', waiting: 'Waiting', completed: 'Finished', exited: 'Left', failed: 'Stopped' };

  // ---------- API ----------
  function Api(base, headers) { this.base = String(base || '').replace(/\/$/, ''); this.headers = headers || {}; }
  Api.prototype.req = function (method, path, body) {
    var hdrs = Object.assign({ Accept: 'application/json' }, typeof this.headers === 'function' ? this.headers() : this.headers);
    if (body !== undefined) hdrs['Content-Type'] = 'application/json';
    return fetch(this.base + path, { method: method, headers: hdrs, credentials: 'same-origin', body: body === undefined ? undefined : JSON.stringify(body) })
      .then(function (res) {
        return res.text().then(function (t) {
          var data = null;
          try { data = t ? JSON.parse(t) : null; } catch (_) { data = null; }
          if (!res.ok) {
            // CoreSwift answers {"error": true, "message": "<sentence>"} — a BOOLEAN error flag
            // with the human sentence in `message`. Reading only `error` threw the literal
            // "true" at the customer (measured live 2026-12-31). Read the sentence first.
            var text = data && (typeof data.error === 'string' ? data.error : (typeof data.message === 'string' ? data.message : ''));
            var err = new Error(text || ('Request failed (' + res.status + ')'));
            err.status = res.status; err.data = data; throw err;
          }
          return data;
        });
      });
  };
  Api.prototype.get = function (p) { return this.req('GET', p); };
  Api.prototype.post = function (p, b) { return this.req('POST', p, b === undefined ? {} : b); };
  Api.prototype.put = function (p, b) { return this.req('PUT', p, b); };
  Api.prototype.del = function (p) { return this.req('DELETE', p); };

  // ---------- App ----------
  function App(root, opts) {
    this.root = root;
    this.opts = opts || {};
    root.classList.add('fc-app');
    this.api = new Api(this.opts.apiBase || root.getAttribute('data-api') || '/api/automations', this.opts.headers);
    this.lookups = {};
    this.lookupPending = {};
    this.phone = window.matchMedia('(max-width: 760px)');
    this.onKey = this.onKey.bind(this);
  }

  App.prototype.start = function () {
    var self = this;
    return this.api.get('/node-types').then(function (cat) {
      self.catalog = cat;
      self.types = {};
      cat.types.forEach(function (t) { self.types[t.type] = t; });
      window.addEventListener('hashchange', function () { self.route(); });
      self.route();
    }).catch(function (e) {
      put(self.root, h('div', { class: 'fc-page' }, h('h2', null, "Automations couldn't load"), h('p', null, e.message)));
    });
  };

  App.prototype.route = function () {
    var m = /^#flow\/([0-9a-fA-F-]{36})/.exec(location.hash);
    if (m) this.openFlow(m[1]); else this.showList();
  };
  App.prototype.go = function (hash) { if (location.hash === hash) this.route(); else location.hash = hash; };

  App.prototype.toast = function (msg, ms) {
    var t = h('div', { class: 'fc-toast', role: 'status' }, msg);
    this.root.append(t);
    setTimeout(function () { t.remove(); }, ms || 3800);
  };

  App.prototype.modal = function (title, body, buttons) {
    var back = h('div', { class: 'fc-modal-back' });
    var close = function () { back.remove(); };
    var foot = h('div', { class: 'fc-modal-foot' });
    (buttons || []).forEach(function (b) { add(foot, b); });
    var box = h('div', { class: 'fc-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
      h('div', { class: 'fc-modal-head' }, h('h3', null, title), h('button', { class: 'fc-ghost', 'aria-label': 'Close', onclick: close }, '✕')),
      h('div', { class: 'fc-modal-body' }, body), buttons && buttons.filter(Boolean).length ? foot : null);
    back.append(box);
    back.addEventListener('pointerdown', function (e) { if (e.target === back) close(); });
    this.root.append(back);
    return { close: close, body: box.querySelector('.fc-modal-body'), foot: foot };
  };

  App.prototype.confirm = function (title, text, okLabel, danger) {
    var self = this;
    return new Promise(function (resolve) {
      var m;
      var ok = h('button', { class: danger ? 'fc-danger' : 'fc-primary', onclick: function () { m.close(); resolve(true); } }, okLabel || 'OK');
      var cancel = h('button', { onclick: function () { m.close(); resolve(false); } }, 'Cancel');
      m = self.modal(title, h('p', null, text), [cancel, ok]);
    });
  };

  // ---------- lookups (dropdown lists from CoreSwift) ----------
  App.prototype.lookup = function (kind, parent) {
    var key = kind + '|' + (parent || '');
    var self = this;
    if (this.lookups[key]) return Promise.resolve(this.lookups[key]);
    if (this.lookupPending[key]) return this.lookupPending[key];
    var p = this.api.get('/lookups/' + encodeURIComponent(kind) + (parent ? '?parent=' + encodeURIComponent(parent) : ''))
      .then(function (r) { self.lookups[key] = r.items || []; return self.lookups[key]; })
      .catch(function () { self.lookups[key] = []; return []; });
    this.lookupPending[key] = p;
    return p;
  };
  App.prototype.lookupName = function (kind, id) {
    if (!id) return '';
    var found = null;
    var self = this;
    Object.keys(this.lookups).forEach(function (k) {
      if (k.split('|')[0] === kind) (self.lookups[k] || []).forEach(function (it) { if (it.id === id) found = it.name; });
    });
    return found || id;
  };
  /** Text box with a dropdown list; the user can pick or type. Stores the id. */
  App.prototype.lookupInput = function (kind, value, onChange, parent) {
    var listId = 'fc-dl-' + Math.random().toString(36).slice(2);
    var dl = h('datalist', { id: listId });
    var input = h('input', { value: value || '', list: listId, placeholder: 'Pick from the list or type', autocomplete: 'off' });
    var hint = h('div', { class: 'fc-help' });
    var self = this;
    var showName = function () { var n = self.lookupName(kind, input.value); hint.textContent = n && n !== input.value ? n : ''; };
    this.lookup(kind, parent).then(function (items) {
      items.forEach(function (it) { dl.append(h('option', { value: it.id, label: it.name }, it.name)); });
      showName();
    });
    input.addEventListener('input', function () { onChange(input.value.trim() || null); showName(); });
    return h('div', null, input, dl, hint);
  };

  // ---------- list of automations ----------
  App.prototype.showList = function () {
    var self = this;
    this.teardownEditor();
    var cards = h('div', { class: 'fc-cards' }, h('div', { class: 'fc-muted' }, 'Loading…'));
    var page = h('div', { class: 'fc-page' },
      h('h2', null, 'Automations'),
      h('p', { class: 'fc-muted' }, 'Draw what happens, step by step. Nothing runs until you publish an automation and turn it on.'),
      h('div', { class: 'fc-toolbar' },
        h('button', { class: 'fc-primary', onclick: function () { self.pickTemplate(); } }, 'Start from a template'),
        h('button', { onclick: function () { self.newBlank(); } }, 'Start blank')),
      cards);
    put(this.root, page);
    this.api.get('/flows').then(function (r) {
      cards.replaceChildren();
      if (!r.flows.length) cards.append(h('div', { class: 'fc-muted' }, 'No automations yet. A template is the quickest start.'));
      r.flows.forEach(function (f) {
        cards.append(h('button', { class: 'fc-card', onclick: function () { self.go('#flow/' + f.id); } },
          h('div', { class: 'fc-card-title' }, f.name),
          h('div', { class: 'fc-card-sub' }, (TYPE_LABELS[f.automation_type] || f.automation_type) + ' · ' + f.blocks + ' blocks' + (f.imported ? ' · moved from the rule list' : '')),
          h('div', { class: 'fc-card-foot' }, self.statusPill(f), h('span', { class: 'fc-muted', style: 'font-size:12px;margin-left:auto' }, 'Edited ' + fmtDate(f.updated_at)))));
      });
    }).catch(function (e) { put(cards, h('div', { class: 'fc-banner' }, e.message)); });
  };

  App.prototype.statusPill = function (f) {
    if (f.status === 'draft' || !f.published_version) return h('span', { class: 'fc-pill fc-draft' }, 'Draft');
    if (f.enabled) return h('span', { class: 'fc-pill fc-on' }, 'On · v' + f.published_version);
    return h('span', { class: 'fc-pill' }, 'Off · v' + f.published_version);
  };

  App.prototype.newBlank = function () {
    var self = this;
    var name = h('input', { placeholder: 'e.g. New lead follow-up' });
    var type = h('select', null, Object.keys(TYPE_LABELS).map(function (k) { return h('option', { value: k }, TYPE_LABELS[k]); }));
    type.value = 'custom';
    var m;
    var create = h('button', { class: 'fc-primary', onclick: function () {
      if (!name.value.trim()) { name.focus(); return; }
      create.disabled = true;
      self.api.post('/flows', { name: name.value.trim(), automation_type: type.value }).then(function (f) { m.close(); self.go('#flow/' + f.id); })
        .catch(function (e) { create.disabled = false; self.toast(e.message); });
    } }, 'Create');
    m = this.modal('New automation', h('div', null,
      h('label', { class: 'fc-field' }, h('span', null, 'Name'), name),
      h('label', { class: 'fc-field' }, h('span', null, 'Type'), type, h('div', { class: 'fc-help' }, 'Used to group your automations.'))),
      [h('button', { onclick: function () { m.close(); } }, 'Cancel'), create]);
    name.focus();
  };

  // ---------- templates ----------
  App.prototype.pickTemplate = function () {
    var self = this;
    var body = h('div', null, h('div', { class: 'fc-muted' }, 'Loading…'));
    var m = this.modal('Start from a template', body);
    this.api.get('/templates').then(function (lib) {
      var tabs = h('div', { class: 'fc-tabs' });
      var cards = h('div', { class: 'fc-cards' });
      var show = function (cat) {
        Array.prototype.forEach.call(tabs.children, function (b) { b.classList.toggle('fc-tab-on', b.dataset.cat === cat); });
        cards.replaceChildren();
        lib.categories.forEach(function (c) {
          if (cat !== 'all' && c.category !== cat) return;
          c.templates.forEach(function (t) {
            cards.append(h('button', { class: 'fc-card', onclick: function () { m.close(); self.setupTemplate(t.key); } },
              h('div', { class: 'fc-card-title' }, t.name), h('div', { class: 'fc-card-sub' }, t.description),
              h('div', { class: 'fc-card-foot' }, h('span', { class: 'fc-pill' }, c.label), h('span', { class: 'fc-muted', style: 'font-size:12px' }, t.blocks + ' blocks'))));
          });
        });
      };
      tabs.append(h('button', { 'data-cat': 'all', onclick: function () { show('all'); } }, 'All'));
      lib.categories.forEach(function (c) { tabs.append(h('button', { 'data-cat': c.category, onclick: function () { show(c.category); } }, c.label)); });
      put(body, tabs, cards);
      show('all');
    }).catch(function (e) { put(body, h('div', { class: 'fc-banner' }, e.message)); });
  };

  App.prototype.questionField = function (q, answers, rerender) {
    var self = this;
    var val = answers[q.key];
    var set = function (v) { answers[q.key] = v; };
    var input;
    if (q.kind === 'yes_no') {
      input = h('select', { onchange: function () { set(input.value === 'yes'); rerender(); } }, h('option', { value: 'no' }, 'No'), h('option', { value: 'yes' }, 'Yes'));
      input.value = val === true || val === 'yes' ? 'yes' : 'no';
    } else if (q.kind === 'choice') {
      input = h('select', { onchange: function () { set(input.value); } }, q.options.map(function (o) { return h('option', { value: o }, o); }));
      if (val) input.value = val;
    } else if (q.kind === 'list') {
      input = h('textarea', { placeholder: 'One per line', oninput: function () { set(input.value.split('\n').map(function (s) { return s.trim(); }).filter(Boolean)); } });
      input.value = Array.isArray(val) ? val.join('\n') : (val || '');
    } else if (q.kind === 'long_text') {
      input = h('textarea', { oninput: function () { set(input.value); } });
      input.value = val || '';
    } else if (QKIND_LOOKUP[q.kind]) {
      input = this.lookupInput(QKIND_LOOKUP[q.kind], val, set, q.kind === 'stage' ? answers.pipeline_id : null);
    } else {
      input = h('input', { type: q.kind === 'url' ? 'url' : 'text', placeholder: q.kind === 'url' ? 'https://' : '', oninput: function () { set(input.value); } });
      input.value = val == null ? '' : val;
    }
    return h('label', { class: 'fc-field', 'data-q': q.key },
      h('span', null, q.label + (q.required ? '' : ' (optional)')), input, q.help ? h('div', { class: 'fc-help' }, q.help) : null);
  };

  App.prototype.setupTemplate = function (key) {
    var self = this;
    this.api.get('/templates/' + encodeURIComponent(key)).then(function (v) {
      var answers = {};
      v.questions.forEach(function (q) { if (q.prefill !== undefined && q.prefill !== null) answers[q.key] = q.prefill; });
      var showSaved = false;
      var copy = [];
      var goal = h('textarea', { placeholder: 'Optional: say in your own words what you want, e.g. "get new patients to book a cleaning in their first week"' });
      var form = h('div');
      var copyBox = h('div');
      var err = h('div');
      var visible = function (q) { return !q.show_if || answers[q.show_if] === true || answers[q.show_if] === 'yes'; };
      var render = function () {
        form.replaceChildren();
        var saved = v.questions.filter(function (q) { return q.saved; });
        if (saved.length && !showSaved) {
          form.append(h('div', { class: 'fc-saved-box' },
            'Using your saved answers: ',
            saved.map(function (q) { var a = answers[q.key]; return q.label.replace(/\?$/, '') + ': ' + (Array.isArray(a) ? a.join(', ') : a); }).join(' · '),
            ' ', h('button', { class: 'fc-ghost', onclick: function () { showSaved = true; render(); } }, 'Change')));
        }
        v.questions.forEach(function (q) {
          if (q.saved && !showSaved) return;
          if (!visible(q)) return;
          form.append(self.questionField(q, answers, render));
        });
      };
      render();
      var aiBtn = v.ai_available ? h('button', { onclick: function () {
        aiBtn.disabled = true; aiBtn.textContent = 'Thinking…';
        self.api.post('/templates/' + encodeURIComponent(key) + '/suggest', { answers: answers, goal: goal.value || null }).then(function (s) {
          Object.keys(s.answers || {}).forEach(function (k) {
            var cur = answers[k];
            if (cur === undefined || cur === null || cur === '' || (Array.isArray(cur) && !cur.length)) answers[k] = s.answers[k];
          });
          copy = (s.copy || []).map(function (c) { return Object.assign({ use: true }, c); });
          copyBox.replaceChildren();
          if (s.note) copyBox.append(h('p', { class: 'fc-muted' }, s.note));
          if (copy.length) {
            copyBox.append(h('h4', null, 'Suggested wording'));
            copy.forEach(function (c) {
              var cb = h('input', { type: 'checkbox', checked: true, onchange: function () { c.use = cb.checked; } });
              copyBox.append(h('div', { class: 'fc-row-box' }, h('label', { class: 'fc-check' }, cb, 'Use this ' + c.field), h('div', { class: 'fc-pre' }, c.text)));
            });
          }
          render();
        }).catch(function (e) { self.toast(e.message); }).then(function () { aiBtn.disabled = false; aiBtn.textContent = 'Fill in with AI'; });
      } }, 'Fill in with AI') : null;
      var m;
      var create = h('button', { class: 'fc-primary', onclick: function () {
        create.disabled = true; err.replaceChildren();
        var clean = {};
        v.questions.forEach(function (q) { if (visible(q) && answers[q.key] !== undefined) clean[q.key] = answers[q.key]; });
        var chosen = copy.filter(function (c) { return c.use; }).map(function (c) { return { node_id: c.node_id, field: c.field, text: c.text }; });
        self.api.post('/templates/' + encodeURIComponent(key) + '/apply', { answers: clean, copy: chosen }).then(function (r) {
          m.close();
          self.toast('Draft created. It stays off until you publish it and turn it on.');
          self.go('#flow/' + r.flow.id);
        }).catch(function (e) { create.disabled = false; put(err, h('div', { class: 'fc-issue fc-error' }, e.message)); });
      } }, 'Create draft');
      m = self.modal(v.template.name, h('div', null,
        h('p', { class: 'fc-muted' }, v.template.description),
        form,
        v.ai_available ? h('label', { class: 'fc-field' }, h('span', null, 'What do you want this to do? (optional)'), goal) : null,
        copyBox, err),
        [h('button', { onclick: function () { m.close(); self.pickTemplate(); } }, 'Back'), aiBtn, create]);
    }).catch(function (e) { self.toast(e.message); });
  };

  // ---------- editor ----------
  App.prototype.teardownEditor = function () {
    document.removeEventListener('keydown', this.onKey);
    if (this.saveTimer) clearTimeout(this.saveTimer);
    this.flow = null;
  };

  App.prototype.openFlow = function (id) {
    var self = this;
    this.teardownEditor();
    put(this.root, h('div', { class: 'fc-page fc-muted' }, 'Loading…'));
    return this.api.get('/flows/' + id).then(function (data) {
      self.flow = data.flow;
      self.graph = data.flow.draft || { nodes: [], edges: [] };
      self.report = data.report || { ok: true, issues: [] };
      self.unpublished = data.unpublished_changes;
      self.undoStack = []; self.redoStack = [];
      self.sel = null; self.armed = null; self.dirty = false; self.conflict = false;
      self.view = { x: 40, y: 40, k: 1 };
      self.buildEditor();
      self.renderAll();
      requestAnimationFrame(function () { self.fit(); });
      document.addEventListener('keydown', self.onKey);
      self.prefetchLookups();
    }).catch(function (e) {
      put(self.root, h('div', { class: 'fc-page' }, h('h2', null, "This automation couldn't open"), h('p', null, e.message),
        h('button', { onclick: function () { self.go('#'); } }, 'Back to automations')));
    });
  };

  App.prototype.prefetchLookups = function () {
    var self = this;
    var kinds = {};
    this.graph.nodes.forEach(function (n) {
      var meta = self.types[n.config.type];
      (meta ? meta.fields : []).forEach(function (f) { if (f.lookup && !f.parent && n.config[f.key]) kinds[f.lookup] = true; });
    });
    Promise.all(Object.keys(kinds).map(function (k) { return self.lookup(k); })).then(function () { if (self.flow) self.renderNodes(); });
  };

  App.prototype.buildEditor = function () {
    var self = this;
    var f = this.flow;
    var el = this.el = {};
    el.name = h('input', { class: 'fc-name', value: f.name, 'aria-label': 'Automation name', onchange: function () {
      if (!el.name.value.trim()) { el.name.value = self.flow.name; return; }
      self.flow.name = el.name.value.trim(); self.scheduleSave();
    } });
    el.type = h('select', { class: 'fc-type fc-desktop-only', 'aria-label': 'Automation type', onchange: function () { self.flow.automation_type = el.type.value; self.scheduleSave(); } },
      Object.keys(TYPE_LABELS).map(function (k) { return h('option', { value: k }, TYPE_LABELS[k]); }));
    el.type.value = TYPE_LABELS[f.automation_type] ? f.automation_type : 'custom';
    el.status = h('span');
    el.saved = h('span', { class: 'fc-saved fc-desktop-only' });
    el.switchBtn = h('button', { class: 'fc-switch fc-ghost', onclick: function () { self.toggleEnabled(); } }, h('span', { class: 'fc-track' }), h('span', { class: 'fc-switch-label' }, 'Off'));
    el.publish = h('button', { class: 'fc-primary', onclick: function () { self.publish(); } }, 'Publish');
    var more = h('button', { onclick: function () { self.moreMenu(); }, 'aria-label': 'More' }, '⋯');
    el.top = h('div', { class: 'fc-top' },
      h('button', { class: 'fc-ghost', onclick: function () { self.flush().then(function () { self.go('#'); }); }, 'aria-label': 'Back to automations' }, '←'),
      el.name, el.type, el.status, el.saved, h('span', { class: 'fc-spacer' }),
      h('button', { class: 'fc-desktop-only', onclick: function () { self.undo(); }, title: 'Undo (Ctrl+Z)' }, 'Undo'),
      h('button', { onclick: function () { self.testRun(); } }, 'Test run'),
      el.publish, el.switchBtn, more);

    el.palette = h('div', { class: 'fc-palette', 'aria-label': 'Blocks' });
    this.catalog.groups.forEach(function (g) {
      el.palette.append(h('h4', null, g.label));
      self.catalog.types.filter(function (t) { return t.group === g.key; }).forEach(function (t) {
        el.palette.append(h('button', { class: 'fc-pal-item', title: t.description, onclick: function () { self.addBlock(t.type); } },
          h('span', { class: 'fc-dot fc-g-' + t.group }), h('span', null, t.label, h('small', null, t.description))));
      });
    });

    el.svg = svg('svg', { class: 'fc-edges', width: '1', height: '1' });
    el.world = h('div', { class: 'fc-world' });
    el.viewport = h('div', { class: 'fc-viewport', tabindex: '0', 'aria-label': 'Automation canvas' }, el.world,
      h('div', { class: 'fc-zoom' },
        h('button', { onclick: function () { self.zoomBy(1.2); }, 'aria-label': 'Zoom in' }, '+'),
        h('button', { onclick: function () { self.zoomBy(1 / 1.2); }, 'aria-label': 'Zoom out' }, '−'),
        h('button', { onclick: function () { self.fit(); }, 'aria-label': 'Fit to screen', title: 'Fit' }, '⤢')));
    el.fab = h('button', { class: 'fc-fab fc-primary', onclick: function () { el.palette.classList.toggle('fc-open'); } }, '+ Add block');
    el.panel = h('div', { class: 'fc-panel' });
    el.issues = h('div', { class: 'fc-issues-bar' });
    el.banner = h('div');
    el.body = h('div', { class: 'fc-body' }, el.palette, el.viewport, el.panel, el.fab);
    put(this.root, el.top, el.banner, el.body, el.issues);
    this.bindCanvas();
  };

  App.prototype.portsOf = function (n) {
    var meta = this.types[n.config.type];
    if (!meta) return ['next'];
    var p = meta.ports;
    if (Array.isArray(p)) return p;
    return (n.config[p.from] || []).map(function (o) { return o.port; }).concat(p.extra || []);
  };

  App.prototype.nodeById = function (id) {
    for (var i = 0; i < this.graph.nodes.length; i++) if (this.graph.nodes[i].id === id) return this.graph.nodes[i];
    return null;
  };

  App.prototype.issuesFor = function (nodeId) {
    return (this.report.issues || []).filter(function (i) { return i.node_id === nodeId; });
  };

  App.prototype.summarize = function (n) {
    var c = n.config, self = this;
    var L = function (kind, id) { return self.lookupName(kind, id); };
    switch (c.type) {
      case 'contact_created': return c.source ? 'From ' + c.source : 'Any new contact';
      case 'tag_added': return c.tag ? 'Tag: ' + L('tags', c.tag) : 'Pick a tag';
      case 'form_submitted': return c.form_id ? 'Form: ' + L('forms', c.form_id) : 'Any form';
      case 'booking': return (c.event || 'booked').replace('_', '-') + (c.calendar_id ? ' on ' + L('calendars', c.calendar_id) : ' on any calendar');
      case 'deal_stage_changed': return c.to_stage ? 'Moved to ' + L('stages', c.to_stage) : 'Any stage change';
      case 'link_clicked': return c.link_id ? 'Link: ' + L('links', c.link_id) : 'Any tracked link';
      case 'score_band_changed': return c.band ? 'Score turns ' + c.band : 'Any score band change';
      case 'date_reached': return (c.field || 'date') + (c.offset_days ? ' ' + (c.offset_days > 0 ? '+' : '') + c.offset_days + ' days' : '') + (c.yearly ? ', every year' : '');
      case 'manual': return 'Added by hand or the API';
      case 'if_else': return (c.conditions || []).length + ' condition' + ((c.conditions || []).length === 1 ? '' : 's') + ' (' + (c.mode === 'any' ? 'any' : 'all') + ')';
      case 'answer_match': return 'Checks ' + (c.value_ref || '…');
      case 'meaning': return 'AI reads ' + (c.value_ref || '…');
      case 'number_compare': return (c.value_ref || '…') + ' ' + c.op + ' ' + c.value;
      case 'random_split': return (c.branches || []).map(function (b) { return (b.label || b.port) + ' ' + b.weight; }).join(' / ');
      case 'wait': return c.amount + ' ' + c.unit;
      case 'wait_until': return (c.value_ref || '…') + (c.offset_minutes ? ' ' + (c.offset_minutes > 0 ? '+' : '') + c.offset_minutes + ' min' : '');
      case 'time_window': return (c.days || []).map(function (d) { return DAYS[d]; }).join(' ') + ' ' + c.start + '–' + c.end;
      case 'end': return c.reason || 'Stops here';
      case 'send_email': return c.subject || 'Write the email';
      case 'add_tag': case 'remove_tag': return c.tag ? L('tags', c.tag) : 'Pick a tag';
      case 'update_field': return (c.field || '…') + ' = ' + (c.value || '');
      case 'move_deal_stage': return c.stage_id ? 'To ' + L('stages', c.stage_id) : 'Pick a stage';
      case 'create_task': return c.title || 'Name the task';
      case 'assign_owner': return c.mode === 'fixed' ? (c.user_id ? L('users', c.user_id) : 'Pick a person') : (c.group_id ? 'Round robin: ' + L('groups', c.group_id) : 'Pick a group');
      case 'notify_team': return c.message || 'Write the alert';
      case 'webhook': return (c.method || 'POST') + ' ' + (c.url || '');
      case 'respondr_message': return (c.channel === 'voice' ? 'Call: ' : 'Text: ') + (c.message || '');
      case 'agent_handoff': return c.agent_id ? 'Agent: ' + L('agents', c.agent_id) : 'Pick an agent';
      case 'incentive_link': return c.campaign_id ? L('incentive_campaigns', c.campaign_id) : 'Pick a campaign';
      default: return '';
    }
  };

  App.prototype.renderAll = function () {
    this.renderTop();
    this.renderNodes();
    this.renderPanel();
    this.renderIssues();
  };

  App.prototype.renderTop = function () {
    var f = this.flow, el = this.el;
    var pill = this.statusPill(f);
    if (f.published_version && this.unpublished) { pill = h('span', { class: 'fc-pill fc-draft' }, (f.enabled ? 'On' : 'Off') + ' · unpublished changes'); }
    put(el.status, pill);
    el.switchBtn.classList.toggle('fc-is-on', !!f.enabled);
    el.switchBtn.querySelector('.fc-switch-label').textContent = f.enabled ? 'On' : 'Off';
    el.switchBtn.title = f.published_version ? (f.enabled ? 'Turn off' : 'Turn on') : 'Publish first';
  };

  App.prototype.renderNodes = function () {
    var self = this, el = this.el;
    put(el.world, el.svg);
    this.nodeEls = {};
    var linked = {};
    this.graph.edges.forEach(function (e) { linked[e.from + '\u0000' + e.port] = true; });
    this.graph.nodes.forEach(function (n) {
      var meta = self.types[n.config.type] || { label: n.config.type, group: 'action' };
      var issues = self.issuesFor(n.id);
      var errs = issues.filter(function (i) { return i.severity === 'error'; }).length;
      var warns = issues.length - errs;
      var ports = self.portsOf(n);
      var node = h('div', {
        class: 'fc-node' + (self.sel && self.sel.node === n.id ? ' fc-sel' : '') + (errs ? ' fc-has-error' : ''),
        'data-id': n.id, style: 'left:' + n.position.x + 'px;top:' + n.position.y + 'px', role: 'button', 'aria-label': (n.label || meta.label)
      },
        meta.group !== 'trigger' ? h('div', { class: 'fc-in' }) : null,
        h('div', { class: 'fc-node-head' }, h('span', { class: 'fc-dot fc-g-' + meta.group }), h('span', { class: 'fc-node-kind' }, meta.label),
          errs ? h('span', { class: 'fc-node-badge', title: 'Needs fixing' }, errs) : warns ? h('span', { class: 'fc-node-badge fc-warn', title: 'Worth a look' }, warns) : null),
        h('div', { class: 'fc-node-title' }, n.label || meta.label),
        h('div', { class: 'fc-node-sum' }, self.summarize(n)),
        ports.length ? h('div', { class: 'fc-ports' }, ports.map(function (p) {
          var armed = self.armed && self.armed.from === n.id && self.armed.port === p;
          return h('span', { class: 'fc-port' + (linked[n.id + '\u0000' + p] ? ' fc-linked' : '') + (armed ? ' fc-armed' : ''), 'data-port': p, title: 'Drag (or tap) to connect' }, self.portLabel(n, p));
        })) : null);
      self.nodeEls[n.id] = node;
      el.world.append(node);
    });
    this.applyView();
    this.drawEdges();
    var empty = this.root.querySelector('.fc-empty');
    if (empty) empty.remove();
    if (!this.graph.nodes.length) {
      el.viewport.append(h('div', { class: 'fc-empty' }, h('div', null,
        h('h3', { style: 'margin-top:0' }, 'Start with a start block'),
        h('p', { class: 'fc-muted' }, this.phone.matches ? 'Tap "+ Add block" and pick when this should start.' : 'Pick when this should start from the list on the left.'),
        h('button', { onclick: function () { self.pickTemplate(); } }, 'Or use a template'))));
    }
  };

  App.prototype.portLabel = function (n, p) {
    var c = n.config;
    var list = c.options || c.labels || c.branches;
    if (list) for (var i = 0; i < list.length; i++) if (list[i].port === p && list[i].label) return list[i].label;
    return p === 'next' ? 'then' : p.replace(/_/g, ' ');
  };

  App.prototype.portPos = function (nodeId, port) {
    var n = this.nodeById(nodeId), el = this.nodeEls[nodeId];
    if (!n || !el) return null;
    var pe = null;
    var all = el.querySelectorAll('.fc-port');
    for (var i = 0; i < all.length; i++) if (all[i].getAttribute('data-port') === port) pe = all[i];
    if (!pe) return { x: n.position.x + el.offsetWidth / 2, y: n.position.y + el.offsetHeight };
    return { x: n.position.x + pe.offsetLeft + pe.offsetWidth / 2, y: n.position.y + pe.offsetTop + pe.offsetHeight };
  };
  App.prototype.inPos = function (nodeId) {
    var n = this.nodeById(nodeId), el = this.nodeEls[nodeId];
    if (!n || !el) return null;
    return { x: n.position.x + el.offsetWidth / 2, y: n.position.y };
  };
  function curve(a, b) {
    var dy = Math.max(40, Math.abs(b.y - a.y) / 2);
    if (b.y < a.y + 20) dy = Math.max(80, (a.y - b.y) / 2 + 60);
    return 'M' + a.x + ' ' + a.y + ' C' + a.x + ' ' + (a.y + dy) + ', ' + b.x + ' ' + (b.y - dy) + ', ' + b.x + ' ' + b.y;
  }

  App.prototype.drawEdges = function () {
    var self = this, s = this.el.svg;
    while (s.firstChild) s.removeChild(s.firstChild);
    this.graph.edges.forEach(function (e) {
      var a = self.portPos(e.from, e.port), b = self.inPos(e.to);
      if (!a || !b) return;
      var d = curve(a, b);
      var selected = self.sel && self.sel.edge === e.id;
      s.append(svg('path', { d: d, class: 'fc-edge' + (selected ? ' fc-sel' : '') }));
      var hit = svg('path', { d: d, class: 'fc-edge-hit', 'data-edge': e.id });
      s.append(hit);
    });
    if (this.tempPath) s.append(this.tempPath);
  };

  App.prototype.applyView = function () {
    var v = this.view;
    this.el.world.style.transform = 'translate(' + v.x + 'px,' + v.y + 'px) scale(' + v.k + ')';
    this.el.viewport.style.backgroundSize = (20 * v.k) + 'px ' + (20 * v.k) + 'px';
    this.el.viewport.style.backgroundPosition = v.x + 'px ' + v.y + 'px';
  };

  App.prototype.toWorld = function (cx, cy) {
    var r = this.el.viewport.getBoundingClientRect();
    return { x: (cx - r.left - this.view.x) / this.view.k, y: (cy - r.top - this.view.y) / this.view.k };
  };

  App.prototype.zoomAt = function (cx, cy, factor) {
    var r = this.el.viewport.getBoundingClientRect();
    var px = cx - r.left, py = cy - r.top;
    var k = clamp(this.view.k * factor, 0.25, 2);
    var wx = (px - this.view.x) / this.view.k, wy = (py - this.view.y) / this.view.k;
    this.view.k = k;
    this.view.x = px - wx * k;
    this.view.y = py - wy * k;
    this.applyView();
  };
  App.prototype.zoomBy = function (f) {
    var r = this.el.viewport.getBoundingClientRect();
    this.zoomAt(r.left + r.width / 2, r.top + r.height / 2, f);
  };
  App.prototype.fit = function () {
    if (!this.el) return;
    var r = this.el.viewport.getBoundingClientRect();
    if (!this.graph.nodes.length || !r.width) { this.view = { x: 40, y: 40, k: 1 }; this.applyView(); return; }
    var minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity, self = this;
    this.graph.nodes.forEach(function (n) {
      var el = self.nodeEls[n.id];
      var w = el ? el.offsetWidth : 240, hh = el ? el.offsetHeight : 110;
      minX = Math.min(minX, n.position.x); minY = Math.min(minY, n.position.y);
      maxX = Math.max(maxX, n.position.x + w); maxY = Math.max(maxY, n.position.y + hh);
    });
    var pad = 50;
    var k = clamp(Math.min((r.width - pad * 2) / (maxX - minX), (r.height - pad * 2) / (maxY - minY)), 0.3, 1);
    this.view = { k: k, x: (r.width - (maxX - minX) * k) / 2 - minX * k, y: pad - minY * k };
    this.applyView();
  };
  App.prototype.centerOn = function (nodeId) {
    var n = this.nodeById(nodeId);
    if (!n) return;
    var r = this.el.viewport.getBoundingClientRect();
    this.view.x = r.width / 2 - (n.position.x + 120) * this.view.k;
    this.view.y = r.height / 3 - n.position.y * this.view.k;
    this.applyView();
  };

  // ---------- pointer handling: drag, pan, pinch, connect ----------
  App.prototype.bindCanvas = function () {
    var self = this, vp = this.el.viewport;
    this.pointers = {};
    vp.addEventListener('pointerdown', function (e) { self.onDown(e); });
    vp.addEventListener('pointermove', function (e) { self.onMove(e); });
    vp.addEventListener('pointerup', function (e) { self.onUp(e); });
    vp.addEventListener('pointercancel', function (e) { delete self.pointers[e.pointerId]; self.drag = null; self.clearTemp(); });
    vp.addEventListener('wheel', function (e) {
      e.preventDefault();
      if (e.ctrlKey || e.metaKey) self.zoomAt(e.clientX, e.clientY, Math.exp(-e.deltaY * 0.01));
      else if (e.deltaMode === 0 && (e.deltaX !== 0 || Math.abs(e.deltaY) < 50)) { self.view.x -= e.deltaX; self.view.y -= e.deltaY; self.applyView(); }
      else self.zoomAt(e.clientX, e.clientY, e.deltaY > 0 ? 1 / 1.1 : 1.1);
    }, { passive: false });
  };

  App.prototype.pointerCount = function () { return Object.keys(this.pointers).length; };

  App.prototype.onDown = function (e) {
    if (e.button !== undefined && e.button > 0) return;
    if (e.target.closest('.fc-zoom') || e.target.closest('.fc-empty')) return;
    this.pointers[e.pointerId] = { x: e.clientX, y: e.clientY };
    try { this.el.viewport.setPointerCapture(e.pointerId); } catch (_) { }
    if (this.pointerCount() === 2) {
      var ps = Object.keys(this.pointers).map(function (k) { return this.pointers[k]; }, this);
      this.drag = { mode: 'pinch', d0: Math.hypot(ps[0].x - ps[1].x, ps[0].y - ps[1].y), k0: this.view.k };
      this.clearTemp();
      return;
    }
    var t = e.target;
    var portEl = t.closest && t.closest('.fc-port');
    var nodeEl = t.closest && t.closest('.fc-node');
    var edgeId = t.getAttribute && t.getAttribute('data-edge');
    if (this.armed) {
      var armed = this.armed;
      this.disarm();
      if (nodeEl && !portEl) { this.connect(armed.from, armed.port, nodeEl.getAttribute('data-id')); this.drag = { mode: 'none' }; return; }
    }
    if (portEl && nodeEl) {
      this.drag = { mode: 'connect', from: nodeEl.getAttribute('data-id'), port: portEl.getAttribute('data-port'), sx: e.clientX, sy: e.clientY, moved: false };
      return;
    }
    if (nodeEl) {
      var n = this.nodeById(nodeEl.getAttribute('data-id'));
      this.drag = { mode: 'node', id: n.id, sx: e.clientX, sy: e.clientY, ox: n.position.x, oy: n.position.y, moved: false, before: JSON.stringify(this.graph) };
      return;
    }
    if (edgeId) { this.select({ edge: edgeId }); this.drag = { mode: 'none' }; return; }
    this.drag = { mode: 'pan', sx: e.clientX, sy: e.clientY, vx: this.view.x, vy: this.view.y, moved: false };
    this.el.viewport.classList.add('fc-panning');
  };

  App.prototype.onMove = function (e) {
    if (!this.pointers[e.pointerId]) return;
    this.pointers[e.pointerId] = { x: e.clientX, y: e.clientY };
    var d = this.drag;
    if (!d) return;
    if (d.mode === 'pinch') {
      var ps = Object.keys(this.pointers).map(function (k) { return this.pointers[k]; }, this);
      if (ps.length < 2) return;
      var dist = Math.hypot(ps[0].x - ps[1].x, ps[0].y - ps[1].y);
      var target = clamp(d.k0 * dist / d.d0, 0.25, 2);
      this.zoomAt((ps[0].x + ps[1].x) / 2, (ps[0].y + ps[1].y) / 2, target / this.view.k);
      return;
    }
    var dx = e.clientX - d.sx, dy = e.clientY - d.sy;
    if (Math.abs(dx) + Math.abs(dy) > 5) d.moved = true;
    if (d.mode === 'pan') {
      this.view.x = d.vx + dx; this.view.y = d.vy + dy; this.applyView();
    } else if (d.mode === 'node' && d.moved) {
      var n = this.nodeById(d.id);
      n.position.x = Math.round((d.ox + dx / this.view.k) / 10) * 10;
      n.position.y = Math.round((d.oy + dy / this.view.k) / 10) * 10;
      var el = this.nodeEls[d.id];
      el.style.left = n.position.x + 'px'; el.style.top = n.position.y + 'px';
      this.drawEdges();
    } else if (d.mode === 'connect' && d.moved) {
      var a = this.portPos(d.from, d.port), b = this.toWorld(e.clientX, e.clientY);
      if (!this.tempPath) this.tempPath = svg('path', { class: 'fc-temp' });
      this.tempPath.setAttribute('d', curve(a, b));
      this.el.viewport.classList.add('fc-connecting');
      if (!this.tempPath.parentNode) this.el.svg.append(this.tempPath);
    }
  };

  App.prototype.clearTemp = function () {
    if (this.tempPath && this.tempPath.parentNode) this.tempPath.parentNode.removeChild(this.tempPath);
    this.tempPath = null;
    if (this.el) this.el.viewport.classList.remove('fc-connecting', 'fc-panning');
  };

  App.prototype.onUp = function (e) {
    delete this.pointers[e.pointerId];
    var d = this.drag;
    if (!d) return;
    if (d.mode === 'pinch') { if (this.pointerCount() === 0) this.drag = null; return; }
    this.drag = null;
    if (d.mode === 'node') {
      if (d.moved) { this.undoStack.push(d.before); this.redoStack = []; this.scheduleSave(); this.select({ node: d.id }, true); }
      else this.select({ node: d.id });
    } else if (d.mode === 'connect') {
      this.clearTemp();
      if (d.moved) {
        var under = document.elementFromPoint(e.clientX, e.clientY);
        var nodeEl = under && under.closest && under.closest('.fc-node');
        if (nodeEl) this.connect(d.from, d.port, nodeEl.getAttribute('data-id'));
      } else {
        this.armed = { from: d.from, port: d.port };
        this.hint('Now tap the block this should lead to. Tap the background to cancel.');
        this.renderNodes();
      }
    } else if (d.mode === 'pan') {
      this.clearTemp();
      if (!d.moved) this.select(null);
    }
  };

  App.prototype.hint = function (text) {
    var old = this.root.querySelector('.fc-hint');
    if (old) old.remove();
    if (text) this.el.viewport.append(h('div', { class: 'fc-hint' }, text));
  };
  App.prototype.disarm = function () { this.armed = null; this.hint(null); this.renderNodes(); };

  // ---------- graph edits ----------
  App.prototype.snapshot = function () { this.undoStack.push(JSON.stringify(this.graph)); if (this.undoStack.length > 80) this.undoStack.shift(); this.redoStack = []; };
  App.prototype.change = function (fn, keepPanel) {
    this.snapshot();
    fn();
    this.renderNodes();
    if (!keepPanel) this.renderPanel();
    this.scheduleSave();
  };
  App.prototype.undo = function () {
    if (!this.undoStack.length) { this.toast('Nothing to undo.'); return; }
    this.redoStack.push(JSON.stringify(this.graph));
    this.graph = JSON.parse(this.undoStack.pop());
    this.sel = null; this.renderAll(); this.scheduleSave();
  };
  App.prototype.redo = function () {
    if (!this.redoStack.length) return;
    this.undoStack.push(JSON.stringify(this.graph));
    this.graph = JSON.parse(this.redoStack.pop());
    this.sel = null; this.renderAll(); this.scheduleSave();
  };

  App.prototype.uid = function (prefix) {
    var used = {};
    this.graph.nodes.forEach(function (n) { used[n.id] = 1; });
    this.graph.edges.forEach(function (e) { used[e.id] = 1; });
    for (var i = 1; ; i++) { var id = prefix + i; if (!used[id]) return id; }
  };

  App.prototype.connect = function (from, port, to) {
    if (from === to) { this.toast("A block can't lead to itself. Use a Wait block to loop."); return; }
    var target = this.nodeById(to);
    if (!target) return;
    if ((this.types[target.config.type] || {}).group === 'trigger') { this.toast("Lines can't go into a start block."); return; }
    var self = this;
    this.change(function () {
      self.graph.edges = self.graph.edges.filter(function (e) { return !(e.from === from && e.port === port); });
      self.graph.edges.push({ id: self.uid('e'), from: from, port: port, to: to });
    }, true);
    this.select({ node: to });
  };

  App.prototype.addBlock = function (type) {
    var meta = this.types[type], self = this;
    var cfg = clone(meta.defaults);
    var id = this.uid('n');
    var selNode = this.sel && this.sel.node ? this.nodeById(this.sel.node) : null;
    var pos;
    if (selNode) {
      var el = this.nodeEls[selNode.id];
      pos = { x: selNode.position.x, y: selNode.position.y + (el ? el.offsetHeight : 110) + 60 };
    } else {
      var r = this.el.viewport.getBoundingClientRect();
      var c = this.toWorld(r.left + r.width / 2 - 120 * this.view.k, r.top + r.height / 3);
      pos = { x: Math.round(c.x / 10) * 10, y: Math.round(c.y / 10) * 10 };
    }
    this.change(function () {
      self.graph.nodes.push({ id: id, position: pos, config: cfg });
      if (selNode && meta.group !== 'trigger') {
        var free = self.portsOf(selNode).filter(function (p) { return !self.graph.edges.some(function (e) { return e.from === selNode.id && e.port === p; }); })[0];
        if (free) self.graph.edges.push({ id: self.uid('e'), from: selNode.id, port: free, to: id });
      }
    }, true);
    this.el.palette.classList.remove('fc-open');
    this.select({ node: id });
  };

  App.prototype.deleteSelection = function () {
    var s = this.sel, self = this;
    if (!s) return;
    if (s.node) {
      this.change(function () {
        self.graph.nodes = self.graph.nodes.filter(function (n) { return n.id !== s.node; });
        self.graph.edges = self.graph.edges.filter(function (e) { return e.from !== s.node && e.to !== s.node; });
      });
    } else if (s.edge) {
      this.change(function () { self.graph.edges = self.graph.edges.filter(function (e) { return e.id !== s.edge; }); });
    }
    this.select(null);
  };

  App.prototype.duplicateNode = function (id) {
    var n = this.nodeById(id), self = this;
    if (!n) return;
    var copy = clone(n);
    copy.id = this.uid('n');
    copy.position = { x: n.position.x + 40, y: n.position.y + 40 };
    this.change(function () { self.graph.nodes.push(copy); });
    this.select({ node: copy.id });
  };

  App.prototype.select = function (sel, keepPanelScroll) {
    this.sel = sel;
    this.renderNodes();
    this.renderPanel();
  };

  // ---------- side panel ----------
  App.prototype.renderPanel = function () {
    var self = this, p = this.el.panel;
    p.replaceChildren();
    var phone = this.phone.matches;
    p.classList.toggle('fc-closed', phone && !this.sel);
    var done = phone ? h('button', { onclick: function () { self.select(null); }, style: 'float:right' }, 'Done') : null;
    if (this.sel && this.sel.edge) {
      var e = this.graph.edges.filter(function (x) { return x.id === self.sel.edge; })[0];
      if (!e) return;
      var from = this.nodeById(e.from), to = this.nodeById(e.to);
      addAll(p, done, h('h3', null, 'Line'),
        h('p', { class: 'fc-desc' }, 'From "' + (from.label || this.types[from.config.type].label) + '" (' + this.portLabel(from, e.port) + ') to "' + (to.label || this.types[to.config.type].label) + '".'),
        (this.report.issues || []).filter(function (i) { return i.edge_id === e.id; }).map(function (i) { return h('div', { class: 'fc-issue fc-' + i.severity }, i.message); }),
        h('div', { class: 'fc-actions' }, h('button', { class: 'fc-danger', onclick: function () { self.deleteSelection(); } }, 'Remove line')));
      return;
    }
    if (!this.sel || !this.sel.node) {
      addAll(p, h('h3', null, 'How it works'),
        h('p', { class: 'fc-desc' }, 'Add a start block, then the steps. Drag from a block\'s bottom label (then, yes, no…) to the next block, or tap the label and then the block.'),
        h('p', { class: 'fc-desc' }, 'Changes save as a draft. Publish to make them the live version, then turn the automation on. Contacts already in it finish on the version they started.'),
        h('button', { onclick: function () { self.settingsModal(); } }, 'Automation settings'));
      return;
    }
    var n = this.nodeById(this.sel.node);
    if (!n) return;
    var meta = this.types[n.config.type];
    // One undo step per field edit: snapshot when a field gets focus, push it on the first change.
    self.editSnap = JSON.stringify(self.graph); self.editPushed = false;
    p.onfocusin = function () { if (self.editPushed) { self.editSnap = JSON.stringify(self.graph); self.editPushed = false; } };
    var begin = function () { };
    var commit = function () {
      if (!self.editPushed && self.editSnap) { self.undoStack.push(self.editSnap); self.redoStack = []; self.editPushed = true; }
      self.refreshNode(n.id);
      self.scheduleSave();
    };
    var labelIn = h('input', { value: n.label || '', placeholder: meta.label, oninput: function () { begin(); n.label = labelIn.value || undefined; if (!n.label) delete n.label; commit(); } });
    var noteIn = h('textarea', { placeholder: 'Only you see this', style: 'min-height:60px', oninput: function () { begin(); n.note = noteIn.value || undefined; if (!n.note) delete n.note; commit(); } });
    noteIn.value = n.note || '';
    var fields = meta.fields.map(function (f) { return self.fieldEditor(f, n.config, n, function () { begin(); commit(); }); });
    addAll(p, done,
      h('div', { class: 'fc-node-kind' }, h('span', { class: 'fc-dot fc-g-' + meta.group, style: 'display:inline-block;margin-right:6px' }), meta.label),
      h('h3', null, n.label || meta.label),
      h('p', { class: 'fc-desc' }, meta.description),
      this.issuesFor(n.id).map(function (i) { return h('div', { class: 'fc-issue fc-' + i.severity }, i.message); }),
      h('label', { class: 'fc-field' }, h('span', null, 'Block name'), labelIn),
      fields,
      h('label', { class: 'fc-field' }, h('span', null, 'Note'), noteIn),
      h('div', { class: 'fc-actions' },
        h('button', { onclick: function () { self.duplicateNode(n.id); } }, 'Duplicate'),
        h('button', { class: 'fc-danger', onclick: function () { self.deleteSelection(); } }, 'Delete block')));
  };

  App.prototype.refreshNode = function () { this.renderNodes(); };

  /** One form field for a block setting. `obj` is the object holding the value. */
  App.prototype.fieldEditor = function (f, obj, node, changed) {
    var self = this, key = f.key, val = obj[key], input;
    var set = function (v) {
      if (v === null || v === undefined || v === '') delete obj[key]; else obj[key] = v;
      changed();
    };
    var wrap = function (control, noLabelTag) {
      var help = f.help ? h('div', { class: 'fc-help' }, f.help) : null;
      if (noLabelTag) return h('div', { class: 'fc-field' }, h('div', { style: 'font-weight:600;margin-bottom:4px' }, f.label + (f.required ? '' : '')), control, help);
      return h('label', { class: 'fc-field' }, h('span', null, f.label), control, help);
    };
    switch (f.kind) {
      case 'textarea':
        input = h('textarea', { oninput: function () { set(input.value); } }); input.value = val || '';
        return wrap(input);
      case 'number':
        input = h('input', { type: 'number', value: val == null ? '' : val, oninput: function () { set(input.value === '' ? null : Number(input.value)); } });
        return wrap(input);
      case 'bool':
        input = h('input', { type: 'checkbox', checked: !!val, onchange: function () { obj[key] = input.checked; changed(); } });
        return h('label', { class: 'fc-check' }, input, f.label, f.help ? h('span', { class: 'fc-help' }, ' ' + f.help) : null);
      case 'select':
        input = h('select', { onchange: function () { set(input.value); } }, f.options.map(function (o) { return h('option', { value: o.value }, o.label); }));
        input.value = val == null ? f.options[0].value : val;
        if (val == null) obj[key] = input.value;
        return wrap(input);
      case 'lookup':
        return wrap(this.lookupInput(f.lookup, val, function (v) { set(v); }, f.parent ? obj[f.parent] : null), true);
      case 'lookup_multi':
        input = h('input', { value: (val || []).join(', '), placeholder: 'Comma separated', oninput: function () { set(input.value.split(',').map(function (s) { return s.trim(); }).filter(Boolean)); } });
        return wrap(input);
      case 'list':
        input = h('textarea', { style: 'min-height:60px', oninput: function () { obj[key] = input.value.split('\n').map(function (s) { return s.trim(); }).filter(Boolean); changed(); } });
        input.value = (val || []).join('\n');
        return wrap(input);
      case 'weekdays':
        var days = h('div', { class: 'fc-days' });
        DAYS.forEach(function (d, i) {
          var b = h('button', { class: (val || []).indexOf(i) >= 0 ? 'fc-day-on' : '', onclick: function () {
            var cur = (obj[key] || []).slice();
            var at = cur.indexOf(i);
            if (at >= 0) cur.splice(at, 1); else cur.push(i);
            cur.sort();
            obj[key] = cur;
            b.classList.toggle('fc-day-on', at < 0);
            changed();
          } }, d);
          days.append(b);
        });
        return wrap(days, true);
      case 'conditions':
        return wrap(this.conditionsEditor(obj, changed), true);
      case 'rows':
        return wrap(this.rowsEditor(f, obj, node, changed), true);
      default:
        input = h('input', { value: val == null ? '' : val, oninput: function () { set(input.value); } });
        return wrap(input);
    }
  };

  App.prototype.conditionsEditor = function (obj, changed) {
    var self = this, box = h('div');
    var list = obj.conditions = obj.conditions || [];
    var render = function () {
      box.replaceChildren();
      list.forEach(function (c, idx) {
        var kind = h('select', { onchange: function () {
          var k = kind.value;
          list[idx] = k === 'has_tag' || k === 'not_has_tag' ? { kind: k, tag: '' } : k === 'text' ? { kind: k, value_ref: '', op: 'equals', value: '' } : k === 'number' ? { kind: k, value_ref: '', op: 'gte', value: 0 } : { kind: k, band: 'hot' };
          changed(); render();
        } }, self.catalog.condition_kinds.map(function (ck) { return h('option', { value: ck.kind }, ck.label); }));
        kind.value = c.kind;
        var parts = [];
        if (c.kind === 'has_tag' || c.kind === 'not_has_tag') {
          parts.push(self.lookupInput('tags', c.tag, function (v) { c.tag = v || ''; changed(); }));
        } else if (c.kind === 'score_band') {
          var band = h('input', { value: c.band || '', placeholder: 'hot, warm or cold', oninput: function () { c.band = band.value; changed(); } });
          parts.push(band);
        } else {
          var ref = h('input', { value: c.value_ref || '', placeholder: 'Field, e.g. city or event.answers.service', oninput: function () { c.value_ref = ref.value; changed(); } });
          var ops = c.kind === 'number' ? self.catalog.num_ops : self.catalog.text_ops;
          var op = h('select', { onchange: function () { c.op = op.value; changed(); render(); } }, ops.map(function (o) { return h('option', { value: o[0] }, o[1]); }));
          op.value = c.op;
          parts.push(ref, op);
          if (!(c.op === 'is_empty' || c.op === 'is_not_empty')) {
            var value = h('input', { type: c.kind === 'number' ? 'number' : 'text', value: c.value == null ? '' : c.value, placeholder: 'Value', oninput: function () { c.value = c.kind === 'number' ? Number(value.value) : value.value; changed(); } });
            parts.push(value);
          }
        }
        box.append(h('div', { class: 'fc-row-box' },
          h('div', { class: 'fc-row-top' }, 'Condition ' + (idx + 1), h('button', { class: 'fc-ghost fc-danger', onclick: function () { list.splice(idx, 1); changed(); render(); } }, 'Remove')),
          kind, parts.map(function (x) { return h('div', { style: 'margin-top:6px' }, x); })));
      });
      box.append(h('button', { onclick: function () { list.push({ kind: 'has_tag', tag: '' }); changed(); render(); } }, '+ Add condition'));
    };
    render();
    return box;
  };

  /** Editor for branch lists (answer options, meaning labels, split branches). Renames lines when a port name changes. */
  App.prototype.rowsEditor = function (f, obj, node, changed) {
    var self = this, box = h('div');
    var list = obj[f.key] = obj[f.key] || [];
    var reserved = ['other', 'unsure'];
    var uniquePort = function (base, skip) {
      var p = base, i = 2;
      var taken = function (x) { return reserved.indexOf(x) >= 0 || list.some(function (r, j) { return j !== skip && r.port === x; }); };
      while (taken(p)) { p = base + '_' + i; i++; }
      return p;
    };
    var renamePort = function (oldP, newP) {
      if (oldP === newP) return;
      self.graph.edges.forEach(function (e) { if (e.from === node.id && e.port === oldP) e.port = newP; });
    };
    var render = function () {
      box.replaceChildren();
      list.forEach(function (row, idx) {
        var fields = f.row.map(function (rf) {
          var rowChanged = function () {
            if (rf.key === 'label') {
              var np = uniquePort(slug(row.label), idx);
              renamePort(row.port, np);
              row.port = np;
            }
            changed();
          };
          return self.fieldEditor(rf, row, node, rowChanged);
        });
        box.append(h('div', { class: 'fc-row-box' },
          h('div', { class: 'fc-row-top' }, 'Branch ' + (idx + 1),
            h('button', { class: 'fc-ghost fc-danger', onclick: function () {
              var gone = row.port;
              list.splice(idx, 1);
              self.graph.edges = self.graph.edges.filter(function (e) { return !(e.from === node.id && e.port === gone); });
              changed(); render();
            } }, 'Remove')),
          fields));
      });
      box.append(h('button', { onclick: function () {
        var row = { port: uniquePort('branch_' + (list.length + 1)), label: 'Branch ' + (list.length + 1) };
        f.row.forEach(function (rf) { if (row[rf.key] === undefined) row[rf.key] = rf.kind === 'list' ? [] : rf.kind === 'number' ? 50 : rf.kind === 'bool' ? false : ''; });
        list.push(row); changed(); render();
      } }, '+ Add branch'));
    };
    render();
    return box;
  };

  App.prototype.renderIssues = function () {
    var self = this, bar = this.el.issues;
    bar.replaceChildren();
    var issues = this.report.issues || [];
    var errs = issues.filter(function (i) { return i.severity === 'error'; });
    if (!issues.length) { bar.append(h('span', { class: 'fc-muted' }, this.graph.nodes.length ? 'Ready to publish.' : 'Add a start block to begin.')); return; }
    bar.append(h('strong', null, errs.length ? errs.length + ' to fix' : 'Worth a look'));
    issues.slice(0, 12).forEach(function (i) {
      bar.append(h('button', { class: i.severity === 'error' ? 'fc-danger' : '', onclick: function () {
        if (i.node_id) { self.select({ node: i.node_id }); self.centerOn(i.node_id); }
        else if (i.edge_id) self.select({ edge: i.edge_id });
      } }, i.message));
    });
  };

  // ---------- saving ----------
  App.prototype.setSaved = function (text) { if (this.el) this.el.saved.textContent = text; };
  App.prototype.scheduleSave = function () {
    var self = this;
    if (this.conflict) return;
    this.dirty = true;
    this.unpublished = true;
    this.setSaved('Unsaved');
    if (this.saveTimer) clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(function () { self.save(); }, 700);
  };
  App.prototype.save = function () {
    var self = this;
    if (this.saving) { this.saveAgain = true; return this.saving; }
    if (!this.dirty || !this.flow) return Promise.resolve();
    this.dirty = false;
    this.setSaved('Saving…');
    var f = this.flow;
    var body = { revision: f.revision, name: f.name, automation_type: f.automation_type, draft: this.graph, settings: f.settings };
    this.saving = this.api.put('/flows/' + f.id, body).then(function (r) {
      self.flow.revision = r.flow.revision;
      self.report = r.report;
      self.setSaved('Saved');
      self.renderTop(); self.renderIssues(); self.renderNodes();
      if (self.sel && self.sel.node) {
        // Refresh only the issue list in the panel, so typing isn't interrupted.
        var p = self.el.panel;
        Array.prototype.forEach.call(p.querySelectorAll('.fc-issue'), function (x) { x.remove(); });
        var anchor = p.querySelector('label.fc-field');
        self.issuesFor(self.sel.node).forEach(function (i) { p.insertBefore(h('div', { class: 'fc-issue fc-' + i.severity }, i.message), anchor); });
      }
    }).catch(function (e) {
      if (e.status === 409) {
        self.conflict = true;
        self.setSaved('Not saved');
        put(self.el.banner, h('div', { class: 'fc-banner' }, 'This automation was changed in another tab or by someone else, so your last change wasn\'t saved.',
          h('button', { onclick: function () { self.openFlow(self.flow.id); } }, 'Reload')));
      } else {
        self.dirty = true;
        self.setSaved('Not saved');
        self.toast("Couldn't save: " + e.message);
      }
    }).then(function () {
      self.saving = null;
      if (self.saveAgain) { self.saveAgain = false; return self.save(); }
    });
    return this.saving;
  };
  App.prototype.flush = function () {
    if (this.saveTimer) { clearTimeout(this.saveTimer); this.saveTimer = null; }
    var self = this;
    return Promise.resolve(this.saving).then(function () { return self.save(); });
  };

  // ---------- publish / on-off ----------
  App.prototype.publish = function () {
    var self = this;
    if (this.conflict) { this.toast('Reload first.'); return; }
    this.el.publish.disabled = true;
    this.flush().then(function () { return self.api.post('/flows/' + self.flow.id + '/publish'); }).then(function (r) {
      self.flow = r.flow; self.report = r.report; self.unpublished = false;
      self.renderAll();
      self.toast('Published version ' + r.flow.published_version + '. ' + (r.flow.enabled ? 'New contacts get this version now.' : 'It\'s still off. Turn it on when you\'re ready.'));
    }).catch(function (e) {
      if (e.status === 422 && e.data && e.data.report) { self.report = e.data.report; self.renderAll(); self.toast('Fix the marked blocks, then publish.'); }
      else self.toast(e.message);
    }).then(function () { self.el.publish.disabled = false; });
  };

  App.prototype.toggleEnabled = function () {
    var self = this, f = this.flow;
    if (!f.published_version) { this.toast('Publish this automation first, then turn it on.'); return; }
    var on = !f.enabled;
    var text = on
      ? 'From now on, contacts who match "' + this.summarize(this.graph.nodes.filter(function (n) { return self.types[n.config.type] && self.types[n.config.type].group === 'trigger'; })[0] || { config: {} }) + '" will go through version ' + f.published_version + ', and its emails, texts and other steps will run.'
      : 'Contacts already in it pause where they are until you turn it back on. No new contacts will start.';
    this.confirm(on ? 'Turn on "' + f.name + '"?' : 'Turn off "' + f.name + '"?', text, on ? 'Turn on' : 'Turn off', !on).then(function (yes) {
      if (!yes) return;
      return self.api.post('/flows/' + f.id + (on ? '/enable' : '/disable')).then(function (r) {
        self.flow.enabled = r.enabled; self.flow.revision = r.revision;
        self.renderTop();
        self.toast(on ? 'It\'s on.' : 'It\'s off.');
      }).catch(function (e) { self.toast(e.message); });
    });
  };

  // ---------- test run ----------
  App.prototype.testRun = function () {
    var self = this;
    var triggers = this.graph.nodes.filter(function (n) { return self.types[n.config.type] && self.types[n.config.type].group === 'trigger'; });
    if (!triggers.length) { this.toast('Add a start block first.'); return; }
    var startSel = h('select', null, triggers.map(function (t) { return h('option', { value: t.id }, t.label || self.types[t.config.type].label); }));
    var contact = h('input', { placeholder: 'Leave empty to use a sample contact' });
    var sample = function (t) {
      if (t.config.type === 'form_submitted') return JSON.stringify({ answers: { message: 'Hi, how much is it and can I book this week?' } }, null, 2);
      if (t.config.type === 'booking') return JSON.stringify({ starts_at: new Date(Date.now() + 3 * 86400000).toISOString() }, null, 2);
      return '{}';
    };
    var eventIn = h('textarea', { style: 'font-family:monospace;min-height:80px' });
    eventIn.value = sample(triggers[0]);
    startSel.addEventListener('change', function () { eventIn.value = sample(self.nodeById(startSel.value)); });
    var forced = {};
    var branching = this.graph.nodes.filter(function (n) { return self.portsOf(n).length > 1; });
    var forceBox = h('div', null, branching.length ? h('div', { style: 'font-weight:600;margin-bottom:6px' }, 'Choose branches (optional)') : null,
      branching.map(function (n) {
        var s = h('select', { onchange: function () { if (s.value) forced[n.id] = s.value; else delete forced[n.id]; } },
          h('option', { value: '' }, 'Let it decide'), self.portsOf(n).map(function (p) { return h('option', { value: p }, self.portLabel(n, p)); }));
        return h('label', { class: 'fc-field' }, h('span', { style: 'font-weight:400' }, n.label || self.types[n.config.type].label), s);
      }));
    var out = h('div');
    var run = h('button', { class: 'fc-primary', onclick: function () {
      var ev;
      try { ev = eventIn.value.trim() ? JSON.parse(eventIn.value) : null; } catch (_) { put(out, h('div', { class: 'fc-issue fc-error' }, 'Trigger data must be valid JSON.')); return; }
      run.disabled = true; put(out, h('div', { class: 'fc-muted' }, 'Running…'));
      self.flush().then(function () {
        return self.api.post('/flows/' + self.flow.id + '/test-run', { contact_id: contact.value.trim() || null, event: ev, forced_ports: forced, start_node: startSel.value });
      }).then(function (r) {
        put(out,
          h('h4', null, 'Result: ' + (STATUS_WORDS[r.status] || r.status) + (r.last_error ? ' (' + r.last_error + ')' : '')),
          r.notes.length ? h('p', { class: 'fc-muted' }, r.notes.join(' ')) : null,
          h('h4', null, 'Steps'),
          h('ul', { class: 'fc-trace' }, r.steps.map(function (s) {
            var n = self.nodeById(s.node_id);
            return h('li', null, h('span', { class: 'fc-oc fc-' + s.outcome }, s.outcome), h('span', null, h('strong', null, n ? (n.label || self.types[n.config.type].label) : s.node_id), ' ', s.summary));
          })),
          h('h4', null, 'Would have done'),
          r.actions.length ? h('ul', { class: 'fc-trace' }, r.actions.map(function (a) {
            return h('li', null, h('span', null, a.summary, a.data && a.data.body ? h('div', { class: 'fc-pre' }, a.data.body) : null));
          })) : h('p', { class: 'fc-muted' }, 'Nothing.'));
      }).catch(function (e) { put(out, h('div', { class: 'fc-issue fc-error' }, e.message)); }).then(function () { run.disabled = false; });
    } }, 'Run test');
    var m = this.modal('Test run', h('div', null,
      h('p', { class: 'fc-muted' }, 'Walks one contact through the current draft. Nothing is sent and no records change. Waits are skipped.'),
      triggers.length > 1 ? h('label', { class: 'fc-field' }, h('span', null, 'Start at'), startSel) : null,
      h('label', { class: 'fc-field' }, h('span', null, 'Contact id (optional, read only)'), contact),
      h('label', { class: 'fc-field' }, h('span', null, 'Trigger data'), eventIn, h('div', { class: 'fc-help' }, 'What the start event carries, like form answers or a booking time.')),
      forceBox, out), [h('button', { onclick: function () { m.close(); } }, 'Close'), run]);
  };

  // ---------- more menu: settings, runs, versions, duplicate, delete ----------
  App.prototype.moreMenu = function () {
    var self = this, m;
    var item = function (label, fn, cls) { return h('button', { class: cls || '', style: 'display:block;width:100%;text-align:left;margin-bottom:6px', onclick: function () { m.close(); fn(); } }, label); };
    m = this.modal(this.flow.name, h('div', null,
      item('Automation settings', function () { self.settingsModal(); }),
      item('Contacts in this automation', function () { self.runsModal(); }),
      item('Versions', function () { self.versionsModal(); }),
      item('Undo last change', function () { self.undo(); }),
      item('Redo', function () { self.redo(); }),
      item('Tidy the layout', function () { self.tidy(); }),
      item('Duplicate automation', function () {
        self.flush().then(function () { return self.api.post('/flows/' + self.flow.id + '/duplicate'); }).then(function (f) { self.go('#flow/' + f.id); }).catch(function (e) { self.toast(e.message); });
      }),
      item('Delete automation', function () {
        self.confirm('Delete "' + self.flow.name + '"?', 'It stops for everyone in it, and it can\'t be turned back on.', 'Delete', true).then(function (yes) {
          if (yes) self.api.del('/flows/' + self.flow.id).then(function () { self.go('#'); }).catch(function (e) { self.toast(e.message); });
        });
      }, 'fc-danger')));
  };

  App.prototype.tidy = function () {
    var self = this;
    this.change(function () {
      var depth = {}, queue = [];
      self.graph.nodes.forEach(function (n) { if (self.types[n.config.type] && self.types[n.config.type].group === 'trigger') { depth[n.id] = 0; queue.push(n.id); } });
      while (queue.length) {
        var id = queue.shift();
        self.graph.edges.forEach(function (e) { if (e.from === id && depth[e.to] === undefined) { depth[e.to] = depth[id] + 1; queue.push(e.to); } });
      }
      var max = 0; Object.keys(depth).forEach(function (k) { max = Math.max(max, depth[k]); });
      var col = {};
      self.graph.nodes.forEach(function (n) {
        var d = depth[n.id] === undefined ? max + 1 : depth[n.id];
        col[d] = (col[d] || 0);
        n.position = { x: 80 + col[d] * 290, y: 60 + d * 170 };
        col[d]++;
      });
    });
    var me = this; requestAnimationFrame(function () { me.fit(); });
  };

  App.prototype.settingsModal = function () {
    var self = this, s = clone(this.flow.settings || {});
    var re = h('input', { type: 'checkbox', checked: !!s.allow_reentry });
    var cool = h('input', { type: 'number', min: '0', value: s.reentry_cooldown_hours == null ? '' : s.reentry_cooldown_hours, placeholder: 'No minimum' });
    var exitTags = h('textarea', { style: 'min-height:60px', placeholder: 'One tag per line' });
    exitTags.value = (s.exit_on_tags || []).join('\n');
    var onErr = h('select', null, h('option', { value: 'stop' }, 'Stop for that contact'), h('option', { value: 'skip' }, 'Skip the step and carry on'));
    onErr.value = s.on_error || 'stop';
    var desc = h('textarea', { style: 'min-height:60px' }); desc.value = this.flow.description || '';
    var m;
    var saveBtn = h('button', { class: 'fc-primary', onclick: function () {
      self.flow.settings = {
        allow_reentry: re.checked,
        reentry_cooldown_hours: cool.value === '' ? null : Math.max(0, parseInt(cool.value, 10) || 0),
        exit_on_tags: exitTags.value.split('\n').map(function (x) { return x.trim(); }).filter(Boolean),
        on_error: onErr.value
      };
      self.flow.description = desc.value;
      m.close();
      self.scheduleSave();
      self.toast('Settings saved to the draft. Publish to use them.');
    } }, 'Save');
    m = this.modal('Automation settings', h('div', null,
      h('label', { class: 'fc-field' }, h('span', null, 'Description'), desc),
      h('label', { class: 'fc-check' }, re, 'A contact can go through this again after an earlier run ends'),
      h('label', { class: 'fc-field' }, h('span', null, 'Least hours between two runs for one contact'), cool),
      h('label', { class: 'fc-field' }, h('span', null, 'Leave the automation when a contact gets any of these tags'), exitTags),
      h('label', { class: 'fc-field' }, h('span', null, 'If a step fails after retries'), onErr)),
      [h('button', { onclick: function () { m.close(); } }, 'Cancel'), saveBtn]);
  };

  App.prototype.runsModal = function () {
    var self = this;
    var body = h('div', null, h('div', { class: 'fc-muted' }, 'Loading…'));
    var m = this.modal('Contacts in this automation', body);
    this.api.get('/flows/' + this.flow.id + '/runs?limit=100').then(function (r) {
      if (!r.runs.length) { put(body, h('p', { class: 'fc-muted' }, 'Nobody has gone through it yet.')); return; }
      var table = h('table', { class: 'fc-table' }, h('tr', null, h('th', null, 'Contact'), h('th', null, 'Status'), h('th', null, 'At'), h('th', null, 'Started')),
        r.runs.map(function (run) {
          var n = run.cursor ? self.nodeById(run.cursor) : null;
          return h('tr', { style: 'cursor:pointer', onclick: function () { self.runDetail(run.id, body); } },
            h('td', null, run.contact_id), h('td', null, (STATUS_WORDS[run.status] || run.status) + ' (v' + run.version + ')', run.last_error ? h('div', { class: 'fc-help' }, run.last_error) : null),
            h('td', null, n ? (n.label || self.types[n.config.type].label) : (run.cursor || '')), h('td', null, fmtDate(run.started_at)));
        }));
      put(body, table);
    }).catch(function (e) { put(body, h('div', { class: 'fc-banner' }, e.message)); });
    return m;
  };

  App.prototype.runDetail = function (id, body) {
    var self = this;
    this.api.get('/runs/' + id).then(function (r) {
      put(body, h('button', { onclick: function () { self.root.querySelector('.fc-modal-back').remove(); self.runsModal(); } }, '← All contacts'),
        h('h4', null, 'Contact ' + r.run.contact_id + ': ' + (STATUS_WORDS[r.run.status] || r.run.status)),
        r.run.wake_at ? h('p', { class: 'fc-muted' }, 'Next step at ' + fmtDate(r.run.wake_at)) : null,
        h('ul', { class: 'fc-trace' }, r.steps.map(function (s) {
          return h('li', null, h('span', { class: 'fc-oc fc-' + s.outcome }, s.outcome), h('span', null, h('strong', null, s.node_id), ' ', (s.detail && s.detail.summary) || '', h('div', { class: 'fc-help' }, fmtDate(s.started_at))));
        })));
    }).catch(function (e) { self.toast(e.message); });
  };

  App.prototype.versionsModal = function () {
    var self = this;
    var body = h('div', null, h('div', { class: 'fc-muted' }, 'Loading…'));
    var m = this.modal('Versions', body);
    this.api.get('/flows/' + this.flow.id + '/versions').then(function (r) {
      if (!r.versions.length) { put(body, h('p', { class: 'fc-muted' }, 'Not published yet.')); return; }
      put(body, h('p', { class: 'fc-muted' }, 'Putting an older version back copies it into the draft. Publish again to make it live.'),
        h('table', { class: 'fc-table' }, r.versions.map(function (v) {
          return h('tr', null, h('td', null, 'Version ' + v.version + (v.version === self.flow.published_version ? ' (live)' : '')), h('td', null, fmtDate(v.published_at)), h('td', null, v.blocks + ' blocks'),
            h('td', null, h('button', { onclick: function () {
              self.flush().then(function () { return self.api.post('/flows/' + self.flow.id + '/versions/' + v.version + '/restore'); })
                .then(function () { m.close(); self.openFlow(self.flow.id); self.toast('Version ' + v.version + ' is back in the draft.'); })
                .catch(function (e) { self.toast(e.message); });
            } }, 'Put back')));
        })));
    }).catch(function (e) { put(body, h('div', { class: 'fc-banner' }, e.message)); });
  };

  // ---------- keyboard ----------
  App.prototype.onKey = function (e) {
    if (!this.flow) return;
    var t = e.target, tag = t && t.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (t && t.isContentEditable)) return;
    if (this.root.querySelector('.fc-modal-back')) return;
    var mod = e.ctrlKey || e.metaKey;
    if ((e.key === 'Delete' || e.key === 'Backspace') && this.sel) { e.preventDefault(); this.deleteSelection(); }
    else if (mod && e.key.toLowerCase() === 'z' && e.shiftKey) { e.preventDefault(); this.redo(); }
    else if (mod && e.key.toLowerCase() === 'z') { e.preventDefault(); this.undo(); }
    else if (mod && e.key.toLowerCase() === 'y') { e.preventDefault(); this.redo(); }
    else if (mod && e.key.toLowerCase() === 'd' && this.sel && this.sel.node) { e.preventDefault(); this.duplicateNode(this.sel.node); }
    else if (e.key === 'Escape') { if (this.armed) this.disarm(); else this.select(null); }
  };

  // ---------- public ----------
  var FlowCanvas = {
    mount: function (el, opts) { var app = new App(el, opts || {}); app.start(); return app; },
    App: App
  };
  window.FlowCanvas = FlowCanvas;

  // CoreSwift's console signs in with a bearer token kept in localStorage (`crm_token`), not a
  // cookie. The screen is served on the SAME origin as the console (framed by the Canvas tab or
  // opened at /automations/canvas), so it sends that token as the Authorization header — without
  // it every call answered 401 and the canvas said "Automations couldn't load" (measured live
  // 2026-12-31). Absent token = no header, so a cookie session still works unchanged.
  function coreSwiftAuthHeaders() {
    try {
      var t = localStorage.getItem('crm_token');
      if (t) return { Authorization: 'Bearer ' + t };
    } catch (_) {}
    return {};
  }

  function autoMount() {
    var el = document.getElementById('flow-canvas-app');
    if (el && !el.__fc) { el.__fc = FlowCanvas.mount(el, { apiBase: el.getAttribute('data-api'), headers: coreSwiftAuthHeaders }); }
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', autoMount); else autoMount();
})();
