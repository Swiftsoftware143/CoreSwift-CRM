/* CoreSwift ADMIN console module: configuration
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */





// ========== SITE CONFIG ==========
let SITE_CONFIG = null;

async function loadSiteConfig() {
  try {
    SITE_CONFIG = await API.get('/admin/site');
    renderSiteConfigForm();
  } catch(e) {
    var siteConfigEl = document.getElementById('siteConfigForm');
    if (!siteConfigEl) return;   // a tab switch replaced the pane; the null write threw here
    siteConfigEl.innerHTML =
      '<div class="card" style="text-align:center;padding:40px"><p style="color:var(--error)">Failed to load site config: '+escapeHtml(e.message)+'</p>'+
      '<button class="btn btn-secondary btn-sm" onclick="loadSiteConfig()">Retry</button></div>';
  }
}

function renderSiteConfigForm() {
  const s = SITE_CONFIG || {};
  const input = (key, label, desc, type, placeholder) => {
    const val = s[key] || '';
    return '<div class="config-item"><div class="config-info"><div class="config-label">'+label+'</div><div class="config-desc">'+desc+'</div></div>'+
      (type==='textarea'
        ? '<textarea id="cfg_'+key+'" style="width:400px;min-height:80px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary);font-family:inherit;resize:vertical" placeholder="'+escapeHtml(placeholder||'')+'">'+escapeHtml(val)+'</textarea>'
        : '<input id="cfg_'+key+'" type="'+type+'" value="'+escapeHtmlAttr(val)+'" placeholder="'+escapeHtml(placeholder||'')+'" style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">')+
      '</div>';
  };
  const toggle = (key, label, desc) =>
    '<div class="config-item"><div class="config-info"><div class="config-label">'+label+'</div><div class="config-desc">'+desc+'</div></div><label class="toggle"><input id="cfg_'+key+'" type="checkbox"'+ (s[key] ? ' checked' : '') +'><span class="toggle-slider"></span></label></div>';

  let html = '';

  // SEO Section
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">🌐 SEO &amp; Meta</div><div class="card-body"><div class="config-list">';
  html += toggle('enable_signups', 'Enable Signups', 'Allow new users to register');
  html += toggle('maintenance_mode', 'Maintenance Mode', 'Put the platform in maintenance mode');
  html += input('title', 'Page Title', 'Browser tab title (50-60 chars)', 'text', 'CoreSwift CRM | Smart CRM');
  html += input('description', 'Meta Description', 'Search snippet (150-160 chars)', 'text', 'All-in-one CRM platform...');
  html += input('keywords', 'Meta Keywords', 'Comma-separated keywords', 'text', 'CRM, sales, pipeline...');
  html += input('og_title', 'OG Title', 'Open Graph / social share title', 'text', 'CoreSwift CRM — All-in-One Platform');
  html += input('og_description', 'OG Description', 'Open Graph / social share description', 'text', 'Automated follow-ups...');
  html += input('og_image_url', 'OG Image URL', 'Full URL to social share image (1200x630px)', 'text', 'https://coreswiftcrm.com/og.png');
  html += input('favicon_url', 'Favicon URL', 'Browser tab icon URL', 'text', 'https://coreswiftcrm.com/favicon.ico');
  html += input('canonical_url', 'Canonical URL', 'Preferred URL for search engines', 'text', 'https://coreswiftcrm.com');
  html += '</div></div></div>';

  // Analytics
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📊 Analytics &amp; Tracking</div><div class="card-body"><div class="config-list">';
  html += input('ga_id', 'Google Analytics ID', 'e.g. G-XXXXXXXXXX or UA-XXXXX-X', 'text', 'G-XXXXXXXXXX');
  html += input('gtm_id', 'Google Tag Manager ID', 'e.g. GTM-XXXXXXX', 'text', 'GTM-XXXXXXX');
  html += input('head_scripts', 'Head Scripts', 'Custom scripts in <head> (one per line)', 'textarea', '<scr' + 'ipt>...</scr' + 'ipt>');
  html += input('body_scripts', 'Body Scripts', 'Custom scripts before </body>', 'textarea', '<scr' + 'ipt>...</scr' + 'ipt>');
  html += '</div></div></div>';

  // Homepage
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">🏠 Homepage Content</div><div class="card-body"><div class="config-list">';
  const hp = s.homepage || {};
  html += '<div class="config-item"><div class="config-info"><div class="config-label">Headline</div><div class="config-desc">Main hero headline on the marketing page</div></div>'+
    '<input id="cfg_homepage_headline" type="text" value="'+escapeHtmlAttr(hp.headline||'')+'" placeholder="The CRM That Works While You Sleep" style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>';
  html += '<div class="config-item"><div class="config-info"><div class="config-label">Sub-headline</div><div class="config-desc">Supporting text below the main headline</div></div>'+
    '<input id="cfg_homepage_subheadline" type="text" value="'+escapeHtmlAttr(hp.subheadline||'')+'" placeholder="Automated follow-ups, smart pipelines..." style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>';
  html += '</div></div></div>';

  // Legal Pages
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📜 Legal Pages</div><div class="card-body"><div class="config-list">';
  html += input('legal_tos', 'Terms of Service', 'Full ToS content (HTML allowed)', 'textarea', '<h2>Terms of Service</h2>...');
  html += input('legal_privacy', 'Privacy Policy', 'Full privacy policy content (HTML allowed)', 'textarea', '<h2>Privacy Policy</h2>...');
  html += input('legal_refunds', 'Refund &amp; Cancellation Policy', 'Full refunds policy content (HTML allowed)', 'textarea', '<h2>Refund Policy</h2>...');
  html += '</div></div></div>';

  // Schema.org
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📋 Schema.org JSON-LD</div><div class="card-body"><div class="config-list">';
  html += input('schema_json', 'JSON-LD Schema', 'Structured data for search engines (valid JSON)', 'textarea', '{"@context":"https://schema.org"...}');
  html += '</div></div></div>';

  // Rate Limiting + Session
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">⚙️ Platform Settings</div><div class="card-body"><div class="config-list">';
  html += input('rate_limit', 'Rate Limit', 'Requests per minute per user', 'number', '60');
  html += input('session_timeout', 'Session Timeout (min)', 'Auto-logout after inactivity', 'number', '30');
  html += '</div></div></div>';

  html += '<br><button class="btn btn-primary" onclick="saveSiteConfig()">💾 Save Site Configuration</button> ';
  html += '<button class="btn btn-secondary" onclick="loadSiteConfig()">🔄 Reload</button>';
  html += '<p style="color:var(--text-secondary,#9ca3af);font-size:.82rem;margin-top:12px">Saving stores the settings row. The public marketing page and the legal pages are static files served by nginx; they are materialized on the host by the site applier within 5 minutes — this request does not rewrite them.</p>';

  var siteConfigEl = document.getElementById('siteConfigForm');
  if (!siteConfigEl) return;   // the pane may be gone (kanban t_518c3f39)
  siteConfigEl.innerHTML = html;
}

async function saveSiteConfig() {
  const getVal = (id) => {
    const el = document.getElementById(id);
    if (!el) return '';
    if (el.type === 'checkbox') return el.checked;
    return el.value;
  };

  const payload = {
    title: getVal('cfg_title'),
    description: getVal('cfg_description'),
    keywords: getVal('cfg_keywords'),
    og_title: getVal('cfg_og_title'),
    og_description: getVal('cfg_og_description'),
    og_image_url: getVal('cfg_og_image_url'),
    favicon_url: getVal('cfg_favicon_url'),
    canonical_url: getVal('cfg_canonical_url'),
    ga_id: getVal('cfg_ga_id'),
    gtm_id: getVal('cfg_gtm_id'),
    head_scripts: getVal('cfg_head_scripts'),
    body_scripts: getVal('cfg_body_scripts'),
    homepage: {
      headline: getVal('cfg_homepage_headline'),
      subheadline: getVal('cfg_homepage_subheadline')
    },
    legal_tos: getVal('cfg_legal_tos'),
    legal_privacy: getVal('cfg_legal_privacy'),
    legal_refunds: getVal('cfg_legal_refunds'),
    schema_json: getVal('cfg_schema_json'),
    enable_signups: getVal('cfg_enable_signups'),
    maintenance_mode: getVal('cfg_maintenance_mode'),
    rate_limit: parseInt(getVal('cfg_rate_limit')) || 60,
    session_timeout: parseInt(getVal('cfg_session_timeout')) || 30
  };

  try {
    const res = await API.put('/admin/site', payload);
    // The save is the DB row. The static marketing/legal pages are materialized on the HOST by
    // /opt/swift/bin/cs-site-apply.sh (this service runs in a container with no mount for them), so
    // the honest copy names that hop + its window instead of claiming this request rewrote them
    // (kanban t_95402255; the ADASwift convention from t_1f427190).
    const sp = (res && res.static_pages) || null;
    toast(sp
      ? 'Site settings saved. The static pages are materialized on the host by ' + sp.writer + ' - allow up to ' + (sp.within_minutes || 5) + ' minutes.'
      : 'Site configuration saved.', 'success');
    SITE_CONFIG = { ...SITE_CONFIG, ...payload };
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}
TAB_RENDERERS['configuration'] = () => {
    let html = pageHeader('Site Configuration', 'SEO, analytics, legal pages, and homepage settings') +
    '<div id="siteConfigForm" style="max-width:900px"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading site settings...</div></div>';
    loadSiteConfig();
    return html;
  };
