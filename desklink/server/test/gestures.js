// Unit tests for mobile/gestures.js: the touch state machine, driven with synthetic pointer events and a fake clock.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const dir = path.dirname(fileURLToPath(import.meta.url));
const sandbox = {};
vm.createContext(sandbox);
vm.runInContext(fs.readFileSync(path.join(dir, '..', 'mobile', 'gestures.js'), 'utf8'), sandbox, { filename: 'gestures.js' });
const G = sandbox.ZGesture;

// the drawn (letterboxed) canvas: 400x300 at (20,50) inside a 440x400 viewport
const BASE = { left: 20, top: 50, width: 400, height: 300 };
const VIEWPORT = { left: 0, top: 0, width: 440, height: 400 };
function rig(extra = {}) {
  const ev = [];
  const g = G.create({ emit: (e) => ev.push(JSON.parse(JSON.stringify(e))), base: () => BASE, viewport: () => VIEWPORT, ...extra });
  return { g, ev, take() { return ev.splice(0); } };
}
const shape = (list) => list.map((e) => e.type + (e.b !== undefined ? e.b : ''));
const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) <= eps, `${a} !~ ${b}`);

// ---- one-finger tap = move + left click ----
{
  const { g, take } = rig();
  g.pointerDown(1, 200, 200, 0); g.pointerUp(1, 200, 200, 80);
  const e = take();
  assert.deepEqual(shape(e), ['move', 'down0', 'up0']);
  near(e[0].x, 0.5); near(e[0].y, 0.5);             // virtual cursor starts in the middle
  assert.deepEqual([...g.heldButtons], []);
  // a tap after a slow touch (> tapMs) is NOT a click
  g.pointerDown(1, 200, 200, 1000); g.pointerUp(1, 200, 200, 1400);
  assert.deepEqual(take(), []);
  console.log('ok  tap = left click');
}

// ---- trackpad drag moves the virtual cursor by the finger delta, no click ----
{
  const { g, take } = rig();
  g.pointerDown(1, 100, 100, 0);
  g.pointerMove(1, 105, 100, 10);                    // inside the slop: nothing yet
  assert.deepEqual(take(), []);
  g.pointerMove(1, 140, 100, 20);                    // 40px right of the start
  g.pointerUp(1, 140, 100, 400);
  const e = take();
  assert.deepEqual(shape(e), ['move']);
  near(e[0].x, 0.5 + 40 * 1.8 / 400); near(e[0].y, 0.5);
  console.log('ok  trackpad move');
}

// ---- two-finger tap = right click ----
{
  const { g, take } = rig();
  g.pointerDown(1, 150, 200, 0); g.pointerDown(2, 250, 200, 10);
  g.pointerUp(1, 150, 200, 90); g.pointerUp(2, 250, 200, 100);
  assert.deepEqual(shape(take()), ['move', 'down2', 'up2']);
  console.log('ok  two-finger tap = right click');
}

// ---- long press without movement = right click (fires while the finger is still down) ----
{
  const { g, take } = rig();
  g.pointerDown(1, 200, 200, 0);
  g.tick(300); assert.deepEqual(take(), []);
  g.tick(600);
  assert.deepEqual(shape(take()), ['move', 'down2', 'up2']);
  g.tick(900); g.pointerUp(1, 200, 200, 1000);
  assert.deepEqual(take(), [], 'no extra click on release');
  // moving cancels the long press
  g.pointerDown(1, 200, 200, 2000); g.pointerMove(1, 260, 200, 2100); g.tick(2700); g.pointerUp(1, 260, 200, 2800);
  assert.ok(!shape(take()).includes('down2'));
  console.log('ok  long press = right click');
}

// ---- double tap + hold + drag = left drag (md, mm..., mu) ----
{
  const { g, take } = rig();
  g.pointerDown(1, 200, 200, 0); g.pointerUp(1, 200, 200, 60);
  assert.deepEqual(shape(take()), ['move', 'down0', 'up0']);
  g.pointerDown(1, 202, 201, 200);                    // second touch within the double-tap window
  assert.deepEqual(shape(take()), ['move', 'down0']);
  assert.deepEqual([...g.heldButtons], [0]);
  g.pointerMove(1, 260, 201, 300);
  g.pointerMove(1, 300, 230, 330);
  g.pointerUp(1, 300, 230, 600);
  const e = take();
  assert.deepEqual(shape(e), ['move', 'move', 'up0']);
  assert.ok(e[1].x > e[0].x && e[1].y > e[0].y);
  assert.deepEqual([...g.heldButtons], []);
  console.log('ok  double-tap-hold-drag');
}
// ...and a quick second tap is simply the second click of a double click
{
  const { g, take } = rig();
  g.pointerDown(1, 200, 200, 0); g.pointerUp(1, 200, 200, 60); take();
  g.pointerDown(1, 200, 200, 200); g.pointerUp(1, 200, 200, 260);
  assert.deepEqual(shape(take()), ['move', 'down0', 'up0']);
  // too late: a normal tap again
  g.pointerDown(1, 200, 200, 2000); g.pointerUp(1, 200, 200, 2050);
  assert.deepEqual(shape(take()), ['move', 'down0', 'up0']);
  console.log('ok  double click');
}

// ---- two-finger drag = wheel (scale 1). Host units: dy > 0 scroll up, dx > 0 scroll right; both axes "natural" (content follows the fingers) ----
{
  const { g, take } = rig();
  g.pointerDown(1, 150, 200, 0); g.pointerDown(2, 250, 200, 5);
  g.pointerMove(1, 150, 200, 10); g.pointerMove(2, 250, 200, 11);   // establishes the reference
  g.pointerMove(1, 150, 230, 20); g.pointerMove(2, 250, 230, 21);   // +30px down: locks scroll mode
  take();
  g.pointerMove(1, 150, 250, 30); g.pointerMove(2, 250, 250, 31);   // +20px down
  let e = take();
  const w = e.filter((x) => x.type === 'wheel');
  assert.ok(w.length >= 1);
  assert.equal(w.reduce((a, x) => a + x.dy, 0), 60, 'finger moves down 20px -> content follows -> view scrolls up -> dy = +20 * 3');
  assert.ok(e.every((x) => x.type === 'wheel'), 'only wheel events');
  // finger drags UP -> the view scrolls down -> negative dy
  g.pointerMove(1, 150, 150, 40); g.pointerMove(2, 250, 150, 41);   // 100px up
  e = take();
  assert.equal(e.reduce((a, x) => a + (x.dy || 0), 0), -300);
  // a huge jump is clamped per event
  g.pointerMove(1, 150, -1500, 50); g.pointerMove(2, 250, -1500, 51);
  e = take();
  assert.ok(e.length > 0 && e.every((x) => Math.abs(x.dy) <= 2400));
  assert.ok(e.some((x) => x.dy === -2400), 'clamped to -2400');
  g.pointerUp(1, 150, -1500, 60); g.pointerUp(2, 250, -1500, 61);
  assert.deepEqual(take(), [], 'no click after a scroll');
  assert.deepEqual({ ...g.view }, { scale: 1, tx: 0, ty: 0 });
  console.log('ok  two-finger wheel');
}

// two fingers (ids 1,2) at (150,200) and (250,200) move together in small steps (< pinchSlop, so it never looks like a pinch)
function twoFingers(g, steps, sx, sy, t0 = 0) {
  let x1 = 150, x2 = 250, y = 200, t = t0;
  g.pointerDown(1, x1, y, t); g.pointerDown(2, x2, y, t + 5);
  for (let i = 0; i < steps; i++) { t += 10; x1 += sx; x2 += sx; y += sy; g.pointerMove(1, x1, y, t); g.pointerMove(2, x2, y, t + 1); }
  return { up(tt = t + 50) { g.pointerUp(1, x1, y, tt); g.pointerUp(2, x2, y, tt + 1); } };
}

// ---- horizontal two-finger drag uses the same "content follows the fingers" convention: finger right -> dx < 0 ----
{
  const { g, take } = rig();
  const f = twoFingers(g, 6, 10, 0);
  const e = take();
  assert.ok(e.length > 0 && e.every((x) => x.type === 'wheel' && x.dy === 0), 'only horizontal wheel: ' + shape(e));
  assert.ok(e.every((x) => x.dx < 0), 'finger right -> dx < 0');
  f.up(); assert.deepEqual(take(), []);
  const h = rig(); const f2 = twoFingers(h.g, 6, -10, 0);
  assert.ok(h.take().every((x) => x.type === 'wheel' && x.dx > 0), 'finger left -> dx > 0');
  f2.up();
  console.log('ok  two-finger horizontal wheel');
}

// ---- zoomed in (scale > 1): a two-finger parallel drag PANS the view locally (no host wheel), clamped to the screen ----
{
  const { g, take } = rig();
  g.setView(3, 0, 0); take();                          // zoom without a pinch
  const v0 = g.view;
  assert.equal(v0.scale, 3);
  const f = twoFingers(g, 5, -10, 0);                  // fingers move 50px LEFT: the picture follows
  let e = take();
  assert.ok(e.length > 0 && e.every((x) => x.type === 'view'), 'pan emits only view events: ' + shape(e));
  assert.equal(g.view.scale, 3);
  assert.ok(g.view.tx < v0.tx, 'picture moved left with the fingers');
  assert.ok(g.view.tx > v0.tx - 51 && g.view.tx < v0.tx - 29, 'roughly the finger travel: ' + (g.view.tx - v0.tx));
  f.up(); assert.deepEqual(take(), [], 'no click / wheel after a pan');
  // vertical pan, far beyond the edge: clamped so the picture always covers the viewport
  const f2 = twoFingers(g, 200, 10, 10, 1000);
  take();
  const r = g.drawn();
  assert.ok(r.left <= VIEWPORT.left + 1e-6 && r.left + r.width >= VIEWPORT.left + VIEWPORT.width - 1e-6, 'horizontal clamp');
  assert.ok(r.top <= VIEWPORT.top + 1e-6 && r.top + r.height >= VIEWPORT.top + VIEWPORT.height - 1e-6, 'vertical clamp');
  assert.ok(Math.abs(r.top - VIEWPORT.top) < 1e-6 || Math.abs(r.top + r.height - VIEWPORT.height) < 1e-6, 'pinned against an edge');
  f2.up(); take();
  // back at scale 1 the same gesture scrolls the host again
  g.resetView(); take();
  const f3 = twoFingers(g, 6, 0, 10, 5000);
  assert.ok(take().some((x) => x.type === 'wheel' && x.dy > 0), 'scale 1: finger down -> wheel dy > 0');
  f3.up(); take();
  console.log('ok  two-finger pan when zoomed');
}

// ---- pinch: LOCAL zoom only, no network events (move/down/up/wheel), view clamped ----
{
  const { g, take } = rig();
  g.pointerDown(1, 170, 200, 0); g.pointerDown(2, 270, 200, 5);
  g.pointerMove(1, 170, 200, 8); g.pointerMove(2, 270, 200, 9);
  g.pointerMove(1, 150, 200, 20); g.pointerMove(2, 290, 200, 21);   // fingers 100 -> 140 apart: pinch
  g.pointerMove(1, 100, 200, 30); g.pointerMove(2, 340, 200, 31);   // keep spreading
  const e = take();
  assert.ok(e.length > 0 && e.every((x) => x.type === 'view'), 'pinch emits only view events: ' + shape(e));
  const v = g.view;
  assert.ok(v.scale > 1.5, 'zoomed in: ' + v.scale);
  // picture stays within reach: drawn rect covers the viewport
  const r = g.drawn();
  assert.ok(r.left <= VIEWPORT.left + 1e-6 && r.left + r.width >= VIEWPORT.left + VIEWPORT.width - 1e-6);
  g.pointerUp(1, 100, 200, 100); g.pointerUp(2, 340, 200, 101);
  assert.deepEqual(take(), [], 'lifting after a pinch clicks nothing');
  // zoom limits
  for (let i = 0; i < 40; i++) { g.pointerDown(1, 100, 200, 200 + i * 10); g.pointerDown(2, 110, 200, 200 + i * 10); g.pointerMove(1, 100, 200, 205); g.pointerMove(2, 110, 200, 206); g.pointerMove(1, 20, 200, 207); g.pointerMove(2, 400, 200, 208); g.pointerMove(1, 10, 200, 209); g.pointerMove(2, 420, 200, 210); g.pointerUp(1, 10, 200, 211); g.pointerUp(2, 420, 200, 212); }
  assert.ok(g.view.scale <= 6 + 1e-9);
  g.resetView();
  assert.deepEqual({ ...g.view }, { scale: 1, tx: 0, ty: 0 });
  console.log('ok  pinch = local zoom only');
}

// ---- coordinates stay correct under zoom: tapping the visual centre hits the picture point under it ----
{
  const { g, take } = rig();
  g.pointerDown(1, 170, 200, 0); g.pointerDown(2, 270, 200, 5);
  g.pointerMove(1, 170, 200, 8); g.pointerMove(2, 270, 200, 9);
  g.pointerMove(1, 100, 200, 20); g.pointerMove(2, 340, 200, 21);
  g.pointerMove(1, 60, 200, 30); g.pointerMove(2, 380, 200, 31);
  g.pointerUp(1, 60, 200, 40); g.pointerUp(2, 380, 200, 41);
  take();
  const r = g.drawn();
  const px = 220, py = 200;                             // a finger position on screen
  const want = { x: (px - r.left) / r.width, y: (py - r.top) / r.height };
  g.setMode('direct'); take();
  g.pointerDown(1, px, py, 1000); g.pointerUp(1, px, py, 1050);
  const e = take();
  const mv = e.filter((x) => x.type === 'move').pop();
  near(mv.x, want.x, 0.02); near(mv.y, want.y, 0.02);
  assert.deepEqual(shape(e.slice(-2)), ['down0', 'up0']);
  console.log('ok  direct mode + zoom coordinates');
}

// ---- direct mode: tap at the picture centre = x,y ~ 0.5 even with letterboxing ----
{
  const { g, take } = rig({ mode: 'direct' });
  g.pointerDown(1, 220, 200, 0); g.pointerUp(1, 220, 200, 60);   // centre of BASE
  const mv = take().filter((x) => x.type === 'move').pop();
  near(mv.x, 0.5, 0.02); near(mv.y, 0.5, 0.02);
  // outside the picture (in the letterbox) clamps to the edge
  g.pointerDown(1, 5, 10, 1000); g.pointerUp(1, 5, 10, 1050);
  const m2 = take().filter((x) => x.type === 'move').pop();
  assert.equal(m2.x, 0); assert.equal(m2.y, 0);
  // direct drag = press at start, moves, release
  g.pointerDown(1, 100, 100, 2000); g.pointerMove(1, 160, 140, 2050); g.pointerUp(1, 160, 140, 2100);
  assert.deepEqual(shape(take()).filter((x) => x !== 'move'), ['down0', 'up0']);
  console.log('ok  direct mode');
}

// ---- pointercancel / blur ALWAYS releases a held button ----
{
  const { g, take } = rig();
  g.pointerDown(1, 200, 200, 0); g.pointerUp(1, 200, 200, 60); take();
  g.pointerDown(1, 200, 200, 150);                     // button 0 held by the double-tap drag
  assert.deepEqual([...g.heldButtons], [0]);
  g.pointerMove(1, 260, 200, 200); take();
  g.cancel();
  assert.deepEqual(shape(take()), ['up0', 'release']);
  assert.deepEqual([...g.heldButtons], []);
  assert.equal(g.active, false);
  // a stray up after cancel does nothing
  g.pointerUp(1, 260, 200, 300);
  assert.deepEqual(take(), []);
  // cancel with nothing held still emits release (safe to call from blur / hide)
  g.cancel(); assert.deepEqual(shape(take()), ['release']);
  // second finger landing while a drag is held lets go of the button first
  g.pointerDown(1, 200, 200, 1000); g.pointerUp(1, 200, 200, 1050); take();
  g.pointerDown(1, 200, 200, 1150); g.pointerDown(2, 260, 200, 1160);
  assert.deepEqual(shape(take()), ['move', 'down0', 'up0']);
  assert.deepEqual([...g.heldButtons], []);
  g.cancel(); take();
  // direct drag cancelled mid-way
  const d = rig({ mode: 'direct' });
  d.g.pointerDown(1, 100, 100, 0); d.g.pointerMove(1, 150, 150, 30);
  assert.deepEqual([...d.g.heldButtons], [0]);
  d.take(); d.g.cancel();
  assert.deepEqual(shape(d.take()), ['up0', 'release']);
  console.log('ok  cancel always releases');
}

// ---- every down is matched by an up, over a random stream of touches ----
{
  const { g, ev } = rig();
  let seed = 12345; const rnd = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  let t = 0; const down = new Set();
  for (let i = 0; i < 4000; i++) {
    t += Math.floor(rnd() * 120);
    const id = 1 + Math.floor(rnd() * 3), x = rnd() * 440, y = rnd() * 400, op = rnd();
    if (op < 0.3) { if (!down.has(id)) { down.add(id); g.pointerDown(id, x, y, t); } }
    else if (op < 0.75) { if (down.has(id)) g.pointerMove(id, x, y, t); }
    else if (op < 0.95) { if (down.has(id)) { down.delete(id); g.pointerUp(id, x, y, t); } }
    else if (op < 0.97) { g.tick(t); }
    else { down.clear(); g.cancel(); }
  }
  down.clear(); g.cancel();
  let open = 0;
  for (const e of ev) { if (e.type === 'down') open++; if (e.type === 'up') open--; assert.ok(open >= 0 && open <= 1, 'unbalanced at ' + JSON.stringify(e)); }
  assert.equal(open, 0, 'a button is still pressed at the end');
  assert.deepEqual([...g.heldButtons], []);
  console.log('ok  fuzz: down/up always paired');
}
console.log('gesture tests passed');
