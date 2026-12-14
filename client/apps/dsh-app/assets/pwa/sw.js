/* DSH Desktop PWA Service Worker
 * - Strictly bypasses /api/*, /auth/*, /healthz, WebSocket/SSE upgrades, and non-GET requests.
 * - Caches immutable hashed static assets under /assets/ and /icons/ for faster cold starts.
 * - Uses network-first for HTML navigations with a clean offline fallback page (no inline JS).
 */
const STATIC_CACHE = 'dsh-pwa-static-v1'

const OFFLINE_HTML = `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
  <title>DSH Desktop · 离线</title>
  <style>
    body { margin: 0; min-height: 100dvh; display: grid; place-items: center; background: #09090b; color: #f4f4f5; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; padding: 24px; }
    main { max-width: 420px; border: 1px solid #27272a; border-radius: 12px; padding: 24px; background: #18181b; }
    h1 { margin: 0 0 8px; font-size: 18px; }
    p { margin: 0 0 16px; color: #a1a1aa; font-size: 14px; line-height: 1.5; }
    a { display: inline-block; padding: 8px 14px; border-radius: 8px; background: #3b82f6; color: #fff; text-decoration: none; font-size: 14px; font-weight: 500; }
  </style>
</head>
<body>
  <main>
    <h1>暂时无法连接到 DSH Server</h1>
    <p>当前网络不可用或服务端正在重启。所有 API、鉴权与 WebSocket 通道均保持直通不缓存，请在网络恢复后重新连接。</p>
    <a href="/">重新连接</a>
  </main>
</body>
</html>`

function shouldBypass(request, url) {
  if (request.method !== 'GET') return true
  if (url.origin !== self.location.origin) return true
  const path = url.pathname
  if (
    path === '/api' ||
    path.startsWith('/api/') ||
    path === '/auth' ||
    path.startsWith('/auth/') ||
    path === '/healthz' ||
    path === '/sw.js' ||
    path === '/manifest.webmanifest'
  ) {
    return true
  }
  if (request.headers.get('upgrade')) return true
  const accept = request.headers.get('accept') || ''
  if (accept.includes('text/event-stream')) return true
  return false
}

self.addEventListener('install', (event) => {
  event.waitUntil(self.skipWaiting())
})

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key !== STATIC_CACHE)
            .map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  )
})

self.addEventListener('fetch', (event) => {
  const { request } = event
  let url
  try {
    url = new URL(request.url)
  } catch {
    return
  }

  if (shouldBypass(request, url)) {
    return
  }

  if (request.mode === 'navigate') {
    event.respondWith(
      fetch(request).catch(
        () =>
          new Response(OFFLINE_HTML, {
            status: 503,
            headers: {
              'Content-Type': 'text/html; charset=utf-8',
              'Cache-Control': 'no-store',
            },
          }),
      ),
    )
    return
  }

  const isImmutableAsset =
    url.pathname.startsWith('/assets/') || url.pathname.startsWith('/icons/')
  if (!isImmutableAsset) {
    return
  }

  event.respondWith(
    caches.open(STATIC_CACHE).then(async (cache) => {
      const cached = await cache.match(request)
      if (cached) return cached
      const response = await fetch(request)
      if (response.ok && response.type === 'basic') {
        await cache.put(request, response.clone())
      }
      return response
    }),
  )
})

// Standard Web Push handler (RFC 8030 / VAPID): displays OS notification even when PWA tab is closed.
self.addEventListener('push', (event) => {
  let payload = {
    title: 'DSH Desktop',
    body: 'New server event requires your attention.',
    url: '/',
    event: 'notice',
  }
  if (event.data) {
    try {
      const parsed = event.data.json()
      if (parsed && typeof parsed === 'object') {
        payload = {
          title: typeof parsed.title === 'string' && parsed.title ? parsed.title : payload.title,
          body: typeof parsed.body === 'string' && parsed.body ? parsed.body : payload.body,
          url: typeof parsed.url === 'string' && parsed.url.startsWith('/') ? parsed.url : '/',
          event: typeof parsed.event === 'string' ? parsed.event : 'notice',
        }
      }
    } catch {
      const text = event.data.text()
      if (text) payload.body = text
    }
  }

  event.waitUntil(
    self.registration.showNotification(payload.title, {
      body: payload.body,
      icon: '/icons/icon-192.png',
      badge: '/icons/icon-192.png',
      tag: `dsh-${payload.event}`,
      renotify: true,
      data: { url: payload.url },
    }),
  )
})

// Focus an existing DSH Desktop PWA window or open a new one when clicking a push notification.
self.addEventListener('notificationclick', (event) => {
  event.notification.close()
  const targetUrl =
    event.notification?.data?.url && String(event.notification.data.url).startsWith('/')
      ? String(event.notification.data.url)
      : '/'

  event.waitUntil(
    self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((windowClients) => {
      for (const client of windowClients) {
        if (client.url.startsWith(self.location.origin) && 'focus' in client) {
          return client.focus()
        }
      }
      if (self.clients.openWindow) {
        return self.clients.openWindow(targetUrl)
      }
      return undefined
    }),
  )
})
