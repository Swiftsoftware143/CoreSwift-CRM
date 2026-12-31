/* CoreSwift console module: analytics home (CARD 20)
 *
 * ONE analytics home, the FIRST SCREEN AFTER LOGIN for every account (sister companies included).
 * The old Dashboard moves one tap away under "My widgets". No feature switch: loading this module
 * IS the feature.
 *
 * Everything shown comes from GET /api/analytics/home (account-scoped on the server) and the
 * module strips from GET /api/analytics/strips. Tiles whose source is empty say what fills them —
 * no fabricated zero. Charts have a table view, three series colours (blue, orange, green) and a
 * one-blue heatmap ramp, light and dark (all colours come from CSS variables in the injected
 * stylesheet).
 */

(function () {
  // ── state (filters stay put while moving between tabs; remembered across reloads)
  var AN = {
    tab: 'home',
    preset: '30d',
    from: '',
    to: '',
    pipeline: '',
    member: '',
    source: '',
    data: null,
    err: null,
    loading: false,
    table: {}
  };
  try {
    var saved = JSON.parse(localStorage.getItem('cs_an_state') || '{}');
    ['tab', 'preset', 'from', 'to', 'pipeline', 'member', 'source'].forEach(function (k) {
      if (saved && saved[k] !== undefined && saved[k] !== null) AN[k] = saved[k];
    });
  } catch (_) {}
  window.CS_AN = AN;

  function saveState() {
    try {
      localStorage.setItem('cs_an_state', JSON.stringify({
        tab: AN.tab, preset: AN.preset, from: AN.from, to: AN.to,
        pipeline: AN.pipeline, member: AN.member, source: AN.source
      }));
    } catch (_) {}
  }

  var GROUPS = [
    { id: 'home', label: 'Home' },
    { id: 'people', label: 'People' },
    { id: 'sell', label: 'Sell' },
    { id: 'market', label: 'Market' },
    { id: 'automate', label: 'Automate' }
  ];
  var PRESETS = [
    { id: 'today', label: 'Today' },
    { id: '7d', label: '7 days' },
    { id: '30d', label: '30 days' },
    { id: '90d', label: '90 days' },
    { id: 'custom', label: 'Custom' }
  ];
  var COLORS = { blue: '#2563eb', orange: '#f59e0b', green: '#10b981' };

  var esc = function (v) {
    return (typeof escapeHtml === 'function') ? escapeHtml(v === null || v === undefined ? '' : String(v)) :
      String(v === null || v === undefined ? '' : v).replace(/[&<>"']/g, function (c) {
        return ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c];
      });
  };

  // ── styles (light + dark come from the console's own theme variables)
  function injectStyle() {
    if (document.getElementById('csAnStyle')) return;
    var st = document.createElement('style');
    st.id = 'csAnStyle';
    st.textContent =
      '.cs-an{max-width:1240px}' +
      '.cs-an-head{display:flex;justify-content:space-between;align-items:flex-start;gap:12px;flex-wrap:wrap;margin-bottom:10px}' +
      '.cs-an-head h2{margin:0;font-size:1.35rem}' +
      '.cs-an-sub{display:block;font-size:13px;color:var(--text-secondary);margin-top:2px}' +
      '.cs-an-bar{display:flex;gap:10px;flex-wrap:wrap;align-items:center;justify-content:space-between;background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:10px 12px;margin-bottom:10px}' +
      '.cs-an-seg{display:flex;gap:4px;flex-wrap:wrap}' +
      '.cs-an-seg button{border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary);padding:5px 10px;border-radius:8px;font-size:12.5px;cursor:pointer}' +
      '.cs-an-seg button.on{background:#2563eb;border-color:#2563eb;color:#fff}' +
      '.cs-an-custom{display:flex;gap:6px;align-items:center;flex-wrap:wrap;font-size:12.5px;color:var(--text-secondary)}' +
      '.cs-an-custom input{background:var(--bg-secondary);border:1px solid var(--border);color:var(--text-primary);border-radius:8px;padding:4px 6px;font-size:12.5px}' +
      '.cs-an-filters{display:flex;gap:8px;flex-wrap:wrap;align-items:center}' +
      '.cs-an-filters select{background:var(--bg-secondary);border:1px solid var(--border);color:var(--text-primary);border-radius:8px;padding:5px 8px;font-size:12.5px;max-width:180px}' +
      '.cs-an-tabs{display:flex;gap:6px;flex-wrap:wrap;margin-bottom:12px}' +
      '.cs-an-tabs button{border:1px solid var(--border);background:var(--bg-card);color:var(--text-secondary);padding:8px 14px;border-radius:999px;font-size:13.5px;font-weight:600;cursor:pointer}' +
      '.cs-an-tabs button.on{background:var(--bg-active,#2d3152);color:var(--text-primary);border-color:#2563eb}' +
      '.cs-an-alerts{display:flex;flex-direction:column;gap:8px;margin-bottom:12px}' +
      '.cs-an-alert{border-radius:10px;padding:10px 12px;font-size:13.5px;border:1px solid #f59e0b;background:rgba(245,158,11,.12)}' +
      '.cs-an-alert.bad{border-color:#ef4444;background:rgba(239,68,68,.12)}' +
      '.cs-an-tiles{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin-bottom:14px}' +
      '.cs-an-tile{background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:14px;min-width:0}' +
      '.cs-an-tile .lbl{font-size:12.5px;color:var(--text-secondary);line-height:1.3;min-height:2.6em}' +
      '.cs-an-tile .val{font-size:1.55rem;font-weight:700;margin:6px 0 2px;letter-spacing:-.01em}' +
      '.cs-an-tile .val.empty{font-size:1rem;color:var(--text-muted);font-weight:600}' +
      '.cs-an-tile .cmp{font-size:12px;color:var(--text-secondary)}' +
      '.cs-an-tile .cmp.up{color:#10b981}.cs-an-tile .cmp.down{color:#f59e0b}' +
      '.cs-an-tile .note{font-size:11.5px;color:var(--text-muted);margin-top:6px;line-height:1.35}' +
      '.cs-an-tile .rows{margin-top:8px;border-top:1px solid var(--border);padding-top:6px;display:flex;flex-direction:column;gap:3px}' +
      '.cs-an-tile .rows .r{display:flex;justify-content:space-between;gap:8px;font-size:12px;color:var(--text-secondary)}' +
      '.cs-an-tile .rows .r b{color:var(--text-primary)}' +
      '.cs-an-two{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:12px;margin-bottom:14px}' +
      '.cs-an-card{background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:14px;min-width:0}' +
      '.cs-an-card h3{margin:0 0 8px;font-size:14px;font-weight:700}' +
      '.cs-an-card .sub{font-size:12px;color:var(--text-muted);margin:-4px 0 8px}' +
      '.cs-an-cardhead{display:flex;justify-content:space-between;align-items:center;gap:8px}' +
      '.cs-an-cardhead button{border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-secondary);border-radius:7px;font-size:11.5px;padding:3px 8px;cursor:pointer}' +
      '.cs-an-list{display:flex;flex-direction:column;gap:8px}' +
      '.cs-an-li{display:flex;justify-content:space-between;gap:10px;align-items:center;border-bottom:1px solid var(--border);padding-bottom:8px}' +
      '.cs-an-li:last-child{border-bottom:0;padding-bottom:0}' +
      '.cs-an-li .who{font-size:13.5px;font-weight:600}.cs-an-li .what{font-size:12px;color:var(--text-secondary)}' +
      '.cs-an-li .acts{display:flex;gap:6px;flex-shrink:0}' +
      '.cs-an-li .acts a,.cs-an-li .acts button{border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary);border-radius:8px;font-size:12px;padding:5px 9px;text-decoration:none;cursor:pointer}' +
      '.cs-an-empty{font-size:13px;color:var(--text-muted);padding:8px 0}' +
      '.cs-an-apps{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px}' +
      '.cs-an-app{border:1px solid var(--border);border-radius:10px;padding:10px 12px;background:var(--bg-secondary);text-decoration:none;color:var(--text-primary);display:block}' +
      '.cs-an-app .nm{font-weight:700;font-size:13.5px}.cs-an-app .ln{font-size:12px;color:var(--text-secondary);margin-top:3px}' +
      '.cs-an-app .st{font-size:12px;color:#10b981;margin-top:5px;font-weight:600}.cs-an-app .st.off{color:var(--text-muted)}' +
      '.cs-an-charts{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px;margin-bottom:14px}' +
      '.cs-an-chart svg{display:block;width:100%;height:auto}' +
      '.cs-an-legend{display:flex;gap:12px;flex-wrap:wrap;font-size:12px;color:var(--text-secondary);margin-top:6px}' +
      '.cs-an-legend i{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:5px;vertical-align:middle}' +
      '.cs-an-tbl{width:100%;border-collapse:collapse;font-size:12.5px}' +
      '.cs-an-tbl th,.cs-an-tbl td{text-align:left;padding:4px 6px;border-bottom:1px solid var(--border)}' +
      '.cs-an-tbl th{color:var(--text-secondary);font-weight:600}' +
      '.cs-an-hm{overflow-x:auto}' +
      '.cs-an-hm table{border-collapse:separate;border-spacing:2px;font-size:10.5px;color:var(--text-secondary)}' +
      '.cs-an-hm td.c{width:18px;height:18px;border-radius:3px;text-align:center;color:#fff}' +
      '.cs-an-days{display:flex;gap:8px;flex-wrap:wrap;margin-top:6px;font-size:13px;color:var(--text-secondary)}' +
      '.cs-an-strip{display:flex;gap:14px;flex-wrap:wrap;align-items:center;background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:10px 14px;margin-bottom:12px;cursor:pointer}' +
      '.cs-an-strip .t{font-size:12px;text-transform:uppercase;letter-spacing:.06em;color:var(--text-muted);font-weight:700;margin-right:4px}' +
      '.cs-an-strip .n{display:flex;flex-direction:column;line-height:1.15}' +
      '.cs-an-strip .n b{font-size:15px}.cs-an-strip .n span{font-size:11px;color:var(--text-secondary)}' +
      '.cs-an-strip .go{margin-left:auto;font-size:12px;color:#2563eb;font-weight:600}' +
      '@media (max-width:1024px){.cs-an-tiles{grid-template-columns:repeat(4,minmax(0,1fr))}}' +
      '@media (max-width:900px){.cs-an-two{grid-template-columns:minmax(0,1fr)}.cs-an-charts{grid-template-columns:minmax(0,1fr) minmax(0,1fr)}}' +
      '@media (max-width:640px){.cs-an-tiles{grid-template-columns:repeat(2,minmax(0,1fr))}.cs-an-charts{grid-template-columns:minmax(0,1fr)}.cs-an-apps{grid-template-columns:minmax(0,1fr)}.cs-an-tiles .val{font-size:1.35rem}}';
    document.head.appendChild(st);
  }

  // ── geometry for the SVG charts
  function niceMax(v) {
    if (v <= 4) return 4;
    var p = Math.pow(10, Math.floor(Math.log10(v)));
    var n = v / p;
    var step = n <= 1 ? 1 : n <= 2 ? 2 : n <= 5 ? 5 : 10;
    return step * p;
  }
  function shortDate(s) { return String(s).slice(5); }

  function lineChart(labels, series, limit) {
    var W = 640, H = 180, padL = 34, padR = 10, padT = 12, padB = 26;
    var max = 1;
    series.forEach(function (s) { s.values.forEach(function (v) { if (v > max) max = v; }); });
    if (limit && limit.value > max) max = limit.value;
    max = niceMax(max);
    var n = labels.length;
    var iw = W - padL - padR, ih = H - padT - padB;
    var x = function (i) { return n <= 1 ? padL + iw / 2 : padL + i * iw / (n - 1); };
    var y = function (v) { return padT + ih * (1 - v / max); };
    var out = '<svg viewBox="0 0 ' + W + ' ' + H + '" role="img">';
    for (var g = 0; g <= 2; g++) {
      var gv = max * g / 2;
      out += '<line x1="' + padL + '" x2="' + (W - padR) + '" y1="' + y(gv) + '" y2="' + y(gv) + '" stroke="currentColor" stroke-opacity=".14" stroke-width="1"/>';
      out += '<text x="' + (padL - 6) + '" y="' + (y(gv) + 3.5) + '" text-anchor="end" font-size="10" fill="currentColor" fill-opacity=".55">' + (Math.round(gv * 10) / 10) + '</text>';
    }
    if (limit) {
      out += '<line x1="' + padL + '" x2="' + (W - padR) + '" y1="' + y(limit.value) + '" y2="' + y(limit.value) + '" stroke="#ef4444" stroke-width="1.5" stroke-dasharray="5 4"/>';
      out += '<text x="' + (W - padR) + '" y="' + (y(limit.value) - 4) + '" text-anchor="end" font-size="10" fill="#ef4444">' + esc(limit.label || 'limit') + '</text>';
    }
    series.forEach(function (s) {
      var pts = s.values.map(function (v, i) { return (Math.round(x(i) * 10) / 10) + ',' + (Math.round(y(v) * 10) / 10); }).join(' ');
      out += '<polyline points="' + pts + '" fill="none" stroke="' + (COLORS[s.color] || '#2563eb') + '" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>';
    });
    var ticks = n <= 1 ? [0] : [0, Math.floor((n - 1) / 2), n - 1];
    ticks.forEach(function (i) {
      out += '<text x="' + x(i) + '" y="' + (H - 8) + '" text-anchor="middle" font-size="10" fill="currentColor" fill-opacity=".55">' + esc(shortDate(labels[i] || '')) + '</text>';
    });
    out += '</svg>';
    var leg = '<div class="cs-an-legend">' + series.map(function (s) {
      return '<span><i style="background:' + (COLORS[s.color] || '#2563eb') + '"></i>' + esc(s.name) + '</span>';
    }).join('') + (limit ? '<span><i style="background:#ef4444"></i>' + esc(limit.label || 'limit') + '</span>' : '') + '</div>';
    return out + leg;
  }

  function tableHtml(head, rows) {
    return '<table class="cs-an-tbl"><thead><tr>' + head.map(function (h) { return '<th>' + esc(h) + '</th>'; }).join('') +
      '</tr></thead><tbody>' + rows.map(function (r) {
        return '<tr>' + r.map(function (c) { return '<td>' + esc(c) + '</td>'; }).join('') + '</tr>';
      }).join('') + '</tbody></table>';
  }

  // ── chart renderers (each returns the inner HTML of its card body)
  function chartGrowth(d, asTable) {
    var c = d.charts.growth;
    if (asTable) {
      var head = ['Day'].concat(c.series.map(function (s) { return s.name; }));
      var rows = c.labels.map(function (l, i) {
        return [l].concat(c.series.map(function (s) { return s.values[i] || 0; }));
      });
      return tableHtml(head, rows);
    }
    var max = 0;
    c.series.forEach(function (s) { s.values.forEach(function (v) { if (v > max) max = v; }); });
    if (!max) return '<div class="cs-an-empty">No new contacts, deals won or bookings in this range yet.</div>';
    return lineChart(c.labels, c.series, null);
  }
  function chartFunnel(d, asTable) {
    var c = d.charts.funnel;
    if (!c.stages || !c.stages.length) return '<div class="cs-an-empty">' + esc(c.note || 'No pipeline stages yet') + '</div>';
    if (asTable) {
      return tableHtml(['Stage', 'Deals', 'Moved on'], c.stages.map(function (s) {
        return [s.name, s.count, s.share === null || s.share === undefined ? '—' : s.share + '%'];
      }));
    }
    var max = 1;
    c.stages.forEach(function (s) { if (s.count > max) max = s.count; });
    return '<div class="cs-an-list">' + c.stages.map(function (s) {
      var w = Math.max(2, Math.round(s.count / max * 100));
      return '<div><div style="display:flex;justify-content:space-between;font-size:12.5px"><b>' + esc(s.name) + '</b><span>' + s.count +
        (s.share === null || s.share === undefined ? '' : ' · ' + s.share + '% moved on') + '</span></div>' +
        '<div style="background:var(--bg-secondary);border-radius:5px;height:10px;margin-top:3px"><div style="width:' + w + '%;height:10px;border-radius:5px;background:#2563eb"></div></div></div>';
    }).join('') + '</div>';
  }
  function chartMoney(d, asTable) {
    var c = d.charts.money;
    if (asTable) {
      return tableHtml(['Source', 'Revenue'], c.rows.map(function (r) { return [r.name, r.display]; }));
    }
    var max = 1;
    c.rows.forEach(function (r) { if (r.value > max) max = r.value; });
    return '<div class="cs-an-list">' + c.rows.map(function (r) {
      var w = r.value > 0 ? Math.max(2, Math.round(r.value / max * 100)) : 0;
      return '<div><div style="display:flex;justify-content:space-between;font-size:12.5px"><b>' + esc(r.name) + '</b><span>' + esc(r.display) + '</span></div>' +
        '<div style="background:var(--bg-secondary);border-radius:5px;height:10px;margin-top:3px"><div style="width:' + w + '%;height:10px;border-radius:5px;background:#10b981"></div></div></div>';
    }).join('') + '</div>' + (c.total_cents === 0 ? '<div class="cs-an-empty">No won deal has been credited yet — every row is a real zero.</div>' : '');
  }
  function chartTemperature(d, asTable) {
    var bands = d.charts.temperature || [];
    var total = bands.reduce(function (a, b) { return a + (b.value || 0); }, 0);
    if (asTable) return tableHtml(['Band', 'Contacts'], bands.map(function (b) { return [b.name, b.value]; }));
    if (!total) return '<div class="cs-an-empty">Shows once lead scoring runs on contacts.</div>';
    var cols = ['#ef4444', '#f59e0b', '#60a5fa', '#93c5fd'];
    var segs = bands.map(function (b, i) {
      var w = b.value / total * 100;
      if (w <= 0) return '';
      return '<div style="width:' + w + '%;background:' + cols[i] + ';height:26px;display:flex;align-items:center;justify-content:center;font-size:11px;color:#fff;overflow:hidden">' + (w > 9 ? b.value : '') + '</div>';
    }).join('');
    var leg = '<div class="cs-an-legend">' + bands.map(function (b, i) {
      return '<span><i style="background:' + cols[i] + '"></i>' + esc(b.name) + ' · ' + b.value + '</span>';
    }).join('') + '</div>';
    return '<div style="display:flex;border-radius:6px;overflow:hidden;background:var(--bg-secondary)">' + segs + '</div>' + leg;
  }
  function chartBusy(d, asTable) {
    var c = d.charts.busy_hours;
    var hours = [];
    for (var h = 0; h < 24; h++) hours.push(h);
    if (asTable) {
      var rows = [];
      c.days.forEach(function (dn, di) {
        c.grid[di].forEach(function (v, hi) { if (v > 0) rows.push([dn, (hi < 10 ? '0' : '') + hi + ':00', v]); });
      });
      if (!rows.length) return '<div class="cs-an-empty">No activity recorded in this range yet.</div>';
      return tableHtml(['Day', 'Hour', 'Count'], rows);
    }
    if (!c.max) return '<div class="cs-an-empty">No activity recorded in this range yet.</div>';
    var out = '<div class="cs-an-hm"><table><tr><td></td>';
    hours.forEach(function (h) { out += '<td>' + (h % 3 === 0 ? h : '') + '</td>'; });
    out += '</tr>';
    c.days.forEach(function (dn, di) {
      out += '<tr><td>' + esc(dn) + '</td>';
      c.grid[di].forEach(function (v) {
        var a = v > 0 ? (0.15 + 0.85 * v / c.max) : 0;
        var bg = v > 0 ? 'rgba(37,99,235,' + (Math.round(a * 100) / 100) + ')' : 'var(--bg-secondary)';
        out += '<td class="c" style="background:' + bg + '" title="' + esc(dn + ' ' + v) + '"></td>';
      });
      out += '</tr>';
    });
    out += '</table></div><div class="cs-an-sub" style="margin-top:6px">' + esc(c.note || '') + '</div>';
    return out;
  }
  function chartEmailHealth(d, asTable) {
    var c = d.charts.email_health;
    if (asTable) {
      return tableHtml(['Day', 'Bounce %', 'Complaint %', 'Bounce limit %', 'Complaint limit %'],
        c.labels.map(function (l, i) {
          return [l, c.bounce_pct[i] || 0, c.complaint_pct[i] || 0, c.limit_bounce_pct, c.limit_complaint_pct];
        }));
    }
    var any = c.bounce_pct.some(function (v) { return v > 0; });
    if (!any) return '<div class="cs-an-empty">No bounces recorded in this range — the line sits at zero under the 5% safe limit.</div>' +
      lineChart(c.labels, [{ name: 'Bounce %', color: 'orange', values: c.bounce_pct }], { value: c.limit_bounce_pct, label: 'Safe limit 5%' });
    return lineChart(c.labels, [{ name: 'Bounce %', color: 'orange', values: c.bounce_pct }], { value: c.limit_bounce_pct, label: 'Safe limit 5%' }) +
      '<div class="cs-an-sub">' + esc(c.note || '') + '</div>';
  }

  // ── tiles
  function tileHtml(t) {
    if (!t) return '';
    if (t.empty) {
      return '<div class="cs-an-tile"><div class="lbl">' + esc(t.label) + '</div>' +
        '<div class="val empty">—</div><div class="note">' + esc(t.note || '') + '</div></div>';
    }
    var cls = '';
    var arrow = '';
    if (t.delta_pct !== null && t.delta_pct !== undefined) {
      if (t.delta_pct > 0) { cls = 'up'; arrow = '▲ '; }
      else if (t.delta_pct < 0) { cls = 'down'; arrow = '▼ '; }
    }
    var rows = (t.rows || []).map(function (r) {
      var v = (r.display !== undefined && r.display !== null) ? r.display : r.value;
      return '<div class="r"><span>' + esc(r.name) + '</span><b>' + esc(v) + '</b></div>';
    }).join('');
    return '<div class="cs-an-tile"><div class="lbl">' + esc(t.label) + '</div>' +
      '<div class="val">' + esc(t.display) + '</div>' +
      (t.compare ? '<div class="cmp ' + cls + '">' + arrow + esc(t.compare) + '</div>' : '') +
      (t.note ? '<div class="note">' + esc(t.note) + '</div>' : '') +
      (rows ? '<div class="rows">' + rows + '</div>' : '') + '</div>';
  }
  function tilesHtml(list) {
    if (!list || !list.length) return '';
    return '<div class="cs-an-tiles">' + list.map(tileHtml).join('') + '</div>';
  }

  // ── contact today, app cards, alerts
  function contactTodayHtml(d) {
    var ct = d.contact_today || {};
    var hot = ct.hot_leads || [];
    var wait = ct.replies_waiting || [];
    var h = '<div class="cs-an-card"><div class="cs-an-cardhead"><h3>Contact today</h3></div>';
    h += '<div class="sub">Top Hot leads and the replies still waiting for an answer</div>';
    if (hot.length) {
      h += '<div class="cs-an-list">' + hot.map(function (l) {
        var call = l.phone ? '<a href="tel:' + esc(l.phone) + '">Call</a>' : '';
        return '<div class="cs-an-li"><div><div class="who">' + esc(l.name) + '</div><div class="what">Hot lead' +
          (l.score !== null && l.score !== undefined ? ' · score ' + esc(l.score) : '') + '</div></div>' +
          '<div class="acts">' + call + '<button onclick="csAnReply()">Reply</button></div></div>';
      }).join('') + '</div>';
    } else {
      h += '<div class="cs-an-empty">' + esc(ct.hot_note || 'No Hot leads to call yet.') + '</div>';
    }
    h += '<div style="height:10px"></div>';
    if (wait.length) {
      h += '<div class="cs-an-list">' + wait.map(function (r) {
        var call = r.phone ? '<a href="tel:' + esc(r.phone) + '">Call</a>' : '';
        return '<div class="cs-an-li"><div><div class="who">' + esc(r.from) + '</div><div class="what">' +
          esc(r.subject || 'Reply waiting') + ' · ' + esc(r.at) + '</div></div>' +
          '<div class="acts">' + call + '<button onclick="csAnReply()">Reply</button></div></div>';
      }).join('') + '</div>';
    } else {
      h += '<div class="cs-an-empty">' + esc(ct.replies_note || 'No replies waiting.') + '</div>';
    }
    return h + '</div>';
  }

  function appCardsHtml(d) {
    var cards = d.app_cards || [];
    if (!cards.length) return '';
    var h = '<div class="cs-an-card"><div class="cs-an-cardhead"><h3>The other apps</h3></div>' +
      '<div class="sub">Read-only cards — each one opens that app</div><div class="cs-an-apps">';
    cards.forEach(function (c) {
      var st = '';
      if (c.state === 'connected') {
        st = c.stat ? '<div class="st">' + esc(c.stat.value) + ' ' + esc(c.stat.label) + '</div>' : '<div class="st">Connected</div>';
      } else {
        st = '<div class="st off">Not connected yet — open to start free</div>';
      }
      var url = c.signup_url || c.url || '#';
      h += '<a class="cs-an-app" href="' + esc(url) + '" target="_blank" rel="noopener"><div class="nm">' + esc(c.name) + '</div>' +
        '<div class="ln">' + esc(c.line || '') + '</div>' + st + '</a>';
    });
    return h + '</div></div>';
  }

  function alertsHtml(d) {
    var a = d.alerts || [];
    if (!a.length) return '';
    return '<div class="cs-an-alerts">' + a.map(function (x) {
      return '<div class="cs-an-alert ' + esc(x.level || '') + '">' + esc(x.text) + '</div>';
    }).join('') + '</div>';
  }

  // ── charts section per tab
  var TAB_CHARTS = {
    home: [
      { key: 'growth', title: 'Growth trend', sub: 'New contacts, deals won, bookings by day', fn: chartGrowth },
      { key: 'funnel', title: 'Pipeline funnel', sub: 'Deals per stage and the share that moves on', fn: chartFunnel }
    ],
    people: [
      { key: 'temperature', title: 'Lead temperature', sub: 'One bar split into Hot, Warm, Cool and Cold', fn: chartTemperature }
    ],
    sell: [
      { key: 'funnel', title: 'Pipeline funnel', sub: 'Deals per stage and the share that moves on', fn: chartFunnel },
      { key: 'money', title: 'Where the money came from', sub: 'Credited sale revenue by campaign', fn: chartMoney }
    ],
    market: [
      { key: 'email_health', title: 'Email health', sub: 'Daily bounce rate against the safe limit', fn: chartEmailHealth },
      { key: 'busy_hours', title: 'Busy hours', sub: 'Day by hour heatmap', fn: chartBusy }
    ],
    automate: []
  };

  function chartCard(d, def) {
    var asTable = !!AN.table[def.key];
    var body;
    try { body = def.fn(d, asTable); } catch (e) { body = '<div class="cs-an-empty">This chart could not be drawn.</div>'; }
    return '<div class="cs-an-card cs-an-chart" id="csAnChart-' + def.key + '">' +
      '<div class="cs-an-cardhead"><div><h3>' + esc(def.title) + '</h3><div class="sub">' + esc(def.sub || '') + '</div></div>' +
      '<button onclick="csAnToggleTable(\'' + def.key + '\')">' + (asTable ? 'Chart view' : 'Table view') + '</button></div>' +
      body + '</div>';
  }

  function chartsHtml(d) {
    var defs = TAB_CHARTS[AN.tab] || [];
    if (!defs.length) return '';
    return '<div class="cs-an-charts">' + defs.map(function (def) { return chartCard(d, def); }).join('') + '</div>';
  }

  // ── controls
  function rangeLabel(d) {
    var r = d.range;
    if (r.from === r.to) return r.from + ' (' + r.timezone + ')';
    return r.from + ' to ' + r.to + ' (' + r.timezone + ')';
  }

  function controlsHtml(d) {
    var av = (d.filters && d.filters.available) || {};
    var h = '<div class="cs-an-head"><div><h2>Analytics</h2><span class="cs-an-sub">' +
      esc(d.account.name || '') + ' · ' + esc(rangeLabel(d)) + ' · compared with ' +
      esc(d.range.prev_from) + ' to ' + esc(d.range.prev_to) + '</span></div>' +
      '<div><button class="btn btn-secondary btn-sm" onclick="switchTab(\'my-widgets\')">My widgets</button></div></div>';

    h += '<div class="cs-an-bar"><div class="cs-an-seg" role="group" aria-label="Date range">';
    PRESETS.forEach(function (p) {
      h += '<button class="' + (AN.preset === p.id ? 'on' : '') + '" onclick="csAnSetPreset(\'' + p.id + '\')">' + esc(p.label) + '</button>';
    });
    h += '</div>';
    if (AN.preset === 'custom') {
      h += '<div class="cs-an-custom">From <input type="date" id="csAnFrom" value="' + esc(AN.from || d.range.from) + '"> to ' +
        '<input type="date" id="csAnTo" value="' + esc(AN.to || d.range.to) + '"> ' +
        '<button class="btn btn-secondary btn-sm" onclick="csAnApplyCustom()">Apply</button></div>';
    }
    h += '<div class="cs-an-filters">';
    var pipes = av.pipelines || [];
    if (pipes.length > 1) {
      h += '<select aria-label="Pipeline" onchange="csAnSetFilter(\'pipeline\', this.value)"><option value="">All pipelines</option>' +
        pipes.map(function (p) {
          return '<option value="' + esc(p.id) + '"' + (AN.pipeline === p.id ? ' selected' : '') + '>' + esc(p.name) + '</option>';
        }).join('') + '</select>';
    }
    var mems = av.members || [];
    if (mems.length > 1) {
      h += '<select aria-label="Team member" onchange="csAnSetFilter(\'member\', this.value)"><option value="">All team members</option>' +
        mems.map(function (m) {
          return '<option value="' + esc(m.id) + '"' + (AN.member === m.id ? ' selected' : '') + '>' + esc(m.name) + '</option>';
        }).join('') + '</select>';
    }
    var srcs = av.sources || [];
    if (srcs.length > 0) {
      h += '<select aria-label="Source or campaign" onchange="csAnSetFilter(\'source\', this.value)"><option value="">All sources</option>' +
        srcs.map(function (s) {
          return '<option value="' + esc(s) + '"' + (AN.source === s ? ' selected' : '') + '>' + esc(s) + '</option>';
        }).join('') + '</select>';
    }
    h += '<button class="btn btn-ghost btn-sm" onclick="csAnReset()">Reset</button>';
    h += '</div></div>';

    h += '<div class="cs-an-tabs" role="tablist">' + GROUPS.map(function (g) {
      return '<button role="tab" aria-selected="' + (AN.tab === g.id) + '" class="' + (AN.tab === g.id ? 'on' : '') +
        '" onclick="csAnSetTab(\'' + g.id + '\')">' + esc(g.label) + '</button>';
    }).join('') + '</div>';
    return h;
  }

  function bodyHtml(d) {
    var out = alertsHtml(d);
    var tiles = (d.tiles && d.tiles[AN.tab]) || [];
    out += tilesHtml(tiles);
    if (AN.tab === 'home') {
      out += '<div class="cs-an-two">' + contactTodayHtml(d) +
        '<div class="cs-an-card cs-an-chart" id="csAnChart-growth-home">' +
        '<div class="cs-an-cardhead"><div><h3>Growth trend</h3><div class="sub">New contacts, deals won, bookings by day</div></div>' +
        '<button onclick="csAnToggleTable(\'growth\')">' + (AN.table.growth ? 'Chart view' : 'Table view') + '</button></div>' +
        chartGrowth(d, !!AN.table.growth) +
        '<div class="sub" style="margin-top:6px">' + esc((d.charts.growth || {}).note || '') + '</div></div></div>';
      out += '<div class="cs-an-two"><div class="cs-an-card cs-an-chart" id="csAnChart-funnel-home">' +
        '<div class="cs-an-cardhead"><div><h3>Pipeline funnel</h3><div class="sub">Deals per stage and the share that moves on</div></div>' +
        '<button onclick="csAnToggleTable(\'funnel\')">' + (AN.table.funnel ? 'Chart view' : 'Table view') + '</button></div>' +
        chartFunnel(d, !!AN.table.funnel) + '</div>' + appCardsHtml(d) + '</div>';
    } else {
      out += chartsHtml(d);
    }
    return out;
  }

  function render() {
    injectStyle();
    var wrap = document.getElementById('csAnWrap');
    if (!wrap) return;
    if (AN.loading && !AN.data) {
      wrap.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading analytics...</div>';
      return;
    }
    if (AN.err) {
      wrap.innerHTML = '<div class="cs-an"><div class="cs-an-card"><h3>Analytics</h3><p style="color:var(--text-secondary)">' +
        esc(AN.err) + '</p><button class="btn btn-secondary btn-sm" onclick="csAnLoad()">Try again</button></div></div>';
      return;
    }
    var d = AN.data;
    if (!d) return;
    wrap.innerHTML = '<div class="cs-an">' + controlsHtml(d) + '<div id="csAnBody">' + bodyHtml(d) + '</div></div>';
  }

  function renderBody() {
    var el = document.getElementById('csAnBody');
    if (!el || !AN.data) { render(); return; }
    el.innerHTML = bodyHtml(AN.data);
    // repaint the group tab state
    var tabs = document.querySelectorAll('.cs-an-tabs button');
    tabs.forEach(function (b) {
      var on = b.getAttribute('onclick') && b.getAttribute('onclick').indexOf("'" + AN.tab + "'") >= 0;
      b.classList.toggle('on', !!on);
      b.setAttribute('aria-selected', on ? 'true' : 'false');
    });
  }

  // ── API
  function queryString() {
    var q = 'preset=' + encodeURIComponent(AN.preset);
    if (AN.preset === 'custom') {
      q += '&from=' + encodeURIComponent(AN.from) + '&to=' + encodeURIComponent(AN.to);
    }
    if (AN.pipeline) q += '&pipeline=' + encodeURIComponent(AN.pipeline);
    if (AN.member) q += '&member=' + encodeURIComponent(AN.member);
    if (AN.source) q += '&source=' + encodeURIComponent(AN.source);
    return q;
  }

  window.csAnLoad = async function () {
    AN.loading = true;
    AN.err = null;
    render();
    try {
      var d = await API.get('/analytics/home?' + queryString());
      AN.data = d;
      AN.loading = false;
      render();
    } catch (e) {
      AN.loading = false;
      AN.data = null;
      AN.err = 'Analytics could not be loaded just now. Please try again in a moment.';
      render();
    }
  };

  window.csAnSetTab = function (tab) {
    AN.tab = tab;
    saveState();
    renderBody();
    try { const mc = document.getElementById('mainContent'); if (mc) mc.scrollTop = 0; } catch (_) {}
  };
  window.csAnSetPreset = function (p) {
    AN.preset = p;
    if (p !== 'custom') { AN.from = ''; AN.to = ''; }
    saveState();
    csAnLoad();
  };
  window.csAnApplyCustom = function () {
    var f = document.getElementById('csAnFrom');
    var t = document.getElementById('csAnTo');
    if (!f || !t || !f.value || !t.value) return;
    AN.from = f.value;
    AN.to = t.value;
    saveState();
    csAnLoad();
  };
  window.csAnSetFilter = function (k, v) {
    AN[k] = v || '';
    saveState();
    csAnLoad();
  };
  window.csAnReset = function () {
    AN.preset = '30d';
    AN.from = '';
    AN.to = '';
    AN.pipeline = '';
    AN.member = '';
    AN.source = '';
    saveState();
    csAnLoad();
  };
  window.csAnToggleTable = function (key) {
    AN.table[key] = !AN.table[key];
    render();
  };
  window.csAnReply = function () {
    // Reply opens the shared inbox where the conversation lives.
    if (typeof switchTab === 'function') switchTab('inbox');
  };

  // ── register: this module IS the dashboard (first screen after login). The old dashboard is
  //    kept one tap away under "My widgets".
  if (typeof TAB_RENDERERS !== 'undefined') {
    var OLD_RENDER = TAB_RENDERERS['dashboard'];
    var OLD_LOADER = TAB_LOADERS['dashboard'];
    if (OLD_RENDER) {
      TAB_RENDERERS['my-widgets'] = function () {
        return '<div class="cs-an" style="margin-bottom:10px"><button class="btn btn-secondary btn-sm" onclick="switchTab(\'dashboard\')">← Back to analytics</button></div>' +
          OLD_RENDER();
      };
    }
    if (OLD_LOADER) TAB_LOADERS['my-widgets'] = OLD_LOADER;
    TAB_RENDERERS['dashboard'] = function () {
      return '<div id="csAnWrap"><div class="loading-wrap"><div class="spinner"></div> Loading analytics...</div></div>';
    };
    TAB_LOADERS['dashboard'] = function () { return window.csAnLoad(); };
  }

  // ── MODULE STRIPS: three or four numbers at the top of every module page, linking to its group tab.
  var STRIP_FOR = {
    contacts: 'contacts', duplicates: 'contacts', industries: 'contacts',
    inbox: 'inbox', 'inbox-mail': 'inbox', tasks: 'tasks',
    deals: 'deals', projects: 'deals', quotes: 'deals',
    products: 'products', subscriptions: 'products', sponsorships: 'products',
    bookings: 'bookings', calendar: 'bookings', 'booking': 'bookings',
    tickets: 'tickets',
    campaigns: 'campaigns', 'win-back': 'growth', growth: 'growth',
    'tracked-links': 'tracked_links',
    automation: 'automation', workflows: 'automation',
    agent: 'agent', approvals: 'agent', 'agent-drafts': 'agent'
  };
  var STRIP_TAB_OF_GROUP = { home: 'home', people: 'people', sell: 'sell', market: 'market', automate: 'automate' };
  var stripsCache = null;

  window.csAnalyticsStrip = function (tabId) {
    if (!tabId || tabId === 'dashboard' || tabId === 'my-widgets') return;
    var key = STRIP_FOR[tabId];
    if (!key) return;
    var container = document.getElementById('tabPanels');
    if (!container) return;
    var host = document.createElement('div');
    host.id = 'csAnStripHost';
    container.insertBefore(host, container.firstChild);
    function paint() {
      if (!stripsCache || !stripsCache[key]) return;
      var s = stripsCache[key];
      host.innerHTML = '<div class="cs-an-strip" role="link" tabindex="0" onclick="csAnOpenGroupTab(\'' + esc(s.group) + '\')">' +
        '<span class="t">' + esc(s.title) + '</span>' +
        (s.items || []).map(function (it) {
          return '<span class="n"><b>' + esc(it.value) + '</b><span>' + esc(it.label) + '</span></span>';
        }).join('') +
        '<span class="go">Open ' + esc((s.group || '').charAt(0).toUpperCase() + (s.group || '').slice(1)) + ' analytics →</span></div>';
    }
    if (stripsCache) { paint(); return; }
    API.get('/analytics/strips').then(function (res) {
      stripsCache = (res && res.strips) || {};
      paint();
    }).catch(function () { /* a strip that cannot load simply does not paint */ });
  };

  window.csAnOpenGroupTab = function (group) {
    if (typeof switchTab === 'function') switchTab('dashboard');
    AN.tab = STRIP_TAB_OF_GROUP[group] || 'home';
    saveState();
    if (AN.data) renderBody();
    else if (window.csAnLoad) window.csAnLoad();
  };

  // an exposed helper so the admin console's "My account" can open the HOME tab every time.
  window.csAnShowHome = function () {
    AN.tab = 'home';
    saveState();
  };
})();
