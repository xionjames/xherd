// xherd service worker: shows pushed notices and opens the app on click.
// No fetch handler: the page is never cached or intercepted.
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));

self.addEventListener('push', (e) => {
  let d = {};
  try {
    d = e.data ? e.data.json() : {};
  } catch (_) {}
  e.waitUntil(
    self.registration.showNotification(d.title || 'xherd', {
      body: d.body || '',
      tag: d.tag,
      icon: '/icon-192.png',
      data: { url: typeof d.url === 'string' ? d.url : '/' },
    }),
  );
});

self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  let url;
  try {
    url = new URL((e.notification.data && e.notification.data.url) || '/', self.location.origin);
  } catch (_) {
    return;
  }
  if (url.origin !== self.location.origin) return;
  e.waitUntil(
    self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((list) => {
      const c = list.find((w) => new URL(w.url).origin === url.origin);
      if (c) {
        c.postMessage({ type: 'xherd-open', url: url.pathname + url.search + url.hash });
        return c.focus();
      }
      return self.clients.openWindow(url.href);
    }),
  );
});
