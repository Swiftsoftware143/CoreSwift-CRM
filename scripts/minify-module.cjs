#!/usr/bin/env node
/**
 * minify-module.cjs — regenerate a console module's shipped twin.
 *
 * Every CoreSwift console page loads `/modules/<name>.min.js`; the readable `<name>.js` stays in git.
 * These are CLASSIC scripts sharing one global scope, so minification must keep every top-level name
 * (the default `toplevel:false`) and must not mangle identifiers at all (mangle:false) — a mangled
 * local is safe today and a mangled global silently breaks a sibling file's call tomorrow.
 *
 * Usage: NODE_PATH=/opt/swift/apps/XrideDispatch-Mobile/node_modules \
 *        node scripts/minify-module.cjs www-app/coreswift/modules/tasks.js [more.js ...]
 */
'use strict';
const fs = require('fs');
const path = require('path');
const { minify } = require('terser');

(async () => {
  const files = process.argv.slice(2);
  if (!files.length) { console.error('usage: minify-module.cjs <module.js> [...]'); process.exit(2); }
  for (const f of files) {
    const src = fs.readFileSync(f, 'utf8');
    const out = await minify(src, {
      compress: { defaults: true, drop_debugger: true },
      mangle: false,
      toplevel: false,
      format: { comments: false, ascii_only: true },
    });
    if (!out || typeof out.code !== 'string') { console.error('FAILED', f); process.exit(1); }
    const dst = f.replace(/\.js$/, '.min.js');
    fs.writeFileSync(dst, out.code);
    console.log(`${path.basename(dst)}  ${src.length} B -> ${out.code.length} B`);
  }
})().catch(e => { console.error('FATAL', e); process.exit(1); });
