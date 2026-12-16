// The download page: reads the app feed of the same relay and shows the newest APK. Nothing is sent anywhere else.
const ok = (f) => typeof f === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,120}\.apk$/.test(f);
const link = document.getElementById('dl');
const state = document.getElementById('dl-state');
const meta = document.getElementById('dl-meta');
fetch('/update/files/android.json', { cache: 'no-store' })
  .then((r) => (r.ok ? r.json() : Promise.reject(new Error('feed'))))
  .then((j) => {
    if (!ok(j.file)) throw new Error('file');
    link.href = '/update/files/' + encodeURIComponent(j.file);
    link.textContent = typeof j.version === 'string' ? 'تحميل التطبيق (نسخة ' + j.version.slice(0, 20) + ')' : 'تحميل التطبيق';
    link.hidden = false;
    state.hidden = true;
    const mb = Number.isFinite(j.size) ? (j.size / 1048576).toFixed(1) + ' ميغا' : '';
    meta.textContent = [mb, 'بصمة الملف (SHA-256) للمقارنة: ' + String(j.sha256 || '').slice(0, 64)].filter(Boolean).join(' · ');
    meta.hidden = false;
  })
  .catch(() => { state.textContent = 'ما قدرنا نجيب آخر نسخة هلق. جرّب بعد شوي.'; });
