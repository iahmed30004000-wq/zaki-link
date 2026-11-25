'use strict';
/* Direct (peer-to-peer) transport for one session: a WebRTC RTCPeerConnection with two data
 * channels. The relay stays the signaling channel and the permanent fallback; this class never
 * sends anything until start() (viewer) or a valid offer (host), and everything it does is
 * reversible: on any failure the state flips to 'relay' and the app keeps using the relay.
 *
 *   'ctl'   ordered, reliable: JSON text (input, ctrl, cursors + our own ping/pong)
 *   'media' ordered, reliable: video / audio frames, fragmented (one frame = whole or dropped)
 *
 * Media message = [u8 part][payload]   part: 0 whole, 1 first, 2 middle, 3 last (16 KB fragments).
 * All fragments of a frame are queued in one synchronous loop, so a frame is either sent whole
 * or not at all; the bufferedAmount gate is checked once, before the first fragment.
 *
 * Receive-side trust: only the two known channel labels are accepted, text is capped at 64 KB,
 * reassembly holds one frame at most (8 MB, viewer only: a host ignores inbound media), and nothing a peer says changes who it is (the app stamps
 * `from` itself). Host-side signaling limits: max 3 PCs, 1 offer / 5 s, SDP <= 16 KB, <= 40 ICE
 * candidates. Everything time-related is injectable so the logic is testable with a fake clock. */
(function () {
  const FRAG = 16 * 1024;
  const MAX_FRAME = 8 * 1024 * 1024;     // one reassembled frame a viewer accepts (JPEG at 4K quality is a few MB)
  const MAX_TEXT = 64 * 1024;
  const MAX_SDP = 16 * 1024;
  const MAX_CANDS = 40;
  const MAX_HOST_PCS = 3;
  const OFFER_GAP_MS = 5000;
  const CONNECT_TIMEOUT_MS = 8000;
  const PING_MS = 3000;
  const DEAD_MS = 8000;
  const MEDIA_IDLE_MS = 4000;            // viewer: no picture for this long -> ask for a fresh frame...
  const MEDIA_ANSWER_MS = 5000;          // ...and if none arrives either, the media path is stuck: back to the relay
  const MEDIA_HIGH = 256 * 1024;         // do not start a frame while more than this is still buffered (more is only lag)
  const RETRY_MS = [30000, 120000, 300000];
  const COOLDOWN_MS = 300000;            // after the last retry failed: try again from scratch this much later
  const MIN_RESTART_MS = 5000;           // retryNow() (a caps change) is ignored when an attempt started this recently
  const CTL_HIGH = 256 * 1024;           // above this much queued on ctl, cursor/move messages are dropped
  const CTL_STALL_MS = 3000;             // ...and if it stays above for this long the direct path is declared dead
  const MAX_EXTRA_CHANNELS = 4;          // channels a peer may open beyond ctl/media before we give up on it
  const STABLE_MS = 120000;              // a direct link that lived this long earns fresh retries
  const LABELS = new Set(['ctl', 'media']);

  const defaultTimers = {
    setTimeout: (f, ms) => globalThis.setTimeout(f, ms),
    clearTimeout: (h) => globalThis.clearTimeout(h),
    setInterval: (f, ms) => globalThis.setInterval(f, ms),
    clearInterval: (h) => globalThis.clearInterval(h),
  };

  /** Hosts share this: at most MAX_HOST_PCS live PCs per device. */
  const sharedRegistry = { count: 0 };

  /** Our SDP only ever has an SCTP data-channel section: refuse audio/video (or any other) m-lines. */
  function dataOnlySdp(sdp) {
    let sections = 0;
    for (const line of sdp.split(/\r?\n/)) {
      if (!line.startsWith('m=')) continue;
      if (!line.startsWith('m=application ') || ++sections > 1) return false;
    }
    return sections === 1;
  }

  function validCandidate(c) {
    return c && typeof c === 'object' && typeof c.candidate === 'string' && c.candidate.length <= 512
      && (c.sdpMid == null || (typeof c.sdpMid === 'string' && c.sdpMid.length <= 64))
      && (c.sdpMLineIndex == null || Number.isInteger(c.sdpMLineIndex));
  }

  class Direct {
    /**
     * @param {object} o
     * @param {'viewer'|'host'} o.role
     * @param {(msg:object)=>void} o.signal          send {op, ...} to the peer through the relay
     * @param {(msg:object)=>void} o.onCtlMessage    parsed JSON from the ctl channel (not our ping/pong)
     * @param {(buf:ArrayBuffer)=>void} o.onMediaMessage  one reassembled media frame
     * @param {(state:string, prev:string)=>void} o.onState  'relay' | 'connecting' | 'direct'
     * @param {object[]} [o.iceServers]
     * @param {()=>number} [o.now]
     * @param {object} [o.timers]
     * @param {()=>boolean} [o.canRetry]
     * @param {{count:number}} [o.registry]          host PC counter (default: shared by the whole page)
     * @param {number} [o.maxHostPcs]
     * @param {Function} [o.RTCPeerConnection]
     */
    constructor(o) {
      this.role = o.role;
      this.signal = o.signal || (() => {});
      this.onCtlMessage = o.onCtlMessage || (() => {});
      this.onMediaMessage = o.onMediaMessage || (() => {});
      this.onState = o.onState || (() => {});
      // viewer only: "the picture has been quiet, ask the peer for a frame"; false = no frame can be expected now
      this.onMediaIdle = o.onMediaIdle || null;
      this.lastMediaRx = 0;
      this.mediaProbeAt = 0;
      this.iceServers = Array.isArray(o.iceServers) ? o.iceServers : [];
      this.now = o.now || (() => Date.now());
      this.timers = o.timers || defaultTimers;
      this.canRetry = o.canRetry || (() => true);
      this.registry = o.registry || sharedRegistry;
      this.maxHostPcs = o.maxHostPcs || MAX_HOST_PCS;
      this.PC = o.RTCPeerConnection || globalThis.RTCPeerConnection;
      this.state = 'relay';
      this.dead = false;           // teardown() was called: never start again
      this.pc = null;
      this.ctl = null;
      this.media = null;
      this.n = 0;                  // attempt id, carried in every signaling message
      this.attempts = 0;           // connection attempts made by a viewer (1st + retries)
      this.retryTimer = null;
      this.connectTimer = null;
      this.pingTimer = null;
      this.lastRx = 0;
      this.directSince = 0;
      this.lastOfferAt = -Infinity;
      this.pendingIce = [];
      this.remoteSet = false;
      this.answered = false;
      this.candsSeen = 0;
      this.counted = false;        // this instance holds a slot in the host registry
      this.rx = { parts: null, size: 0 };
      this.scratch = new Uint8Array(1 + FRAG);
      this.lastRetryDelay = 0;
      this.lastAttemptAt = -Infinity;
      this.ctlStallSince = 0;
      this.extraChannels = 0;
      this.stats = { framesSent: 0, framesDropped: 0, framesRecv: 0, ctlSent: 0, ctlRecv: 0, ctlDropped: 0, fails: 0 };
    }

    static supported() { return typeof globalThis.RTCPeerConnection === 'function'; }

    /* ---------------------------------------------------------------- state */
    _setState(s) {
      if (this.state === s) return;
      const prev = this.state;
      this.state = s;
      try { this.onState(s, prev); } catch { /* the app's problem */ }
    }

    /** True while frames/ctl messages can go over the direct path. */
    get open() {
      return this.state === 'direct' && this.ctl?.readyState === 'open' && this.media?.readyState === 'open';
    }

    /* ---------------------------------------------------------------- viewer */
    /** Viewer: first attempt. Safe to call again after teardown() has not been called. */
    start() {
      if (this.dead || this.role !== 'viewer' || this.pc || !this.PC) return;
      this.attempts = 0;
      this._attempt();
    }

    /** Viewer: something changed (e.g. the peer toggled its settings): forget the failed attempts and try now. */
    retryNow() {
      if (this.dead || this.role !== 'viewer' || this.pc || !this.PC) return;
      if (this.now() - this.lastAttemptAt < MIN_RESTART_MS) return;
      this.timers.clearTimeout(this.retryTimer);
      this.attempts = 0;
      this._attempt();
    }

    _attempt() {
      this.retryTimer = null;
      if (this.dead || this.pc || !this.canRetry()) return;
      this.lastAttemptAt = this.now();
      this.attempts++;
      this.n++;
      this._setState('connecting');
      let pc;
      try {
        pc = this._newPc();
        this.ctl = pc.createDataChannel('ctl', { ordered: true });
        this.media = pc.createDataChannel('media', { ordered: true });
        this._wireChannel(this.ctl);
        this._wireChannel(this.media);
      } catch { this._fail('create'); return; }
      const n = this.n;
      this.connectTimer = this.timers.setTimeout(() => { if (this.n === n && this.state !== 'direct') this._fail('connect-timeout'); }, CONNECT_TIMEOUT_MS);
      pc.createOffer()
        .then((offer) => (this.pc === pc ? pc.setLocalDescription(offer) : null))
        .then(() => {
          if (this.pc !== pc || !pc.localDescription) return;
          this.signal({ op: 'offer', n, sdp: pc.localDescription.sdp });
        })
        .catch(() => { if (this.pc === pc) this._fail('offer'); });
    }

    /* ---------------------------------------------------------------- common */
    _newPc() {
      if (this.role === 'host') {
        if (this.registry.count >= this.maxHostPcs) throw new Error('too many peer connections');
        this.registry.count++;
        this.counted = true;
      }
      const pc = new this.PC({ iceServers: this.iceServers, bundlePolicy: 'max-bundle' });
      this.pc = pc;
      this.pendingIce = [];
      this.remoteSet = false;
      this.answered = false;
      this.candsSeen = 0;
      this.extraChannels = 0;
      this.ctlStallSince = 0;
      pc.onicecandidate = (ev) => {
        if (this.pc !== pc || !ev.candidate) return;
        const c = ev.candidate;
        this.signal({ op: 'ice', n: this.n, c: { candidate: c.candidate, sdpMid: c.sdpMid, sdpMLineIndex: c.sdpMLineIndex } });
      };
      const bad = () => { if (this.pc === pc) this._fail('ice'); };
      pc.onconnectionstatechange = () => { if (pc.connectionState === 'failed' || pc.connectionState === 'closed') bad(); };
      pc.oniceconnectionstatechange = () => { if (pc.iceConnectionState === 'failed' || pc.iceConnectionState === 'closed') bad(); };
      pc.ondatachannel = (ev) => {
        const ch = ev.channel;
        // the viewer creates both channels itself and accepts none; the host accepts exactly one ctl and one media
        if (this.pc !== pc || this.role !== 'host' || !LABELS.has(ch.label) || this[ch.label]) {
          try { ch.close(); } catch { /* ignore */ }
          if (this.pc === pc && ++this.extraChannels > MAX_EXTRA_CHANNELS) this._fail('too-many-channels');
          return;
        }
        this[ch.label] = ch;
        this._wireChannel(ch);
      };
      return pc;
    }

    _wireChannel(ch) {
      const pc = this.pc;
      ch.binaryType = 'arraybuffer';
      ch.onopen = () => { if (this.pc === pc) this._maybeUp(); };
      ch.onclose = () => { if (this.pc === pc) this._fail('channel-closed'); };
      ch.onerror = () => {};
      ch.onmessage = (ev) => { if (this.pc === pc) (ch === this.ctl ? this._onCtl(ev.data) : this._onMedia(ev.data)); };
      if (ch.readyState === 'open') this._maybeUp();
    }

    _maybeUp() {
      if (this.state === 'direct' || this.ctl?.readyState !== 'open' || this.media?.readyState !== 'open') return;
      this.timers.clearTimeout(this.connectTimer);
      this.connectTimer = null;
      this.lastRx = this.now();
      this.directSince = this.now();
      this.lastMediaRx = this.now();
      this.mediaProbeAt = 0;
      this.timers.clearInterval(this.pingTimer);
      this.pingTimer = this.timers.setInterval(() => this._tick(), PING_MS);
      this._setState('direct');
    }

    _tick() {
      if (this.state !== 'direct') return;
      if (this.now() - this.lastRx > DEAD_MS) return this._fail('ping-timeout');
      if (!this._ctlSend(JSON.stringify({ t: 'p2p', k: 'ping' }))) return this._fail('ping-send');
      return this._watchMedia();
    }

    // The pings travel on 'ctl' and can keep flowing while 'media' is stuck: a still screen also sends nothing,
    // so silence alone proves nothing - a requested frame that never arrives does.
    _watchMedia() {
      if (this.role !== 'viewer' || !this.onMediaIdle) return;
      const t = this.now();
      if (this.mediaProbeAt) { if (t - this.mediaProbeAt >= MEDIA_ANSWER_MS) this._fail('media-stalled'); return; }
      if (t - this.lastMediaRx < MEDIA_IDLE_MS) return;
      let asked = false;
      try { asked = this.onMediaIdle() !== false; } catch { /* the app's problem */ }
      if (asked) this.mediaProbeAt = t; else this.lastMediaRx = t;
    }

    _ctlSend(text) {
      try {
        if (this.ctl?.readyState !== 'open') return false;
        this.ctl.send(text);
        return true;
      } catch { return false; }
    }

    /** Signaling from the peer ({op, n, sdp|c}). */
    handleSignal(m) {
      if (this.dead || !m || typeof m !== 'object') return;
      switch (m.op) {
        case 'offer': return this.role === 'host' ? this._onOffer(m) : undefined;
        case 'answer': return this.role === 'viewer' ? this._onAnswer(m) : undefined;
        case 'ice': return this._onIce(m);
        case 'end': return this._onEnd(m);
        default: return undefined;
      }
    }

    _onOffer(m) {
      if (typeof m.sdp !== 'string' || m.sdp.length > MAX_SDP || !Number.isInteger(m.n) || !this.PC) return;
      const t = this.now();
      if (t - this.lastOfferAt < OFFER_GAP_MS) return;          // 1 offer / 5 s per session
      this.lastOfferAt = t;
      // data-channel-only: an offer that asks for audio/video m-lines is not ours (and would allocate media machinery)
      if (!dataOnlySdp(m.sdp)) { this.signal({ op: 'end', n: m.n, reason: 'bad-sdp' }); return; }
      if (this.pc) this._closePc();                              // a new attempt replaces the old one
      if (this.registry.count >= this.maxHostPcs) {
        this._setState('relay');                                  // the replaced pc is gone: do not stay 'direct' without one
        this.signal({ op: 'end', n: m.n, reason: 'busy' });
        return;
      }
      this.n = m.n;
      this._setState('connecting');
      let pc;
      try { pc = this._newPc(); } catch { this._fail('create'); return; }
      const n = m.n;
      this.connectTimer = this.timers.setTimeout(() => { if (this.n === n && this.state !== 'direct') this._fail('connect-timeout'); }, CONNECT_TIMEOUT_MS);
      pc.setRemoteDescription({ type: 'offer', sdp: m.sdp })
        .then(() => { if (this.pc !== pc) return null; this.remoteSet = true; return pc.createAnswer(); })
        .then((answer) => (answer && this.pc === pc ? pc.setLocalDescription(answer) : null))
        .then(() => {
          if (this.pc !== pc || !pc.localDescription) return;
          this.signal({ op: 'answer', n, sdp: pc.localDescription.sdp });
          this._flushIce(pc);
        })
        .catch(() => { if (this.pc === pc) this._fail('answer'); });
    }

    _onAnswer(m) {
      const pc = this.pc;
      if (!pc || m.n !== this.n || typeof m.sdp !== 'string' || m.sdp.length > MAX_SDP || this.answered) return;
      if (!dataOnlySdp(m.sdp)) { this._fail('bad-sdp'); return; }
      this.answered = true;
      pc.setRemoteDescription({ type: 'answer', sdp: m.sdp })
        .then(() => { if (this.pc !== pc) return; this.remoteSet = true; this._flushIce(pc); })
        .catch(() => { if (this.pc === pc) this._fail('answer'); });
    }

    _onIce(m) {
      const pc = this.pc;
      if (!pc || m.n !== this.n || !validCandidate(m.c)) return;
      if (++this.candsSeen > MAX_CANDS) return;
      if (!this.remoteSet) { this.pendingIce.push(m.c); return; }
      pc.addIceCandidate(m.c).catch(() => {});
    }

    _flushIce(pc) {
      if (this.pc !== pc || !this.remoteSet) return;
      for (const c of this.pendingIce.splice(0)) pc.addIceCandidate(c).catch(() => {});
    }

    _onEnd(m) {
      if (m.n !== this.n || !this.pc) return;
      // the peer gave up on this attempt (or the host is full): back to the relay
      this._fail(this.role === 'viewer' && m.reason === 'busy' ? 'busy' : 'peer-end', { quiet: true });
    }

    /* ---------------------------------------------------------------- receive */
    _onCtl(data) {
      if (typeof data !== 'string' || data.length > MAX_TEXT) return;
      let m;
      try { m = JSON.parse(data); } catch { return; }
      if (!m || typeof m !== 'object') return;
      this.lastRx = this.now();
      this.stats.ctlRecv++;
      if (m.t === 'p2p') {
        if (m.k === 'ping') this._ctlSend(JSON.stringify({ t: 'p2p', k: 'pong' }));
        return;
      }
      try { this.onCtlMessage(m); } catch { /* the app's problem */ }
    }

    _onMedia(data) {
      // only a viewer consumes media; a host never expects any, so a peer pushing frames at it costs nothing
      if (this.role !== 'viewer' || !(data instanceof ArrayBuffer) || data.byteLength < 2) return;
      this.lastRx = this.now();
      this.lastMediaRx = this.lastRx;
      this.mediaProbeAt = 0;
      const u8 = new Uint8Array(data);
      const part = u8[0];
      const rx = this.rx;
      if (part === 0) {
        rx.parts = null; rx.size = 0;
        return this._deliver(data.slice(1));
      }
      if (part === 1) { rx.parts = [u8.subarray(1)]; rx.size = u8.length - 1; return undefined; }   // a new frame discards any half-built one
      if (!rx.parts) return undefined;                                                          // middle/last of a frame we never saw the start of
      rx.size += u8.length - 1;
      if (rx.size > MAX_FRAME) { rx.parts = null; rx.size = 0; return undefined; }
      rx.parts.push(u8.subarray(1));
      if (part !== 3) return undefined;
      const out = new Uint8Array(rx.size);
      let at = 0;
      for (const p of rx.parts) { out.set(p, at); at += p.length; }
      rx.parts = null; rx.size = 0;
      return this._deliver(out.buffer);
    }

    _deliver(buf) {
      this.stats.framesRecv++;
      try { this.onMediaMessage(buf); } catch { /* the app's problem */ }
    }

    /* ---------------------------------------------------------------- send */
    /** Send a JSON message over ctl. Returns false when the direct path is not usable (use the relay). */
    sendCtl(obj) {
      if (!this.open) return false;
      const text = JSON.stringify(obj);
      if (text.length > MAX_TEXT) return false;
      if (this.ctl.bufferedAmount > CTL_HIGH) {
        // the direct path is backed up: pointer moves and cursor lists are worthless late, so drop them
        // (answering true: the message was handled, it must NOT also go over the relay). Key/button ups,
        // key downs and everything else are kept so nothing can stay held; a path that stays backed up falls back.
        const t = this.now();
        if (!this.ctlStallSince) this.ctlStallSince = t;
        if (t - this.ctlStallSince > CTL_STALL_MS) { this._fail('ctl-stalled'); return false; }
        if (obj.t === 'cursors' || (obj.t === 'input' && obj.k === 'mm')) { this.stats.ctlDropped++; return true; }
      } else this.ctlStallSince = 0;
      const ok = this._ctlSend(text);
      if (ok) this.stats.ctlSent++;
      return ok;
    }

    /** Send one frame over the media channel: whole or not at all. Returns false when it was NOT
     *  sent (not open / buffer over the limit / send error): the caller drops the frame and asks for
     *  a key frame - it must not also send it over the relay (the two paths would reorder). */
    sendMedia(data, limit = MEDIA_HIGH) {
      const ch = this.media;
      if (!this.open || ch.bufferedAmount > limit) { this.stats.framesDropped++; return false; }
      const src = data instanceof Uint8Array ? data : new Uint8Array(data);
      try {
        if (src.length <= FRAG) {
          const one = new Uint8Array(1 + src.length);
          one[0] = 0; one.set(src, 1);
          ch.send(one);
        } else {
          const buf = this.scratch;       // send() copies synchronously, so one scratch buffer is enough
          for (let at = 0; at < src.length; at += FRAG) {
            const end = Math.min(src.length, at + FRAG);
            buf[0] = at === 0 ? 1 : end === src.length ? 3 : 2;
            buf.set(src.subarray(at, end), 1);
            ch.send(end - at === FRAG ? buf : buf.subarray(0, 1 + end - at));
          }
        }
      } catch { this.stats.framesDropped++; return false; }
      this.stats.framesSent++;
      return true;
    }

    /* ---------------------------------------------------------------- failure / teardown */
    _closePc() {
      this.timers.clearTimeout(this.connectTimer); this.connectTimer = null;
      this.timers.clearInterval(this.pingTimer); this.pingTimer = null;
      const pc = this.pc, ctl = this.ctl, media = this.media;
      this.pc = null; this.ctl = null; this.media = null;
      this.pendingIce = []; this.remoteSet = false; this.rx = { parts: null, size: 0 }; this.ctlStallSince = 0;
      for (const ch of [ctl, media]) {
        if (!ch) continue;
        ch.onopen = ch.onclose = ch.onerror = ch.onmessage = null;
        try { ch.close(); } catch { /* ignore */ }
      }
      if (pc) {
        pc.onicecandidate = pc.onconnectionstatechange = pc.oniceconnectionstatechange = pc.ondatachannel = null;
        try { pc.close(); } catch { /* ignore */ }
      }
      if (this.counted) { this.registry.count = Math.max(0, this.registry.count - 1); this.counted = false; }
    }

    /** Back to the relay; a viewer schedules a retry with backoff (30 s, 2 min, 5 min). */
    _fail(reason, { quiet = false } = {}) {
      if (this.dead || (!this.pc && this.state === 'relay')) return;
      const wasDirect = this.state === 'direct';
      if (!quiet && !wasDirect) this.stats.fails++;
      if (wasDirect && this.now() - this.directSince > STABLE_MS) this.attempts = 0;   // it was a good link: fresh retries
      if (!quiet) this.signal({ op: 'end', n: this.n, reason });
      this._closePc();
      this._setState('relay');
      if (this.role !== 'viewer') return;
      // attempts counts every try; the first try plus 3 retries, then one long cool-down and a fresh round
      // (a full host is treated the same way: wait the cool-down, then ask again)
      // a direct path that stops carrying the picture is not worth retrying soon: stay on the relay for the cool-down
      const exhausted = reason === 'busy' || reason === 'media-stalled' || this.attempts - 1 >= RETRY_MS.length;
      if (exhausted) this.attempts = 0;
      const delay = exhausted ? COOLDOWN_MS : RETRY_MS[Math.max(0, this.attempts - 1)];
      this.lastRetryDelay = delay;
      this.timers.clearTimeout(this.retryTimer);
      this.retryTimer = this.timers.setTimeout(() => this._attempt(), delay);
    }

    /** Close everything and detach all handlers. The instance is unusable afterwards. */
    teardown({ notify = true } = {}) {
      if (this.dead) return;
      const had = !!this.pc;
      this.dead = true;
      this.timers.clearTimeout(this.retryTimer); this.retryTimer = null;
      if (had && notify) { try { this.signal({ op: 'end', n: this.n, reason: 'close' }); } catch { /* ignore */ } }
      this._closePc();
      const prev = this.state;
      this.state = 'relay';
      if (prev !== 'relay') { try { this.onState('relay', prev); } catch { /* ignore */ } }
      this.onCtlMessage = this.onMediaMessage = this.onState = this.signal = () => {};
    }
  }

  Direct.MAX_HOST_PCS = MAX_HOST_PCS;
  Direct.sharedRegistry = sharedRegistry;
  Direct.LIMITS = { FRAG, MAX_TEXT, MAX_SDP, MAX_CANDS, OFFER_GAP_MS, CONNECT_TIMEOUT_MS, PING_MS, DEAD_MS, MEDIA_HIGH, RETRY_MS };
  globalThis.ZLDirect = Direct;
})();
