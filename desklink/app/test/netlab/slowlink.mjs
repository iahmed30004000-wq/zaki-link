// A slow / distant network in a box: TCP proxy with a rate limit and a delay per direction.
// usage: node slowlink.mjs <listenPort> <targetPort> up=<KB/s> down=<KB/s> delay=<ms each way> [queue=<KB>]
//   "up" = from the app that connects to this proxy towards the target (its upload), "down" = the other way.
// Point ONE app at ws://127.0.0.1:<listenPort> to give only that app a bad line.
import net from 'node:net';
const [listenPort, targetPort] = process.argv.slice(2, 4).map(Number);
const opt = Object.fromEntries(process.argv.slice(4).map((a) => a.split('=')));
const UP = Number(opt.up ?? 200) * 1024, DOWN = Number(opt.down ?? 5000) * 1024, DELAY = Number(opt.delay ?? 40), QUEUE = Number(opt.queue ?? 256) * 1024;
function pipe(src, dst, rate) {
  const q = []; let queued = 0, tokens = 0, last = Date.now();
  src.on('data', (buf) => { q.push({ buf, at: Date.now() + DELAY }); queued += buf.length; if (queued > QUEUE) src.pause(); });   // a full line pushes back on the sender, like a real one
  const timer = setInterval(() => {
    const now = Date.now(); tokens = Math.min(rate * 0.05, tokens + rate * (now - last) / 1000); last = now;
    while (q.length && q[0].at <= now && tokens >= 1) {
      const head = q[0]; const n = Math.min(head.buf.length, Math.floor(tokens));
      dst.write(head.buf.subarray(0, n)); tokens -= n; queued -= n;
      if (n === head.buf.length) q.shift(); else head.buf = head.buf.subarray(n);
    }
    if (queued < QUEUE / 2) src.resume();
  }, 5);
  const end = () => { clearInterval(timer); dst.destroy(); };
  src.on('close', end); src.on('error', end);
}
net.createServer((c) => { const s = net.connect(targetPort, '127.0.0.1'); s.on('error', () => c.destroy()); pipe(c, s, UP); pipe(s, c, DOWN); })
  .listen(listenPort, '127.0.0.1', () => console.log(`slow link :${listenPort} -> :${targetPort}  up ${UP / 1024} KB/s  down ${DOWN / 1024} KB/s  delay ${DELAY} ms each way`));
