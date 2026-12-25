#!/usr/bin/env node
/* Reads a district battlemap page's own JS data (plots, blueprints, town walls) and prints its
 * wall layout as JSON in map coordinates (1 unit = 1 square = 1 m, origin top left).
 *
 *   node extract_layout.js SRC_DIR PAGE    (PAGE: gs, or the data file name: d2, d3, d4, ras, ca, rv, sp)
 *
 * Two page builds are understood:
 *   "gs"       SRC_DIR holds render.js (frame()), plans*.js (const B) and main.js (const P, BP).
 *   district   SRC_DIR holds templates.js (const T), common.js and PAGE.js (const DIST), and
 *              usually shell.html, whose getFloors()/FM() are used when present.
 * Nothing is hard-coded about the layouts: the data is evaluated as it is in the page.
 */
'use strict';
const fs = require('fs'), path = require('path'), vm = require('vm');

const [, , SRC, PAGE] = process.argv;
if (!SRC || !PAGE) {
  console.error('usage: node extract_layout.js SRC_DIR PAGE');
  process.exit(2);
}
const read = f => fs.readFileSync(path.join(SRC, f), 'utf8');
const has = f => fs.existsSync(path.join(SRC, f));

/* Index just past the bracket that closes the one at s[i] (skips strings, templates, comments). */
function matchBracket(s, i) {
  const open = s[i], close = { '[': ']', '{': '}', '(': ')' }[open];
  let depth = 0;
  for (let k = i; k < s.length; k++) {
    const c = s[k];
    if (c === '"' || c === "'" || c === '`') {
      for (k++; k < s.length && s[k] !== c; k++) if (s[k] === '\\') k++;
      continue;
    }
    if (c === '/' && s[k + 1] === '/') { k = s.indexOf('\n', k); if (k < 0) break; continue; }
    if (c === '/' && s[k + 1] === '*') { k = s.indexOf('*/', k) + 1; continue; }
    if (c === open) depth++;
    else if (c === close && --depth === 0) return k + 1;
  }
  throw new Error('unbalanced bracket at ' + i);
}

/* Source text of a top-level declaration such as "const P=[...]" or "function getFloors(...){...}". */
function declaration(src, head) {
  const re = new RegExp('(^|\\n)\\s*' + head.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const m = re.exec(src);
  if (!m) return null;
  const start = m.index + m[1].length;
  let k = start + m[0].length - m[1].length;
  if (head.startsWith('function')) {
    k = matchBracket(src, src.indexOf('(', k));
    return src.slice(start, matchBracket(src, src.indexOf('{', k)));
  }
  // const X = <expr>; -- the expression is an array/object literal or an arrow function.
  while (/\s/.test(src[k])) k++;
  if ('[{'.includes(src[k])) return src.slice(start, matchBracket(src, k)) + ';';
  const end = src.indexOf('\n', k);
  return src.slice(start, end < 0 ? src.length : end);
}

function run(code) {
  const ctx = { console };
  vm.createContext(ctx);
  vm.runInContext(code, ctx, { timeout: 10000 });
  return ctx;
}

// Same as the district pages' shell.html, used only if it cannot be found there.
const FALLBACK_SHELL = `
function getFloors(tpl,p){let fl=JSON.parse(JSON.stringify(tpl.floors));const o=p||{};
 if(o.drop)fl=fl.filter((f,i)=>!o.drop.includes(i));
 if(o.ren)fl.forEach(f=>f.rooms.forEach(r=>{if(o.ren[r[0]])r[5]=o.ren[r[0]]}));
 (o.add||[]).forEach(a=>{const f=fl[a[0]];if(!f)return;const k=a[1];f[k]=f[k]||[];f[k].push(a[2])});
 if(o.nof)fl.forEach(f=>f.f=(f.f||[]).filter(q=>!o.nof.includes(q[0])));
 {const H=tpl.h;fl.forEach(f=>{f.rooms.forEach(r=>r[2]=H-r[2]-r[4]);(f.o||[]).forEach(r=>r[1]=H-r[1]-r[3]);(f.yw||[]).forEach(r=>r[1]=H-r[1]-r[3]);
  (f.doors||[]).forEach(d=>{const L=d[4]||(d[3]=='G'?3:1);d[1]=d[2]=='h'?H-d[1]:H-d[1]-L});(f.win||[]).forEach(w=>w[1]=w[3]=='h'?H-w[1]:H-w[1]-w[2]);(f.f||[]).forEach(x=>x[2]=H-x[2]-(x[0]=='st'?1:0))})}
 if(o.mir){const W=tpl.w;fl.forEach(f=>{f.rooms.forEach(r=>r[1]=W-r[1]-r[3]);(f.o||[]).forEach(r=>r[0]=W-r[0]-r[2]);(f.yw||[]).forEach(r=>r[0]=W-r[0]-r[2]);
  (f.doors||[]).forEach(d=>{const L=d[4]||(d[3]=='G'?3:1);d[0]=d[2]=='h'?W-d[0]-L:W-d[0]});(f.win||[]).forEach(w=>w[0]=w[3]=='h'?W-w[0]-w[2]:W-w[0]);(f.f||[]).forEach(x=>x[1]=W-x[1])})}
 return fl}
const FM=(f,W,H)=>({S:[1,0,0,1,0,0],N:[-1,0,0,-1,W,H],E:[0,-1,1,0,0,W],W:[0,1,-1,0,H,0]})[f||'S'];`;

/* ---------- levels ---------- */
const CELLAR = /cellar|vault|crypt|undercroft|below|under ?ground|pit\b|well bottom|tunnel|culvert|cistern|dungeon|sewer|catacomb|−\s*\d+\s*m|-\s*\d+\s*m\)/i;
/* Plane key for each floor of one plot: the first floor is the ground floor unless its name says
 * it is underground; later floors are upper floors (in order) or cellars (in order). */
function planeKeys(names, underground) {
  let up = 0, down = 0;
  return names.map((n, i) => {
    if (i === 0 && underground) return 'ground';  // on a map that is itself underground
    if (CELLAR.test(n || '')) return 'cellar' + ++down;
    if (i === 0) return 'ground';
    return 'upper' + ++up;
  });
}

const result = { page: PAGE, source: path.resolve(SRC), maps: [] };
let out = null;  // the map being filled in
function newMap(key, name, width, height) {
  out = { key, name, width, height, walls: [], gaps: [], fills: [], thick: [], plots: [], notes: [], elev: null, ter: null };
  result.maps.push(out);
  return out;
}
let curMat = null;  // material of the building being drawn (see material())
const wall = (level, a, b, kind, src) => out.walls.push({ level, x1: a[0], y1: a[1], x2: b[0], y2: b[1], kind, src, mat: curMat });

/* ---------- building materials ----------
 * An explicit `mat` on the plot, the floor or the plan wins ('daub', 'wattle', 'log', 'timber',
 * 'stone', 'brick', ...). Otherwise: the first material word in the plan's label, then tents,
 * then barns and sheds (timber), then masonry kinds of building (stone), then the page default:
 * stone for the Saxon town (gs, d2, d3), limewashed wattle-and-daub elsewhere, log huts on the
 * mountain. */
const MAT_ALIAS = { wattle: 'wattle', daub: 'daub', 'wattle-and-daub': 'daub', limewash: 'daub', whitewash: 'daub', log: 'timber', logs: 'timber', timber: 'timber', wood: 'timber', wooden: 'timber', plank: 'timber', stone: 'stone', fieldstone: 'stone', brick: 'brick', ice: 'ice' };
const PAGE_MAT = { gs: 'stone', d2: 'stone', d3: 'stone', sp: 'timber' };
const SAXON_TEMPLATES = new Set(['burgher', 'craft', 'tenement', 'tavern', 'guild', 'warehouse', 'ropewalk', 'gatetower', 'walltower', 'octtower']);
/* A material: a short name ('daub', 'log', ...) or a description such as Rășinari's "Log walls
 * plastered with clay and limewashed white, on a low fieldstone plinth". Limewashed walls count as
 * daub (they look white); otherwise the first material word, with stone only if nothing else is
 * named (a fieldstone sill or plinth under a log house is not a stone house). */
// "on a stone cellar", "fieldstone sill", "stone pads": what a house stands on, not what it is.
const BASE_PHRASE = /\b(field)?stone (cellar|base|pads?|plinth|sill|footing|foundation)s?\b|\bfieldstone\b/g;
function normMat(m) {
  if (!m) return null;
  let t = String(m).toLowerCase().trim();
  if (MAT_ALIAS[t]) return MAT_ALIAS[t];
  if (!/\s/.test(t)) return t;
  t = t.replace(/not (lime|white)washed/g, '').replace(BASE_PHRASE, ' ');
  if (/limewash|whitewash/.test(t)) return 'daub';
  const re = /\b(wattle-and-daub|daub|wattle|logs?|planks?|timber|oak|wooden|wood|felt|hides?|tents?|brick|ice)\b/;
  const w = re.exec(t);
  if (w) return { 'wattle-and-daub': 'daub', daub: 'daub', wattle: 'wattle', brick: 'brick', ice: 'ice', felt: 'tent', hide: 'tent', hides: 'tent', tent: 'tent', tents: 'tent' }[w[1]] || 'timber';
  if (/stone|masonry/.test(t)) return 'stone';
  return null;
}
function material(p, tpl, tkey) {
  const explicit = normMat(p.mat) || normMat(tpl && tpl.mat);
  if (explicit) return explicit;
  const label = String((tpl && tpl.label) || '').toLowerCase();
  const m = /\b(wattle-and-daub|wattle|daub|limewash(?:ed)?|whitewash(?:ed)?|logs?|timber|wooden|wood|plank|stone|brick|ice)\b/.exec(label.replace(BASE_PHRASE, ' '));
  if (m) return normMat(m[1].replace(/ed$/, ''));
  const text = label + ' ' + String(p.name || '').toLowerCase();
  if (/\btent|otağ|pavilion|wagon/.test(text)) return 'tent';
  if (/barn|shed|stable|hayloft|fold|sty|pen\b|lean-to|horse lines|stockade|sluice|footbridge|mill\b|camp|hut\b|huts\b/.test(text)) return 'timber';
  if (/church|chapel|palace|residence|casa domn|tower|gate|belfry|monaster|crypt|vault|cairn|kiln|cell\b|cells\b|bridge|breach/.test(text) || SAXON_TEMPLATES.has(tkey)) return 'stone';
  if (underground) return 'stone';
  return PAGE_MAT[PAGE] || 'daub';
}
let underground = false;  // the map being read is itself underground (set in oneMap)
const isCellar = L => L.startsWith('cellar');
const gap = (level, a, b, kind, src) => out.gaps.push({ level, x1: a[0], y1: a[1], x2: b[0], y2: b[1], kind, src });
const fillRect = (level, a, b, kind, src) => out.fills.push({ level, kind, rect: [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1])], src });
function rectWalls(level, T, x, y, w, h, kind, src) {
  const c = [T(x, y), T(x + w, y), T(x + w, y + h), T(x, y + h)];
  for (let i = 0; i < 4; i++) wall(level, c[i], c[(i + 1) % 4], kind, src);
}

/* ---------- Great Square build ---------- */
function greatSquare() {
  newMap(PAGE, 'Great Square', 100, 100);
  const plans = fs.readdirSync(SRC).filter(f => /^plans\d*\.js$/.test(f)).sort((a, b) => parseInt(a.slice(5)) - parseInt(b.slice(5)));
  const render = read('render.js'), main = read('main.js');
  const frame = declaration(render, 'function frame');
  const P = declaration(main, 'const P='), BP = declaration(main, 'const BP=');
  const streets = /\]\]?\s*\.forEach\(r=>el\('rect',\{[^}]*fill:'var\(--street\)'/.exec(main);
  let code = plans.map(read).join('\n;\n') + '\n;' + frame + '\n' + P + '\n' + (BP || 'const BP={};') +
    '\nthis.B=B;this.P=P;this.BP=BP;this.frame=frame;';
  const ctx = run(code);
  // The street rectangles drawn under everything in draw(): [[x,y,w,h],...].forEach(r=>el('rect',...street
  if (streets) {
    const end = streets.index + streets[0].indexOf('.forEach');
    let k = end - 1, depth = 0;
    for (; k >= 0; k--) { if (main[k] === ']') depth++; else if (main[k] === '[' && --depth === 0) break; }
    JSON.parse(main.slice(k, end)).forEach(r => fillRect('ground', [r[0], r[1]], [r[0] + r[2], r[1] + r[3]], 'street', 'street'));
  } else out.notes.push('street rectangles not found in main.js');
  out.base = 'paper';
  const KIND = { f: 'interior', s: 'interior', v: 'vault', y: 'yard', g: 'garden' };
  for (const p of ctx.P) {
    const [n, name, , pt, r] = p;
    const plan = ctx.B[n];
    const entry = { n, name, rect: r || null, point: r ? null : pt, plan: !!plan, levels: [] };
    out.plots.push(entry);
    if (!r || !plan) { if (r && !plan) out.notes.push(`plot ${n} (${name}) has no blueprint: only its outline is exported`); }
    if (r && !plan) { curMat = 'stone'; rectWalls('ground', (x, y) => [x, y], r[0], r[1], r[2], r[3], 'outline', `plot ${n} outline`); curMat = null; continue; }
    if (!r) continue;
    const { T, RW, RH } = ctx.frame(plan);
    if (RW !== r[2] || RH !== r[3]) out.notes.push(`plot ${n}: blueprint is ${RW}×${RH} but its map rectangle is ${r[2]}×${r[3]}`);
    const M = (x, y) => { const q = T(x, y); return [q[0] + r[0], q[1] + r[1]]; };
    const keys = planeKeys(plan.L.map(l => l.name));
    const plotMat = normMat(plan.mat) || (/barn|shed|stable/i.test(plan.type || '') ? 'timber' : 'stone');
    entry.mat = plotMat;
    plan.L.forEach((lv, li) => {
      const L = keys[li], src = `plot ${n} ${lv.name}`;
      curMat = normMat(lv.mat) || (isCellar(L) ? 'stone' : plotMat);
      entry.levels.push({ name: lv.name, plane: L, mat: curMat });
      if (lv.wall !== false) fillRect(L, M(0, 0), M(plan.w, plan.h), 'yard', src);
      lv.r.forEach(q => fillRect(L, M(q[0], q[1]), M(q[0] + q[2], q[1] + q[3]), KIND[q[4]] || 'interior', src));
      lv.r.forEach(q => { if (q[4] !== 'y' && q[4] !== 'g') rectWalls(L, M, q[0], q[1], q[2], q[3], 'inner', `${src}: ${q[5] || 'room'}`); });
      (lv.b || []).forEach(q => rectWalls(L, M, q[0], q[1], q[2], q[3], 'outer', src));
      if (lv.wall !== false) rectWalls(L, M, 0, 0, plan.w, plan.h, 'yard', `${src}: plot wall`);
      (lv.d || []).forEach(d => {
        const [x, y, o, l, kd] = d;
        if (kd === 's' || kd === 'w' || kd === 'b') return; // secret doors and windows stay wall
        gap(L, M(x, y), o === 'h' ? M(x + l, y) : M(x, y + l), kd, src);
      });
    });
  }
}

/* ---------- district and adventure-site builds ----------
 * One map:   DIST (Lower Town, wall ring, Heltau Gate, Rășinari).
 * Several:   MAPS (Curtea de Argeș), SITE.maps (Râmnicu Vâlcea), SPMAPS + ADV.P (Solomonar's Peak).
 * A map may carry `elev` (rows of characters, char code − 51 = level −3..+3) and, for the
 * mountain maps, `ter` (rows of terrain codes). */
// Data files per page, in the order the page's build.py joins them. Default: PAGE.js.
// A PAGE_elev.js beside the data (an elevation layer: RAS_ELEV, PAGE_ELEV, ELEV_CA ...) is loaded
// first; it is used for the page's (first) map when the map has no `elev` of its own.
const DATA_FILES = { rv: ['rv_elev.js', 'rv.js'], sp: ['maps.js', 'sp.js'] };
const SP_TERRAIN = { '.': 'meadow', j: 'pine', ',': 'scree', r: 'rock', s: 'snow', i: 'ice', h: 'hail', w: 'water', p: 'path', t: 'path', b: 'rock', c: 'cave', x: 'crag', v: 'void' };

function district() {
  let shell = has('shell.html') ? read('shell.html') : '';
  let helpers = '';
  const gf = shell && declaration(shell, 'function getFloors'), fm = shell && declaration(shell, 'const FM=');
  const notes = [];
  if (gf && fm) helpers = gf + '\n' + fm; else { helpers = FALLBACK_SHELL; notes.push('getFloors/FM not found in shell.html: built-in copy used'); }
  const files = (DATA_FILES[PAGE] || [PAGE + '.js']).filter(f => has(f) || (() => { throw new Error('missing ' + f); })());
  if (!files.includes(PAGE + '_elev.js') && has(PAGE + '_elev.js')) files.unshift(PAGE + '_elev.js');
  const P_ = PAGE.toUpperCase(), LAYERS = [P_ + '_ELEV', 'PAGE_ELEV', 'ELEV_' + P_];
  const code = read('templates.js') + '\n;\n' + (has('common.js') ? read('common.js') : '') + '\n;\n' + files.map(read).join('\n;\n') +
    '\n;' + helpers + '\nthis.T=T;this.getFloors=getFloors;this.FM=FM;' +
    ['DIST', 'MAPS', 'SITE', 'SPMAPS', 'ADV', ...LAYERS].map(n => `this.${n}=typeof ${n}!=='undefined'?${n}:null;`).join('');
  const ctx = run(code);
  let maps;
  if (ctx.MAPS) maps = ctx.MAPS;
  else if (ctx.SITE && Array.isArray(ctx.SITE.maps)) maps = ctx.SITE.maps;
  else if (ctx.SPMAPS && ctx.ADV) maps = [...ctx.SPMAPS].map((m, i) => Object.assign({}, (ctx.ADV.maps || [])[i] || {}, m, { P: ctx.ADV.P.filter(p => (p.m || 0) === i && (p.kind || 'bldg') === 'bldg'), bg: 'meadow' }));
  else if (ctx.DIST) maps = [ctx.DIST];
  else throw new Error('no DIST, MAPS, SITE.maps or SPMAPS in the data');
  const layer = LAYERS.map(n => ctx[n]).find(Boolean);
  if (layer && !maps[0].elev && layer.length === (maps[0].h || maps[0].size || 100)) maps[0] = Object.assign({}, maps[0], { elev: layer });
  maps.forEach((D, i) => {
    let key = PAGE;
    if (maps.length > 1) {
      const word = (D.key || String(D.name || '').replace(/[^A-Za-z ]+/g, ' ').trim().split(/\s+/)[0] || 'map' + (i + 1)).toLowerCase();
      key = PAGE + '_' + word;
    }
    const W = D.w || D.size || 100, H = D.h || D.size || 100;
    newMap(key, D.name || PAGE, W, H);
    out.notes.push(...notes);
    oneMap(ctx, D);
  });
}

function oneMap(ctx, D) {
  const T = ctx.T;
  out.base = D.bg || 'street';
  underground = CELLAR.test(D.name || '') || D.bg === 'rock';
  if (underground) out.groundName = String(D.short || D.name).replace(/\s*(map|:.*)$/i, '') || 'Underground';
  if (D.elev) out.elev = D.elev;
  if (D.ter) {
    out.ter = D.ter;
    out.terKinds = SP_TERRAIN;
  }
  (D.terrain || []).forEach(t => out.fills.push({ level: 'ground', kind: t.c || 'street', poly: t.p, src: 'terrain' }));
  (D.water || []).forEach(t => out.fills.push({ level: 'ground', kind: 'water', poly: t.p, src: 'water' }));
  (D.walls || []).forEach((w, i) => {
    const t = w.t || 2, src = `map wall ${i + 1}${w.l ? ' (' + w.l + ')' : ''}`;
    // Palisades, stockades and fences are timber; other town and court walls stone.
    curMat = normMat(w.mat) || (w.d ? 'wattle' : /palisade|stockade|fence|hedge/i.test(w.l || '') || PAGE === 'ras' ? 'timber' : 'stone');
    if (t >= 1) out.thick.push({ level: 'ground', pts: w.p, t, kind: 'town', src, mat: curMat });
    else for (let k = 0; k + 1 < w.p.length; k++) wall('ground', w.p[k], w.p[k + 1], w.d ? 'fence' : 'town', src);
    curMat = null;
  });
  for (const p of D.P || []) {
    const tpl = p.plan || T[p.t];
    const entry = { n: p.n ?? p.id ?? null, name: p.name, rect: p.r || null, point: p.r ? null : p.pt || null, plan: !!tpl, levels: [] };
    out.plots.push(entry);
    if (!p.r) continue;
    const r = p.r, tag = p.n != null ? p.n : '(' + p.name + ')';
    if (!tpl) { out.notes.push(`plot ${tag} has no blueprint: only its outline is exported`); rectWalls('ground', (x, y) => [x, y], r[0], r[1], r[2], r[3], 'outline', `plot ${tag} outline`); continue; }
    const m = ctx.FM(p.face, tpl.w, tpl.h);
    const rw = (p.face === 'E' || p.face === 'W') ? tpl.h : tpl.w, rh = (p.face === 'E' || p.face === 'W') ? tpl.w : tpl.h;
    if (rw !== r[2] || rh !== r[3]) out.notes.push(`plot ${tag}: blueprint is ${rw}×${rh} but its map rectangle is ${r[2]}×${r[3]}`);
    const M = (x, y) => [m[0] * x + m[2] * y + m[4] + r[0], m[1] * x + m[3] * y + m[5] + r[1]];
    const floors = ctx.getFloors(tpl, p);
    const keys = planeKeys(floors.map(f => f.n), underground);
    const OPEN = { y: 'yard', w: 'water', c: 'cave', p: 'porch', porch: 'porch' };  // room kinds drawn without walls of their own
    const plotMat = material(p, tpl, p.plan ? null : p.t);
    entry.mat = plotMat;
    floors.forEach((f, fi) => {
      const L = keys[fi], src = `plot ${tag} ${f.n}`;
      curMat = normMat(f.mat) || (isCellar(L) && !normMat(p.mat) && !normMat(tpl.mat) ? 'stone' : plotMat);
      entry.levels.push({ name: f.n, plane: L, mat: curMat });
      f.rooms.forEach(q => {
        const pr = porchOf(q);
        if (pr) { porch(L, M, q[1], q[2], q[3], q[4], pr, `${src}: ${q[5] || 'porch'}`); return; }
        fillRect(L, M(q[1], q[2]), M(q[1] + q[3], q[2] + q[4]), OPEN[q[6]] || 'interior', src);
        // A plinth raises the interior rooms of the ground floor (e.g. T.homestead.plinth = 1).
        if (tpl.plinth && L === 'ground' && !OPEN[q[6]]) out.fills[out.fills.length - 1].elev = tpl.plinth;
      });
      f.rooms.forEach(q => { if (!OPEN[q[6]] && !porchOf(q)) rectWalls(L, M, q[1], q[2], q[3], q[4], 'inner', `${src}: ${q[5] || 'room'}`); });
      // Porches listed on their own: [x, y, w, h, {rail, elev, ...}] or {r:[x,y,w,h], rail, elev}.
      (f.porch || f.porches || []).forEach(q => {
        const r4 = Array.isArray(q) ? q : q.r, o = Array.isArray(q) ? (q.find(v => v && typeof v === 'object') || {}) : q;
        porch(L, M, r4[0], r4[1], r4[2], r4[3], Object.assign({ porch: true }, o), `${src}: porch`);
      });
      (f.o || []).forEach(q => rectWalls(L, M, q[0], q[1], q[2], q[3], 'outer', src));
      (f.yw || []).forEach(q => rectWalls(L, M, q[0], q[1], q[2], q[3], 'yard', src));
      // Outline polygons (closed), e.g. irregular churches and cave mouths.
      (f.ow || []).forEach(l => { for (let k = 0; k < l.length; k++) wall(L, M(...l[k]), M(...l[(k + 1) % l.length]), 'outer', src); });
      (f.doors || []).forEach(d => {
        const [x, y, dir, k] = d, len = d[4] || (k === 'G' ? 3 : 1);
        if (k === 'S') return; // secret doors stay wall
        gap(L, M(x, y), dir === 'h' ? M(x + len, y) : M(x, y + len), k, src);
      });
    });
    curMat = null;
  }
}

/* A porch (prispă) room: kind 'p'/'porch', or a room with an options object {porch:true, elev, rail}. */
function porchOf(q) {
  const o = q.find((v, i) => i > 0 && v && typeof v === 'object' && !Array.isArray(v));
  if (o && o.porch) return o;
  if (q[6] === 'p' || q[6] === 'porch') return Object.assign({ porch: true }, o || {});
  return null;
}
/* Porch squares are floor, raised by `elev` (default +1) in the .bmap. Only a rail gets an edge:
 * rail:true rails every side, or a list of sides ('N','E','S','W' in plan terms, before turning). */
function porch(L, M, x, y, w, h, o, src) {
  const a = M(x, y), b = M(x + w, y + h);
  out.fills.push({ level: L, kind: 'porch', rect: [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1])], src, elev: o.elev == null ? 1 : o.elev });
  if (!o.rail) return;
  const sides = o.rail === true ? ['N', 'E', 'S', 'W'] : [].concat(o.rail).map(s => String(s).toUpperCase());
  const c = { N: [[x, y], [x + w, y]], E: [[x + w, y], [x + w, y + h]], S: [[x, y + h], [x + w, y + h]], W: [[x, y], [x, y + h]] };
  const keep = curMat; curMat = 'rail';
  sides.forEach(s => c[s] && wall(L, M(...c[s][0]), M(...c[s][1]), 'rail', src));
  curMat = keep;
}

if (PAGE === 'gs' || (has('render.js') && has('main.js'))) greatSquare(); else district();
process.stdout.write(JSON.stringify(result));
