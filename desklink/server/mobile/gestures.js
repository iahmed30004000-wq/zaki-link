'use strict';
// Touch -> mouse gesture state machine for the mobile viewer.
// Pure logic: no DOM, injectable time (every call takes `t` in ms), emits abstract events:
//   {type:'move',  x, y}        absolute pointer position, 0..1 of the remote screen
//   {type:'down',  b} / {type:'up', b}   mouse button (0 left, 2 right)
//   {type:'wheel', dx, dy}      host wheel units (Windows convention: dx > 0 = scroll right, dy > 0 = scroll up), already clamped.
//                               Both axes are "natural": the content follows the fingers, so a finger dragging DOWN
//                               gives dy > 0 and a finger dragging RIGHT gives dx < 0 (the view moves left).
//   {type:'view',  scale, tx, ty}  LOCAL zoom/pan only (never sent to the host)
//   {type:'release'}            everything must be let go (cancel / blur / page hidden)
// Default TRACKPAD mode: a virtual cursor is moved by finger deltas.
//   1 finger tap = left click | 2 finger tap = right click | long press = right click
//   double tap then hold + drag = left drag | pinch = local zoom
//   2 finger parallel drag: view scale = 1 -> host wheel (both axes) | view scale > 1 -> pans the zoomed view locally
// DIRECT mode (tablets): the finger position is the pointer position.
// A pressed button is ALWAYS paired with a release, also on cancel.
(function (root) {
  const DEFAULTS = {
    tapMs: 260, longMs: 520, doubleMs: 320, doubleDist: 48,
    slop: 10, pinchSlop: 14, scrollSlop: 10,
    sens: 1.8, wheelK: 3, wheelMax: 2400, minScale: 1, maxScale: 6,
  };
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));

  function create(opts) {
    const cfg = Object.assign({}, DEFAULTS, opts || {});
    const emit = cfg.emit || (() => {});
    const base = cfg.base || (() => ({ left: 0, top: 0, width: 100, height: 100 }));
    const viewport = cfg.viewport || (() => { const b = base(); return { left: b.left, top: b.top, width: b.width, height: b.height }; });
    let mode = cfg.mode === 'direct' ? 'direct' : 'trackpad';

    const pointers = new Map();                  // id -> {x0,y0,x,y,t0}
    const cursor = { x: 0.5, y: 0.5 };           // virtual cursor (trackpad mode)
    const view = { scale: 1, tx: 0, ty: 0 };
    const held = new Set();                      // mouse buttons currently pressed
    let lastTap = null;                          // {t,x,y} of the last clean tap (for double tap + drag)
    let s = null;                                // current touch session

    const newSession = (t) => ({ t0: t, max: 0, moved: false, multi: false, long: false, armed: false,
      dragging: false, lx: 0, ly: 0, mode2: null, ref: null });

    function drawn() {
      const b = base();
      return { left: b.left + view.tx, top: b.top + view.ty, width: b.width * view.scale, height: b.height * view.scale };
    }
    const norm = (px, py) => {
      const r = drawn();
      return { x: clamp((px - r.left) / r.width, 0, 1), y: clamp((py - r.top) / r.height, 0, 1) };
    };

    function press(b) { held.add(b); emit({ type: 'down', b }); }
    function lift(b) { if (held.delete(b)) emit({ type: 'up', b }); }
    function liftAll() { for (const b of [...held]) lift(b); }
    function moveTo(x, y) { cursor.x = clamp(x, 0, 1); cursor.y = clamp(y, 0, 1); emit({ type: 'move', x: cursor.x, y: cursor.y }); }
    function clickAt(b, p) {            // p: current finger position, used in direct mode
      if (mode === 'direct' && p) { const n = norm(p.x, p.y); moveTo(n.x, n.y); } else moveTo(cursor.x, cursor.y);
      press(b); lift(b);
    }

    // ---- local view (zoom / pan), clamped so the picture can never be dragged out of reach ----
    function setView(scale, tx, ty) {
      const b = base(), v = viewport();
      scale = clamp(scale, cfg.minScale, cfg.maxScale);
      const W = b.width * scale, H = b.height * scale;
      let left = b.left + tx, top = b.top + ty;
      left = W <= v.width ? v.left + (v.width - W) / 2 : clamp(left, v.left + v.width - W, v.left);
      top = H <= v.height ? v.top + (v.height - H) / 2 : clamp(top, v.top + v.height - H, v.top);
      tx = left - b.left; ty = top - b.top;
      if (scale === view.scale && tx === view.tx && ty === view.ty) return;
      view.scale = scale; view.tx = tx; view.ty = ty;
      emit({ type: 'view', scale, tx, ty });
    }

    function pair() {
      const it = [...pointers.values()];
      const a = it[0], c = it[1];
      return { cx: (a.x + c.x) / 2, cy: (a.y + c.y) / 2, d: Math.hypot(a.x - c.x, a.y - c.y) };
    }

    function pointerDown(id, x, y, t) {
      if (pointers.has(id)) return;
      if (pointers.size === 0) s = newSession(t);
      if (!s) s = newSession(t);
      pointers.set(id, { x0: x, y0: y, x, y, t0: t });
      s.max = Math.max(s.max, pointers.size);
      if (pointers.size === 1) {
        s.lx = x; s.ly = y;
        if (lastTap && t - lastTap.t <= cfg.doubleMs && Math.hypot(x - lastTap.x, y - lastTap.y) <= cfg.doubleDist) {
          s.armed = true;                   // double tap + hold: the second touch presses the button right away
          if (mode === 'direct') { const n = norm(x, y); moveTo(n.x, n.y); } else moveTo(cursor.x, cursor.y);
          press(0);
        } else if (mode === 'direct') {
          const n = norm(x, y); moveTo(n.x, n.y);            // hover under the finger
        }
      } else {
        // a second finger always ends the one-finger gesture: let go of whatever it held
        liftAll();
        s.multi = true; s.armed = false; s.dragging = false; s.ref = null; s.mode2 = null;
      }
    }

    function pointerMove(id, x, y, t) {
      const p = pointers.get(id);
      if (!p || !s) return;
      p.x = x; p.y = y;
      if (pointers.size === 1 && !s.multi) {
        const total = Math.hypot(x - p.x0, y - p.y0);
        if (!s.moved) {
          if (total < cfg.slop) return;
          s.moved = true; s.lx = p.x0; s.ly = p.y0;
          if (mode === 'direct' && !s.armed) { const n = norm(p.x0, p.y0); moveTo(n.x, n.y); press(0); s.dragging = true; }
        }
        if (mode === 'direct') { const n = norm(x, y); moveTo(n.x, n.y); }
        else { const r = drawn(); moveTo(cursor.x + (x - s.lx) * cfg.sens / r.width, cursor.y + (y - s.ly) * cfg.sens / r.height); }
        s.lx = x; s.ly = y;
        return;
      }
      if (pointers.size !== 2) { s.ref = null; return; }
      const cur = pair();
      if (!s.ref) { s.ref = { cx: cur.cx, cy: cur.cy, d: cur.d, sx: cur.cx, sy: cur.cy, sd: cur.d }; return; }
      const r = s.ref;
      if (!s.mode2) {
        const dMove = Math.abs(cur.d - r.sd), cMove = Math.hypot(cur.cx - r.sx, cur.cy - r.sy);
        if (dMove >= cfg.pinchSlop && dMove >= cMove) s.mode2 = 'pinch';
        else if (cMove >= cfg.scrollSlop) s.mode2 = 'scroll';
        else return;
        s.moved = true;
        r.cx = cur.cx; r.cy = cur.cy; r.d = cur.d;     // start from here: no jump when the mode locks
        return;
      }
      if (s.mode2 === 'pinch') {
        const rect = drawn();
        const u = (r.cx - rect.left) / rect.width, w = (r.cy - rect.top) / rect.height;   // picture point under the old centre
        const ns = clamp(view.scale * (r.d > 0 ? cur.d / r.d : 1), cfg.minScale, cfg.maxScale);
        const b = base();
        const left = cur.cx - u * b.width * ns, top = cur.cy - w * b.height * ns;
        setView(ns, left - b.left, top - b.top);
      } else {
        if (view.scale > 1.001) {
          setView(view.scale, view.tx + (cur.cx - r.cx), view.ty + (cur.cy - r.cy));   // the picture follows the fingers, clamped to the screen
        } else {
          const dy = clamp(Math.round((cur.cy - r.cy) * cfg.wheelK), -cfg.wheelMax, cfg.wheelMax);    // finger down -> scroll up (dy > 0)
          const dx = clamp(Math.round(-(cur.cx - r.cx) * cfg.wheelK), -cfg.wheelMax, cfg.wheelMax);   // finger right -> scroll left (dx < 0)
          if (dx !== 0 || dy !== 0) emit({ type: 'wheel', dx, dy });
        }
      }
      r.cx = cur.cx; r.cy = cur.cy; r.d = cur.d;
    }

    function pointerUp(id, x, y, t) {
      const p = pointers.get(id);
      if (!p || !s) return;
      if (x != null) { p.x = x; p.y = y; }
      pointers.delete(id);
      if (pointers.size > 0) { s.ref = null; return; }
      const ss = s; s = null;
      if (ss.multi) {
        // two fingers touched down and up quickly without moving = right click
        if (ss.max === 2 && !ss.moved && t - ss.t0 <= cfg.tapMs + 90) {
          const m = { x: (p.x0 + p.x) / 2, y: (p.y0 + p.y) / 2 };
          clickAt(2, m);
        }
        lastTap = null;
        return;
      }
      if (ss.armed || ss.dragging) {
        if (mode === 'direct' && ss.moved) { const n = norm(p.x, p.y); moveTo(n.x, n.y); }
        liftAll();
        lastTap = ss.armed && !ss.moved ? { t, x: p.x, y: p.y } : null;
        return;
      }
      if (ss.long) { lastTap = null; return; }
      if (!ss.moved && t - ss.t0 <= cfg.tapMs) {
        clickAt(0, p);
        lastTap = { t, x: p.x, y: p.y };
      } else lastTap = null;
    }

    // call periodically (or once, longMs after the first touch) so a long press fires while the finger is still down
    function tick(t) {
      if (!s || s.long || s.moved || s.multi || s.armed || pointers.size !== 1) return;
      const p = [...pointers.values()][0];
      if (t - p.t0 < cfg.longMs) return;
      s.long = true;
      clickAt(2, p);
    }

    // pointercancel / blur / page hidden: never leave a button or key pressed on the host
    function cancel() {
      pointers.clear(); s = null; lastTap = null;
      liftAll();
      emit({ type: 'release' });
    }

    function resetView() { setView(1, 0, 0); }
    return {
      pointerDown, pointerMove, pointerUp, tick, cancel, resetView, setView,
      setMode(m) { mode = m === 'direct' ? 'direct' : 'trackpad'; cancel(); },
      get mode() { return mode; },
      get cursor() { return { x: cursor.x, y: cursor.y }; },
      setCursor(x, y) { cursor.x = clamp(x, 0, 1); cursor.y = clamp(y, 0, 1); },
      get view() { return { scale: view.scale, tx: view.tx, ty: view.ty }; },
      get heldButtons() { return [...held]; },
      get active() { return pointers.size > 0; },
      norm, drawn,
    };
  }

  root.ZGesture = { create, DEFAULTS };
})(typeof window !== 'undefined' ? window : globalThis);
