/* CoreSwift console module: media
 *
 * The MEDIA tab of the LIBRARY (kanban t_0db3e0ed). Account-level images — the branding logo,
 * email images and avatars — stored ONCE per workspace and referenced by one stable public link
 * (/api/public/media/<id>). Replacing an image keeps its id, so every page, email and avatar
 * that uses the link shows the new picture without editing each item.
 *
 * Every action calls the same /api/media-library route the workspace API key and MCP tools reach.
 */
const MEDIA_LIB = {
  assets: [],
  surfaces: {},
  maxBytes: 1400000,
  previews: []
};

const MEDIA_PURPOSES = [
  { id: 'logo', label: 'Logo (branding)' },
  { id: 'email_image', label: 'Email image' },
  { id: 'avatar', label: 'Avatar' },
  { id: 'general', label: 'General' }
];

function mediaPurposeLabel(p) {
  for (var i = 0; i < MEDIA_PURPOSES.length; i++) {
    if (MEDIA_PURPOSES[i].id === p) return MEDIA_PURPOSES[i].label;
  }
  return p || 'General';
}

function mediaBytesLabel(n) {
  var v = Number(n) || 0;
  if (v >= 1024 * 1024) return (v / (1024 * 1024)).toFixed(1) + ' MB';
  if (v >= 1024) return Math.round(v / 1024) + ' KB';
  return v + ' B';
}

function mediaPurposeOptions(selected) {
  return MEDIA_PURPOSES.map(function (p) {
    return '<option value="' + p.id + '"' + (p.id === selected ? ' selected' : '') + '>' + escapeHtml(p.label) + '</option>';
  }).join('');
}

TAB_RENDERERS['media'] = function mediaRenderer() {
  return pageHeader('Media',
      'Account-level images stored once: the branding logo, email images and avatars. Every page, email and avatar references the image\u2019s link \u2014 replace the image and all of them update.',
      '<button class="btn btn-secondary btn-sm" onclick="mediaLoad()">\u21bb Reload</button>') +
    '<div id="mediaUploadCard" style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:16px;margin-bottom:16px">' +
      '<h3 style="margin:0 0 4px;font-size:16px">Upload an image</h3>' +
      '<p style="margin:0 0 10px;color:var(--text-secondary);font-size:13px">PNG, JPEG, GIF or WebP, up to about 1.4 MB. Publish it when its public link should work on pages and in email; unpublished images are drafts only this workspace can preview.</p>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<div><label for="mediaName" style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Name</label>' +
          '<input id="mediaName" type="text" maxlength="120" placeholder="For example: Company logo" style="min-width:220px"></div>' +
        '<div><label for="mediaPurpose" style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Purpose</label>' +
          '<select id="mediaPurpose" aria-label="Purpose">' + mediaPurposeOptions('logo') + '</select></div>' +
        '<div><label for="mediaFile" style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Image file</label>' +
          '<input id="mediaFile" type="file" accept="image/png,image/jpeg,image/gif,image/webp" onchange="mediaPickFile(this)" aria-label="Upload image file"></div>' +
        '<label style="font-size:12px;margin:0 6px 8px"><input type="checkbox" id="mediaPublished" style="width:auto"> Published</label>' +
        '<button type="button" class="btn btn-primary btn-sm" id="mediaUploadBtn" onclick="mediaUpload()">Upload</button>' +
      '</div>' +
      '<div style="margin-top:8px;display:flex;gap:10px;align-items:center">' +
        '<img id="mediaPickPreview" alt="" style="display:none;max-height:64px;max-width:160px;border:1px solid var(--border);border-radius:8px">' +
        '<span id="mediaUploadMsg" style="font-size:12px;color:var(--text-secondary)"></span>' +
      '</div>' +
    '</div>' +
    '<div id="mediaList">Loading\u2026</div>';
};

TAB_LOADERS['media'] = function () { mediaLoad(); };

function mediaRenderList() {
  var host = document.getElementById('mediaList');
  if (!host) return;
  if (!MEDIA_LIB.assets.length) {
    host.innerHTML = '<div class="card" style="padding:24px;color:var(--text-secondary)">No images yet. Upload the account logo, an email image or an avatar above \u2014 each one is stored once and reused everywhere.</div>';
    return;
  }
  var h = '';
  MEDIA_LIB.assets.forEach(function (a) {
    var id = a.id;
    var pubUrl = a.public_url || '';
    var used = [];
    if (a.used_as_logo) used.push('Account logo');
    if (a.used_as_avatar) used.push('Your avatar');
    h += '<div class="media-item" data-media-id="' + escapeHtmlAttr(id) + '" style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:14px;margin-bottom:12px">' +
      '<div style="display:flex;gap:14px;flex-wrap:wrap">' +
        '<div style="flex:0 0 92px;height:92px;display:flex;align-items:center;justify-content:center;background:var(--bg-primary);border:1px solid var(--border);border-radius:10px;overflow:hidden">' +
          '<img data-media-preview="' + escapeHtmlAttr(id) + '" data-version="' + escapeHtmlAttr(String(a.version)) + '" alt="' + escapeHtmlAttr(a.name) + '" style="max-width:90px;max-height:90px;display:block">' +
        '</div>' +
        '<div style="flex:1 1 280px;min-width:260px">' +
          '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end">' +
            '<div><label for="mediaName_' + escapeHtmlAttr(id) + '" style="display:block;font-size:12px;font-weight:600;margin-bottom:3px">Name</label>' +
              '<input id="mediaName_' + escapeHtmlAttr(id) + '" type="text" maxlength="120" value="' + escapeHtmlAttr(a.name) + '" aria-label="Name for ' + escapeHtmlAttr(a.name) + '" style="min-width:190px"></div>' +
            '<div><label for="mediaPurpose_' + escapeHtmlAttr(id) + '" style="display:block;font-size:12px;font-weight:600;margin-bottom:3px">Purpose</label>' +
              '<select id="mediaPurpose_' + escapeHtmlAttr(id) + '" aria-label="Purpose for ' + escapeHtmlAttr(a.name) + '">' + mediaPurposeOptions(a.purpose) + '</select></div>' +
            '<label style="font-size:12px;margin-bottom:8px"><input type="checkbox" id="mediaPub_' + escapeHtmlAttr(id) + '"' + (a.is_published ? ' checked' : '') + ' style="width:auto"> Published</label>' +
            '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaPatch(\'' + escapeHtmlAttr(id) + '\')">Save</button>' +
          '</div>' +
          '<div style="font-size:12px;color:var(--text-secondary);margin-top:6px">' +
            escapeHtml(a.content_type || '') + ' \u00b7 ' + mediaBytesLabel(a.byte_size) +
            (a.width_px && a.height_px ? (' \u00b7 ' + a.width_px + '\u00d7' + a.height_px) : '') +
            ' \u00b7 version ' + a.version + ' \u00b7 ' + escapeHtml(mediaPurposeLabel(a.purpose)) +
            (used.length ? (' \u00b7 <strong>' + escapeHtml(used.join(', ')) + '</strong>') : '') +
          '</div>' +
          '<div style="margin-top:8px;font-size:12px">' +
            (pubUrl
              ? '<label for="mediaUrl_' + escapeHtmlAttr(id) + '" style="font-weight:600">Public link</label> ' +
                '<input id="mediaUrl_' + escapeHtmlAttr(id) + '" type="text" readonly value="' + escapeHtmlAttr(pubUrl) + '" aria-label="Public link for ' + escapeHtmlAttr(a.name) + '" style="min-width:260px;font-size:12px"> ' +
                '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaCopyUrl(\'' + escapeHtmlAttr(id) + '\')">Copy link</button>'
              : '<span style="color:var(--text-secondary)">Draft \u2014 tick Published and Save to get a public link.</span>') +
          '</div>' +
          '<div style="margin-top:10px;display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
            '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaUse(\'' + escapeHtmlAttr(id) + '\',\'branding_logo\')">Use as account logo</button>' +
            '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaUse(\'' + escapeHtmlAttr(id) + '\',\'avatar\')">Use as avatar</button>' +
            '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaUse(\'' + escapeHtmlAttr(id) + '\',\'email_image\')">Use in email</button>' +
            '<input id="mediaReplace_' + escapeHtmlAttr(id) + '" type="file" accept="image/png,image/jpeg,image/gif,image/webp" aria-label="Replacement image file for ' + escapeHtmlAttr(a.name) + '" style="max-width:210px;font-size:12px">' +
            '<button type="button" class="btn btn-secondary btn-sm" onclick="mediaReplace(\'' + escapeHtmlAttr(id) + '\')">Replace image</button>' +
            '<button type="button" class="btn btn-sm" style="color:var(--error)" onclick="mediaDelete(\'' + escapeHtmlAttr(id) + '\')">Delete</button>' +
          '</div>' +
        '</div>' +
      '</div>' +
    '</div>';
  });
  host.innerHTML = h;
  mediaLoadPreviews();
}

// The preview bytes need the console credential, so each thumbnail is fetched once and painted
// from a blob URL. Drafts preview here too; only PUBLISHED images have a public link.
function mediaLoadPreviews() {
  MEDIA_LIB.previews.forEach(function (u) { try { URL.revokeObjectURL(u); } catch (_) {} });
  MEDIA_LIB.previews = [];
  var imgs = document.querySelectorAll('img[data-media-preview]');
  Array.prototype.forEach.call(imgs, function (img) {
    var id = img.getAttribute('data-media-preview');
    var v = img.getAttribute('data-version') || '0';
    var headers = {};
    if (STATE && STATE.token) headers['Authorization'] = 'Bearer ' + STATE.token;
    fetch('/api/media-library/assets/' + id + '/content?v=' + encodeURIComponent(v), { headers: headers })
      .then(function (r) { if (!r.ok) throw new Error('HTTP ' + r.status); return r.blob(); })
      .then(function (blob) {
        var u = URL.createObjectURL(blob);
        MEDIA_LIB.previews.push(u);
        img.src = u;
      })
      .catch(function () { img.alt = (img.alt || '') + ' (preview failed)'; });
  });
}

async function mediaLoad() {
  var host = document.getElementById('mediaList');
  if (!host) return;
  try {
    var data = await API.get('/media-library/assets');
    MEDIA_LIB.assets = data.assets || [];
    MEDIA_LIB.surfaces = data.surfaces || {};
    if (data.max_bytes) MEDIA_LIB.maxBytes = data.max_bytes;
    mediaRenderList();
  } catch (e) {
    host.innerHTML = '<div class="card" style="padding:24px;color:var(--error)">Could not load the media library: ' + escapeHtml(e.message) + '</div>';
  }
}

function mediaPickFile(input) {
  var f = input && input.files && input.files[0];
  var preview = document.getElementById('mediaPickPreview');
  var nameInput = document.getElementById('mediaName');
  if (preview) {
    if (preview._mediaUrl) { try { URL.revokeObjectURL(preview._mediaUrl); } catch (_) {} }
    preview._mediaUrl = null;
    if (f) {
      preview._mediaUrl = URL.createObjectURL(f);
      preview.src = preview._mediaUrl;
      preview.style.display = 'block';
    } else {
      preview.style.display = 'none';
      preview.removeAttribute('src');
    }
  }
  if (f && nameInput && !nameInput.value.trim()) {
    nameInput.value = f.name.replace(/\.[^.]+$/, '').slice(0, 120);
  }
  var msg = document.getElementById('mediaUploadMsg');
  if (msg && f) msg.textContent = '';
}

function mediaFileToBase64(file) {
  return new Promise(function (resolve, reject) {
    var reader = new FileReader();
    reader.onload = function () {
      var s = String(reader.result || '');
      var i = s.indexOf(',');
      resolve(i >= 0 ? s.slice(i + 1) : s);
    };
    reader.onerror = function () { reject(new Error('Could not read that file')); };
    reader.readAsDataURL(file);
  });
}

async function mediaUpload() {
  var fileInput = document.getElementById('mediaFile');
  var nameInput = document.getElementById('mediaName');
  var purposeInput = document.getElementById('mediaPurpose');
  var pubInput = document.getElementById('mediaPublished');
  var msg = document.getElementById('mediaUploadMsg');
  var file = fileInput && fileInput.files && fileInput.files[0];
  var name = nameInput ? nameInput.value.trim() : '';
  if (!file) { toast('Choose an image file first', 'warning'); return; }
  if (!name) { toast('Give the image a name', 'warning'); if (nameInput) nameInput.focus(); return; }
  if (msg) msg.textContent = 'Uploading\u2026';
  try {
    var b64 = await mediaFileToBase64(file);
    var res = await API.post('/media-library/assets', {
      name: name,
      purpose: purposeInput ? purposeInput.value : 'general',
      is_published: !!(pubInput && pubInput.checked),
      data_base64: b64
    });
    if (msg) msg.textContent = (res && res.detail) || 'Image saved.';
    toast('Image saved', 'success');
    if (fileInput) fileInput.value = '';
    if (nameInput) nameInput.value = '';
    if (pubInput) pubInput.checked = false;
    var preview = document.getElementById('mediaPickPreview');
    if (preview) { preview.style.display = 'none'; preview.removeAttribute('src'); }
    await mediaLoad();
  } catch (e) {
    if (msg) msg.textContent = e.message;
    toast(e.message, 'error');
  }
}

async function mediaPatch(id) {
  var nameInput = document.getElementById('mediaName_' + id);
  var purposeInput = document.getElementById('mediaPurpose_' + id);
  var pubInput = document.getElementById('mediaPub_' + id);
  try {
    var res = await API.patch('/media-library/assets/' + id, {
      name: nameInput ? nameInput.value : undefined,
      purpose: purposeInput ? purposeInput.value : undefined,
      is_published: !!(pubInput && pubInput.checked)
    });
    toast((res && res.detail) || 'Image updated', 'success');
    await mediaLoad();
  } catch (e) {
    toast(e.message, 'error');
  }
}

async function mediaReplace(id) {
  var fileInput = document.getElementById('mediaReplace_' + id);
  var file = fileInput && fileInput.files && fileInput.files[0];
  if (!file) { toast('Choose the new image file first', 'warning'); return; }
  try {
    var b64 = await mediaFileToBase64(file);
    var res = await API.put('/media-library/assets/' + id + '/content', { data_base64: b64 });
    toast((res && res.detail) || 'Image replaced', 'success');
    await mediaLoad();
  } catch (e) {
    toast(e.message, 'error');
  }
}

async function mediaUse(id, surface) {
  try {
    var res = await API.post('/media-library/assets/' + id + '/use', { surface: surface });
    toast((res && res.detail) || 'Image linked', 'success');
    await mediaLoad();
  } catch (e) {
    toast(e.message, 'error');
  }
}

function mediaCopyUrl(id) {
  var input = document.getElementById('mediaUrl_' + id);
  var url = input ? input.value : '';
  if (!url) return;
  try {
    navigator.clipboard.writeText(url).then(function () { toast('Link copied', 'success'); }, function () { toast(url, 'info'); });
  } catch (_) { toast(url, 'info'); }
}

async function mediaDelete(id) {
  if (!window.confirm('Delete this image? Any logo or avatar using its link will stop showing it.')) return;
  try {
    var res = await API.del('/media-library/assets/' + id);
    toast((res && res.detail) || 'Image deleted', 'success');
    await mediaLoad();
  } catch (e) {
    toast(e.message, 'error');
  }
}
