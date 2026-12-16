'use strict';
/* Two-way voice chat for one session (both directions, mic -> Opus -> relay kind 6).
 *
 * Two layers:
 *  - ZLVoice.Call    : the consent state machine for ONE session. Pure logic (no DOM, no audio), so it is
 *                      unit tested in Node. Nobody's microphone opens until the other side said yes.
 *  - ZLVoice.Engine  : mic capture + Opus encode, decode + playback, shared by all sessions of this app.
 *
 * Wire: JSON {t:'voice', op:'req'|'ok'|'no'|'end'|'mute', on?}  and binary [u32 peer][u8 6][Opus 20 ms, mono].
 * Voice always uses the relay (never the direct channel): ~4 KB/s, and a reliable ordered channel would
 * add head-of-line delay. The relay drops voice for a backed-up peer instead of queueing it.
 *
 *   off --request--> asking --ok--> on          off --req from peer--> ringing --accept--> on
 *   asking --no / timeout--> off                 ringing --reject / timeout--> off          any --end--> off
 * If both sides ask at the same moment, that counts as both agreeing. */
(function (root) {
  const ASK_MS = 30000;
  const FRAME_BYTES_MAX = 1500;           // one 20 ms Opus frame is far below this; anything bigger is not ours
  const SEND_BUFFER_MAX = 128 * 1024;     // do not feed a backed-up socket: voice that arrives late is worse than none

  class Call {
    // io: { send(obj), emit(event), timers? }
    constructor(io) {
      this.io = io;
      this.state = 'off';
      this.peerMuted = false;
      this.timer = null;
      this.timers = io.timers ?? { set: (f, ms) => setTimeout(f, ms), clear: (h) => clearTimeout(h) };
    }
    get active() { return this.state === 'on'; }
    _arm(next) {
      this.timers.clear(this.timer); this.timer = null;
      if (next) this.timer = this.timers.set(() => {
        this.timer = null;
        if (this.state === 'asking') { this.state = 'off'; this.io.send({ op: 'end' }); this.io.emit('timeout'); }
        else if (this.state === 'ringing') { this.state = 'off'; this.io.send({ op: 'no' }); this.io.emit('missed'); }
      }, ASK_MS);
    }
    _on() { this.state = 'on'; this.peerMuted = false; this._arm(false); this.io.emit('start'); }
    request() {
      if (this.state === 'on' || this.state === 'asking') return false;
      if (this.state === 'ringing') return this.accept();
      this.state = 'asking'; this._arm(true);
      this.io.send({ op: 'req' });
      this.io.emit('asking');
      return true;
    }
    accept() {
      if (this.state !== 'ringing') return false;
      this.io.send({ op: 'ok' });
      this._on();
      return true;
    }
    reject() {
      if (this.state !== 'ringing') return false;
      this.state = 'off'; this._arm(false);
      this.io.send({ op: 'no' });
      this.io.emit('rejected');
      return true;
    }
    stop() {
      if (this.state === 'off') return false;
      const was = this.state;
      this.state = 'off'; this._arm(false);
      this.io.send({ op: 'end' });
      this.io.emit(was === 'on' ? 'stopped' : 'cancelled');
      return true;
    }
    setMuted(on) { if (this.state === 'on') this.io.send({ op: 'mute', on: !!on }); }
    // a message from the peer (already authenticated by the session it came through)
    onMessage(m) {
      switch (m && m.op) {
        case 'req':
          if (this.state === 'off') { this.state = 'ringing'; this._arm(true); this.io.emit('ring'); }
          else if (this.state === 'asking') { this.io.send({ op: 'ok' }); this._on(); }   // crossed requests
          else if (this.state === 'on') this.io.send({ op: 'ok' });                      // peer restarted its side
          break;
        case 'ok':
          if (this.state === 'asking') this._on();
          break;
        case 'no':
          if (this.state === 'asking') { this.state = 'off'; this._arm(false); this.io.emit('denied'); }
          break;
        case 'end':
          if (this.state !== 'off') { const was = this.state; this.state = 'off'; this._arm(false); this.io.emit(was === 'ringing' ? 'missed' : 'stopped'); }
          break;
        case 'mute':
          if (this.state === 'on') { this.peerMuted = m.on === true; this.io.emit('peer-mute'); }
          break;
        default: break;
      }
    }
    dispose() { this._arm(false); this.state = 'off'; }
  }

  const supported = () => typeof AudioEncoder !== 'undefined' && typeof AudioDecoder !== 'undefined'
    && typeof AudioContext !== 'undefined' && typeof MediaStreamTrackProcessor !== 'undefined'
    && !!navigator.mediaDevices?.getUserMedia;

  /* deps: { sessions(): iterable of {id, voice: Call}, sendBin(session, ArrayBuffer): bool, onMicError(err), onLevel?(session) } */
  class Engine {
    constructor(deps) {
      this.d = deps;
      this.mic = null;           // { stream, track, reader, enc } while the microphone is open
      this.starting = null;
      this.lockHeld = false; this.lockWanted = false; this.lockRelease = null;   // the Web Lock held while a call is on (see _hold)
      this.muted = false;
      this.ctx = null; this.gain = null;
      this.rx = new Map();       // session id -> { dec, next, ts }
    }
    _ctx() {
      if (!this.ctx) {
        this.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
        this.gain = this.ctx.createGain();
        this.gain.connect(this.ctx.destination);
        // a minimised / hidden window must not end the call: if the engine suspends the sound, take it back while a call is on
        this.ctx.onstatechange = () => {
          const c = this.ctx;
          if (c && this.anyOn() && c.state !== 'running' && c.state !== 'closed') c.resume().catch(() => {});
        };
      }
      this.ctx.resume().catch(() => {});
      return this.ctx;
    }
    // the mic is open exactly while some session is in the 'on' state
    anyOn() { for (const s of this.d.sessions()) if (s.voice?.active) return true; return false; }
    async sync() {
      if (this.anyOn()) { this._ctx(); this._hold(true); if (!this.mic && !this.starting) await this._openMic(); }
      else { this._closeMic(); this._hold(false); }
      for (const id of [...this.rx.keys()]) {
        const s = [...this.d.sessions()].find((x) => x.id === id);
        if (!s || !s.voice?.active) this.dropRx(id);
      }
    }
    // a Web Lock held for as long as a call is on: the page is not frozen or throttled to sleep behind other windows, in the tray or minimised
    _hold(on) {
      this.lockWanted = on;
      if (on) {
        const nav = typeof navigator !== 'undefined' ? navigator : null;
        if (this.lockHeld || !nav?.locks?.request) return;
        this.lockHeld = true;
        nav.locks.request('zl-voice-call', () => new Promise((res) => {
          if (!this.lockWanted) { this.lockHeld = false; res(); return; }   // the call ended while the lock was being granted
          this.lockRelease = res;
        })).catch(() => { this.lockHeld = false; });
      } else if (this.lockRelease) {
        const r = this.lockRelease; this.lockRelease = null; this.lockHeld = false;
        r();
      }
    }
    async _openMic() {
      this.starting = (async () => {
        let stream, enc, reader;
        try {
          stream = await navigator.mediaDevices.getUserMedia({ audio: {
            echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1, sampleRate: 48000 } });
          const track = stream.getAudioTracks()[0];
          if (!track) throw new Error('no audio track');
          const cfg = { codec: 'opus', sampleRate: 48000, numberOfChannels: 1, bitrate: 32000 };
          let conf = { ...cfg, opus: { application: 'voip', signal: 'voice', frameDuration: 20000, usedtx: false } };
          try { if (!(await AudioEncoder.isConfigSupported(conf)).supported) conf = cfg; } catch { conf = cfg; }
          enc = new AudioEncoder({ output: (c) => this._out(c), error: () => this._fail(new Error('encoder')) });
          enc.configure(conf);
          reader = new MediaStreamTrackProcessor({ track }).readable.getReader();
          if (!this.anyOn()) { stream.getTracks().forEach((x) => x.stop()); try { enc.close(); } catch { /* closed */ } return; }   // ended while the prompt was open
          this.mic = { stream, track, reader, enc };
          track.enabled = !this.muted;
          track.addEventListener('ended', () => this._fail(new Error('mic lost')));
          this._pump(this.mic);
        } catch (e) {
          try { stream?.getTracks().forEach((x) => x.stop()); } catch { /* stopped */ }
          try { enc?.close(); } catch { /* closed */ }
          this.d.onMicError(e);
        } finally { this.starting = null; }
      })();
      await this.starting;
    }
    async _pump(mic) {
      try {
        for (;;) {
          const { value: ad, done } = await mic.reader.read();
          if (done) break;
          if (mic !== this.mic) { ad?.close(); break; }
          if (!this.muted && mic.enc.state === 'configured' && mic.enc.encodeQueueSize < 8) { try { mic.enc.encode(ad); } catch { /* closed */ } }
          ad.close();
        }
      } catch { /* track stopped */ }
    }
    _fail(e) { this._closeMic(); this.d.onMicError(e); }
    _closeMic() {
      this.muted = false;   // a new call always starts with the mic live (and visibly so)
      const m = this.mic; this.mic = null;
      if (!m) return;
      try { m.reader.cancel(); } catch { /* done */ }
      try { m.stream.getTracks().forEach((x) => x.stop()); } catch { /* stopped */ }
      try { m.enc.close(); } catch { /* closed */ }
    }
    setMuted(on) {
      this.muted = !!on;
      if (this.mic) this.mic.track.enabled = !on;   // also silences the OS "microphone in use" level
    }
    _out(chunk) {
      if (chunk.byteLength > FRAME_BYTES_MAX) return;
      for (const s of this.d.sessions()) {
        if (!s.voice?.active) continue;
        const buf = new ArrayBuffer(5 + chunk.byteLength);
        const dv = new DataView(buf);
        dv.setUint32(0, s.id); dv.setUint8(4, 6);
        chunk.copyTo(new Uint8Array(buf, 5));
        this.d.sendBin(s, buf);
      }
    }
    // an incoming voice frame from session s
    onPacket(s, buf) {
      if (!s.voice?.active || buf.byteLength < 6 || buf.byteLength > 5 + FRAME_BYTES_MAX) return;
      let r = this.rx.get(s.id);
      if (!r) {
        const ctx = this._ctx();
        const dec = new AudioDecoder({ output: (ad) => this._play(r, ctx, ad), error: () => this.dropRx(s.id) });
        dec.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 1 });
        r = { dec, next: 0, ts: 0 };
        this.rx.set(s.id, r);
      }
      if (r.dec.decodeQueueSize > 10) return;
      r.ts += 20000;
      try { r.dec.decode(new EncodedAudioChunk({ type: 'key', timestamp: r.ts, data: new Uint8Array(buf, 5) })); } catch { this.dropRx(s.id); }
    }
    _play(r, ctx, ad) {
      try {
        const n = ad.numberOfFrames;
        const b = ctx.createBuffer(1, n, 48000);
        const tmp = new Float32Array(n);
        ad.copyTo(tmp, { planeIndex: 0, format: 'f32-planar' });
        b.copyToChannel(tmp, 0);
        const src = ctx.createBufferSource();
        src.buffer = b; src.connect(this.gain);
        const now = ctx.currentTime;
        if (r.next < now + 0.02 || r.next > now + 0.5) r.next = now + 0.1;   // ~100 ms jitter buffer (relay + Wi-Fi), resync after a stall
        src.start(r.next);
        r.next += n / 48000;
      } finally { ad.close(); }
    }
    dropRx(id) {
      const r = this.rx.get(id); this.rx.delete(id);
      try { r?.dec.close(); } catch { /* closed */ }
    }
    dispose() { this._closeMic(); this._hold(false); for (const id of [...this.rx.keys()]) this.dropRx(id); try { this.ctx?.close(); } catch { /* closed */ } this.ctx = null; }
  }

  const api = { Call, Engine, supported, ASK_MS, FRAME_BYTES_MAX };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.ZLVoice = api;
})(typeof window !== 'undefined' ? window : globalThis);
