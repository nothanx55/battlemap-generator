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
const wall = (level, a, b, kind, src) => out.walls.push({ level, x1: a[0], y1: a[1], x2: b[0], y2: b[1], kind, src });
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
    if (r && !plan) { rectWalls('ground', (x, y) => [x, y], r[0], r[1], r[2], r[3], 'outline', `plot ${n} outline`); continue; }
    if (!r) continue;
    const { T, RW, RH } = ctx.frame(plan);
    if (RW !== r[2] || RH !== r[3]) out.notes.push(`plot ${n}: blueprint is ${RW}×${RH} but its map rectangle is ${r[2]}×${r[3]}`);
    const M = (x, y) => { const q = T(x, y); return [q[0] + r[0], q[1] + r[1]]; };
    const keys = planeKeys(plan.L.map(l => l.name));
    plan.L.forEach((lv, li) => {
      const L = keys[li], src = `plot ${n} ${lv.name}`;
      entry.levels.push({ name: lv.name, plane: L });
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
const DATA_FILES = { rv: ['rv_elev.js', 'rv.js'], sp: ['maps.js', 'sp.js'] };
const SP_TERRAIN = { '.': 'meadow', j: 'pine', ',': 'scree', r: 'rock', s: 'snow', i: 'ice', h: 'hail', w: 'water', p: 'path', t: 'path', b: 'rock', c: 'cave', x: 'crag', v: 'void' };

function district() {
  let shell = has('shell.html') ? read('shell.html') : '';
  let helpers = '';
  const gf = shell && declaration(shell, 'function getFloors'), fm = shell && declaration(shell, 'const FM=');
  const notes = [];
  if (gf && fm) helpers = gf + '\n' + fm; else { helpers = FALLBACK_SHELL; notes.push('getFloors/FM not found in shell.html: built-in copy used'); }
  const files = (DATA_FILES[PAGE] || [PAGE + '.js']).filter(f => has(f) || (() => { throw new Error('missing ' + f); })());
  const code = read('templates.js') + '\n;\n' + (has('common.js') ? read('common.js') : '') + '\n;\n' + files.map(read).join('\n;\n') +
    '\n;' + helpers + '\nthis.T=T;this.getFloors=getFloors;this.FM=FM;' +
    ['DIST', 'MAPS', 'SITE', 'SPMAPS', 'ADV'].map(n => `this.${n}=typeof ${n}!=='undefined'?${n}:null;`).join('');
  const ctx = run(code);
  let maps;
  if (ctx.MAPS) maps = ctx.MAPS;
  else if (ctx.SITE && Array.isArray(ctx.SITE.maps)) maps = ctx.SITE.maps;
  else if (ctx.SPMAPS && ctx.ADV) maps = [...ctx.SPMAPS].map((m, i) => Object.assign({}, (ctx.ADV.maps || [])[i] || {}, m, { P: ctx.ADV.P.filter(p => (p.m || 0) === i && (p.kind || 'bldg') === 'bldg'), bg: 'meadow' }));
  else if (ctx.DIST) maps = [ctx.DIST];
  else throw new Error('no DIST, MAPS, SITE.maps or SPMAPS in the data');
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
  const underground = CELLAR.test(D.name || '') || D.bg === 'rock';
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
    if (t >= 1) out.thick.push({ level: 'ground', pts: w.p, t, kind: 'town', src });
    else for (let k = 0; k + 1 < w.p.length; k++) wall('ground', w.p[k], w.p[k + 1], w.d ? 'fence' : 'town', src);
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
    const OPEN = { y: 'yard', w: 'water', c: 'cave' };  // room kinds drawn without walls of their own
    floors.forEach((f, fi) => {
      const L = keys[fi], src = `plot ${tag} ${f.n}`;
      entry.levels.push({ name: f.n, plane: L });
      f.rooms.forEach(q => fillRect(L, M(q[1], q[2]), M(q[1] + q[3], q[2] + q[4]), OPEN[q[6]] || 'interior', src));
      f.rooms.forEach(q => { if (!OPEN[q[6]]) rectWalls(L, M, q[1], q[2], q[3], q[4], 'inner', `${src}: ${q[5] || 'room'}`); });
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
  }
}

if (PAGE === 'gs' || (has('render.js') && has('main.js'))) greatSquare(); else district();
process.stdout.write(JSON.stringify(result));
