/**
 * Pure-Host Notification Relay plugin for clientless DSH API Server:
 * 1. Multi-channel Webhook relay (Feishu/Lark custom bot, Telegram Bot API, Bark, Generic HMAC-SHA256)
 *    with strict HTTPS/SSRF validation, secret redaction on read, and `0600` persistence.
 * 2. Standard RFC 8291 (`aes128gcm`) + RFC 8292 (VAPID ES256) Web Push subscription store & sender.
 * 3. Non-blocking Cordis observers on `approval/request`, `user-questions/request`,
 *    `api-session/status` (long turns), and `schedule/changed` (always calling `next()` on waterfalls).
 */
import { createHmac, randomBytes } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

import {
  loadOrCreateVapidKeys,
  sendWebPushNotification,
  writeJsonAtomic0600,
} from './web-push.mjs'

export const name = 'notification-relay'
export const inject = ['connection']

const CONFIG_PATH = '/api/notifications/config'
const TEST_PATH = '/api/notifications/test'
const PUSH_VAPID_PATH = '/api/push/vapid-public-key'
const PUSH_SUBSCRIBE_PATH = '/api/push/subscribe'
const PUSH_TEST_PATH = '/api/push/test'

const VALID_WEBHOOK_KINDS = new Set(['feishu', 'telegram', 'bark', 'generic'])
const MAX_WEBHOOKS = 16
const MAX_SUBSCRIPTIONS = 32
const DEFAULT_MIN_TURN_SECONDS = 8

/**
 * Default empty notification relay configuration.
 */
export function defaultNotificationsConfig() {
  return {
    version: 1,
    enabled: true,
    minTurnSeconds: DEFAULT_MIN_TURN_SECONDS,
    events: {
      approval: true,
      questions: true,
      longTurn: true,
      schedule: true,
    },
    webhooks: [],
  }
}

/**
 * Validate an outbound HTTPS URL and reject loopback/private/link-local targets (SSRF defense).
 * Set `allowLoopback: true` exclusively in unit tests.
 * @param {string} rawUrl
 * @param {{ allowLoopback?: boolean }} [opts]
 * @returns {{ ok: true, url: URL } | { ok: false, error: string }}
 */
export function validateOutboundUrl(rawUrl, opts = {}) {
  const allowLoopback = opts.allowLoopback === true
  if (typeof rawUrl !== 'string' || rawUrl.trim().length === 0 || rawUrl.length > 2048) {
    return { ok: false, error: 'URL must be a non-empty string under 2048 characters.' }
  }
  let parsed
  try {
    parsed = new URL(rawUrl.trim())
  } catch {
    return { ok: false, error: 'Invalid URL syntax.' }
  }
  const host = parsed.hostname.toLowerCase()
  const isLoopback = host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]'
  if (parsed.protocol !== 'https:' && !(allowLoopback && parsed.protocol === 'http:' && isLoopback)) {
    return { ok: false, error: 'Only HTTPS outbound URLs are permitted.' }
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'Embedded URL credentials are not permitted; use the secret field.' }
  }
  if (!allowLoopback) {
    if (
      isLoopback ||
      host === '0.0.0.0' ||
      host.endsWith('.local') ||
      host.endsWith('.internal') ||
      /^10\./.test(host) ||
      /^192\.168\./.test(host) ||
      /^169\.254\./.test(host) ||
      /^172\.(1[6-9]|2\d|3[01])\./.test(host) ||
      host.startsWith('[fc') ||
      host.startsWith('[fd') ||
      host.startsWith('[fe80')
    ) {
      return { ok: false, error: `Refusing private or link-local host: ${host}` }
    }
  }
  return { ok: true, url: parsed }
}

/**
 * Mask any embedded bot/hook path token in a URL before returning config to UI clients.
 * @param {string} rawUrl
 * @returns {string}
 */
export function redactDisplayUrl(rawUrl) {
  try {
    const u = new URL(rawUrl)
    const segs = u.pathname.split('/').map((seg) => {
      if (seg.length >= 16 && /^[A-Za-z0-9:_-]+$/.test(seg)) {
        return `${seg.slice(0, 4)}****${seg.slice(-4)}`
      }
      return seg
    })
    return `${u.origin}${segs.join('/')}`
  } catch {
    return '<invalid-url>'
  }
}

/**
 * Load notification config from disk (falling back to safe defaults if absent).
 * @param {string} filePath
 */
export function loadNotificationsConfig(filePath) {
  if (!existsSync(filePath)) return defaultNotificationsConfig()
  try {
    const parsed = JSON.parse(readFileSync(filePath, 'utf8'))
    const base = defaultNotificationsConfig()
    const events = parsed?.events && typeof parsed.events === 'object' ? parsed.events : {}
    return {
      version: 1,
      enabled: typeof parsed?.enabled === 'boolean' ? parsed.enabled : base.enabled,
      minTurnSeconds:
        Number.isFinite(parsed?.minTurnSeconds) && parsed.minTurnSeconds >= 0 && parsed.minTurnSeconds <= 3600
          ? Math.floor(parsed.minTurnSeconds)
          : base.minTurnSeconds,
      events: {
        approval: typeof events.approval === 'boolean' ? events.approval : true,
        questions: typeof events.questions === 'boolean' ? events.questions : true,
        longTurn: typeof events.longTurn === 'boolean' ? events.longTurn : true,
        schedule: typeof events.schedule === 'boolean' ? events.schedule : true,
      },
      webhooks: Array.isArray(parsed?.webhooks) ? parsed.webhooks.slice(0, MAX_WEBHOOKS) : [],
    }
  } catch {
    return defaultNotificationsConfig()
  }
}

/**
 * Validate and merge an incoming config update against existing stored secrets.
 * Leaving `secret` empty preserves an existing webhook's stored secret.
 * @param {unknown} body
 * @param {ReturnType<typeof defaultNotificationsConfig>} current
 * @param {{ allowLoopback?: boolean }} [opts]
 */
export function validateAndMergeConfig(body, current, opts = {}) {
  if (!body || typeof body !== 'object') {
    return { ok: false, error: 'Configuration body must be a JSON object.' }
  }
  const existingById = new Map((current.webhooks ?? []).map((w) => [w.id, w]))
  const minTurnRaw = Number(body.minTurnSeconds ?? current.minTurnSeconds ?? DEFAULT_MIN_TURN_SECONDS)
  if (!Number.isFinite(minTurnRaw) || minTurnRaw < 0 || minTurnRaw > 3600) {
    return { ok: false, error: 'minTurnSeconds must be between 0 and 3600.' }
  }
  const rawWebhooks = Array.isArray(body.webhooks) ? body.webhooks : []
  if (rawWebhooks.length > MAX_WEBHOOKS) {
    return { ok: false, error: `At most ${MAX_WEBHOOKS} webhooks are supported.` }
  }

  const webhooks = []
  const seenIds = new Set()
  for (const item of rawWebhooks) {
    if (!item || typeof item !== 'object') {
      return { ok: false, error: 'Each webhook entry must be an object.' }
    }
    const kind = String(item.kind ?? '').trim().toLowerCase()
    if (!VALID_WEBHOOK_KINDS.has(kind)) {
      return { ok: false, error: `Unsupported webhook kind: ${kind}` }
    }
    const id =
      typeof item.id === 'string' && /^[A-Za-z0-9._-]{1,64}$/.test(item.id.trim())
        ? item.id.trim()
        : `wh-${randomBytes(4).toString('hex')}`
    if (seenIds.has(id)) {
      return { ok: false, error: `Duplicate webhook id: ${id}` }
    }
    seenIds.add(id)

    const prev = existingById.get(id)
    const name = String(item.name ?? '').trim().slice(0, 80) || `${kind.toUpperCase()} Webhook`
    const enabled = item.enabled !== false
    const chatId = typeof item.chatId === 'string' ? item.chatId.trim().slice(0, 128) : ''

    let urlStr = typeof item.url === 'string' ? item.url.trim() : ''
    if (kind === 'telegram' && !urlStr) {
      urlStr = 'https://api.telegram.org'
    } else if (!urlStr && prev?.url) {
      urlStr = prev.url
    }
    // Preserve full stored URL when caller echoed back the redacted display URL unchanged
    if (prev?.url && urlStr === redactDisplayUrl(prev.url)) {
      urlStr = prev.url
    }
    const urlCheck = validateOutboundUrl(urlStr, opts)
    if (!urlCheck.ok) {
      return { ok: false, error: `Webhook "${name}": ${urlCheck.error}` }
    }

    const incomingSecret = typeof item.secret === 'string' ? item.secret.trim() : ''
    const clearSecret = item.clearSecret === true
    const secret = clearSecret ? '' : incomingSecret || prev?.secret || ''

    if (kind === 'telegram') {
      if (!secret) {
        return { ok: false, error: `Telegram webhook "${name}" requires a bot token in secret.` }
      }
      if (!chatId) {
        return { ok: false, error: `Telegram webhook "${name}" requires chatId.` }
      }
    }

    webhooks.push({
      id,
      name,
      kind,
      enabled,
      url: urlStr,
      secret,
      chatId,
    })
  }

  const ev = body.events && typeof body.events === 'object' ? body.events : current.events
  return {
    ok: true,
    config: {
      version: 1,
      enabled: typeof body.enabled === 'boolean' ? body.enabled : current.enabled,
      minTurnSeconds: Math.floor(minTurnRaw),
      events: {
        approval: typeof ev?.approval === 'boolean' ? ev.approval : true,
        questions: typeof ev?.questions === 'boolean' ? ev.questions : true,
        longTurn: typeof ev?.longTurn === 'boolean' ? ev.longTurn : true,
        schedule: typeof ev?.schedule === 'boolean' ? ev.schedule : true,
      },
      webhooks,
    },
  }
}

/**
 * Redact secrets before exposing notification config over `GET /api/notifications/config`.
 * @param {ReturnType<typeof defaultNotificationsConfig>} config
 */
export function redactNotificationsConfig(config) {
  return {
    version: config.version,
    enabled: config.enabled,
    minTurnSeconds: config.minTurnSeconds,
    events: { ...config.events },
    webhooks: (config.webhooks ?? []).map((w) => ({
      id: w.id,
      name: w.name,
      kind: w.kind,
      enabled: w.enabled,
      url: redactDisplayUrl(w.url),
      chatId: w.chatId ?? '',
      secretSet: Boolean(w.secret),
    })),
  }
}

/**
 * Build the HTTP request `{ url, headers, body }` for one webhook channel.
 * @param {{ kind: string, url: string, secret?: string, chatId?: string }} webhook
 * @param {{ event: string, title: string, body: string, sessionId?: string, ts: string }} notice
 */
export function buildWebhookRequest(webhook, notice) {
  const summaryText = `[${notice.title}]\n${notice.body}${notice.sessionId ? `\nSession: ${notice.sessionId}` : ''}`

  if (webhook.kind === 'feishu') {
    const payload = {
      msg_type: 'text',
      content: { text: summaryText },
    }
    if (webhook.secret) {
      const timestamp = String(Math.floor(Date.now() / 1000))
      const stringToSign = `${timestamp}\n${webhook.secret}`
      const sign = createHmac('sha256', stringToSign).update('').digest('base64')
      payload.timestamp = timestamp
      payload.sign = sign
    }
    return {
      url: webhook.url,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
      body: JSON.stringify(payload),
    }
  }

  if (webhook.kind === 'telegram') {
    const base = webhook.url.replace(/\/+$/, '')
    const endpoint = base.includes('/sendMessage')
      ? base
      : `${base}/bot${encodeURIComponent(webhook.secret ?? '')}/sendMessage`
    return {
      url: endpoint,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
      body: JSON.stringify({
        chat_id: webhook.chatId,
        text: summaryText,
        disable_web_page_preview: true,
      }),
    }
  }

  if (webhook.kind === 'bark') {
    return {
      url: webhook.url,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
      body: JSON.stringify({
        title: notice.title,
        body: notice.body,
        group: 'DSH Desktop',
        url: process.env.DSH_PUBLIC_URL || 'https://dsh.example.com/',
      }),
    }
  }

  // Generic JSON webhook with optional X-DSH-Signature-256 HMAC header
  const rawBody = JSON.stringify({
    event: notice.event,
    title: notice.title,
    body: notice.body,
    sessionId: notice.sessionId ?? null,
    ts: notice.ts,
  })
  const headers = { 'Content-Type': 'application/json; charset=utf-8' }
  if (webhook.secret) {
    const sig = createHmac('sha256', webhook.secret).update(rawBody).digest('hex')
    headers['X-DSH-Signature-256'] = `sha256=${sig}`
  }
  return { url: webhook.url, headers, body: rawBody }
}

/**
 * Deliver one webhook request with bounded timeout.
 */
export async function deliverWebhook(webhook, notice, { fetchImpl = globalThis.fetch, timeoutMs = 10_000 } = {}) {
  const req = buildWebhookRequest(webhook, notice)
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  try {
    const res = await fetchImpl(req.url, {
      method: 'POST',
      headers: req.headers,
      body: req.body,
      signal: controller.signal,
    })
    if (res.ok) {
      return { id: webhook.id, name: webhook.name, kind: webhook.kind, ok: true, status: res.status }
    }
    let detail = ''
    try {
      detail = (await res.text()).slice(0, 180)
    } catch {
      // Ignore error body read failure
    }
    return {
      id: webhook.id,
      name: webhook.name,
      kind: webhook.kind,
      ok: false,
      status: res.status,
      error: `HTTP ${res.status}${detail ? `: ${detail}` : ''}`,
    }
  } catch (err) {
    return {
      id: webhook.id,
      name: webhook.name,
      kind: webhook.kind,
      ok: false,
      status: 0,
      error: err instanceof Error ? err.message : String(err),
    }
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Load Web Push subscriptions list from disk.
 * @param {string} filePath
 */
export function loadPushSubscriptions(filePath) {
  if (!existsSync(filePath)) return []
  try {
    const parsed = JSON.parse(readFileSync(filePath, 'utf8'))
    return Array.isArray(parsed?.subscriptions) ? parsed.subscriptions.slice(0, MAX_SUBSCRIPTIONS) : []
  } catch {
    return []
  }
}

/**
 * Persist Web Push subscriptions atomically with `0600` permissions.
 * @param {string} filePath
 * @param {Array<Record<string, unknown>>} subscriptions
 */
export function savePushSubscriptions(filePath, subscriptions) {
  writeJsonAtomic0600(filePath, {
    version: 1,
    subscriptions: subscriptions.slice(0, MAX_SUBSCRIPTIONS),
  })
}

/**
 * Redact browser push subscriptions for UI display (never expose `auth` or `p256dh` keys).
 * @param {Array<any>} subscriptions
 */
export function redactPushSubscriptions(subscriptions) {
  return subscriptions.map((sub) => {
    let endpointHost = ''
    try {
      endpointHost = new URL(sub.endpoint).host
    } catch {
      endpointHost = 'unknown'
    }
    return {
      id: sub.id,
      label: sub.label || endpointHost,
      endpointHost,
      createdAt: sub.createdAt ?? null,
      lastSuccessAt: sub.lastSuccessAt ?? null,
      lastError: sub.lastError ?? null,
    }
  })
}

/**
 * Create a self-contained notification relay manager backed by files inside `dshHome`.
 */
export function createNotificationRelay({
  dshHome,
  vapidSubject,
  fetchImpl = globalThis.fetch,
  allowLoopback = false,
}) {
  const configPath = join(dshHome, 'notifications.json')
  const vapidPath = join(dshHome, 'web-push-vapid.json')
  const subsPath = join(dshHome, 'web-push-subscriptions.json')

  let config = loadNotificationsConfig(configPath)
  const vapid = loadOrCreateVapidKeys(vapidPath, vapidSubject)
  let subscriptions = loadPushSubscriptions(subsPath)
  const turnStartTimes = new Map()

  function getPublicState() {
    return {
      config: redactNotificationsConfig(config),
      webPush: {
        publicKey: vapid.publicKey,
        subject: vapid.subject,
        subscriptions: redactPushSubscriptions(subscriptions),
      },
    }
  }

  function updateConfig(body) {
    const merged = validateAndMergeConfig(body, config, { allowLoopback })
    if (!merged.ok) return merged
    config = merged.config
    writeJsonAtomic0600(configPath, config)
    return { ok: true, state: getPublicState() }
  }

  function upsertSubscription(body) {
    if (!body || typeof body !== 'object') {
      return { ok: false, error: 'Subscription payload must be an object.' }
    }
    const endpoint = typeof body.endpoint === 'string' ? body.endpoint.trim() : ''
    const urlCheck = validateOutboundUrl(endpoint, { allowLoopback })
    if (!urlCheck.ok) {
      return { ok: false, error: `Invalid push endpoint: ${urlCheck.error}` }
    }
    const p256dh = typeof body.keys?.p256dh === 'string' ? body.keys.p256dh.trim() : ''
    const auth = typeof body.keys?.auth === 'string' ? body.keys.auth.trim() : ''
    if (p256dh.length < 60 || auth.length < 16) {
      return { ok: false, error: 'Missing or invalid Web Push encryption keys (p256dh / auth).' }
    }
    const label = typeof body.label === 'string' ? body.label.trim().slice(0, 80) : ''
    const now = new Date().toISOString()
    const existingIdx = subscriptions.findIndex((s) => s.endpoint === endpoint)
    const entry = {
      id: existingIdx >= 0 ? subscriptions[existingIdx].id : `push-${randomBytes(4).toString('hex')}`,
      endpoint,
      keys: { p256dh, auth },
      label: label || urlCheck.url.host,
      createdAt: existingIdx >= 0 ? subscriptions[existingIdx].createdAt : now,
      lastSuccessAt: existingIdx >= 0 ? subscriptions[existingIdx].lastSuccessAt : null,
      lastError: null,
    }
    if (existingIdx >= 0) {
      subscriptions[existingIdx] = entry
    } else {
      subscriptions = [entry, ...subscriptions].slice(0, MAX_SUBSCRIPTIONS)
    }
    savePushSubscriptions(subsPath, subscriptions)
    return { ok: true, id: entry.id, subscriptions: redactPushSubscriptions(subscriptions) }
  }

  function removeSubscription(body) {
    const endpoint = typeof body?.endpoint === 'string' ? body.endpoint.trim() : ''
    const id = typeof body?.id === 'string' ? body.id.trim() : ''
    if (!endpoint && !id) {
      return { ok: false, error: 'Specify subscription id or endpoint to unsubscribe.' }
    }
    const before = subscriptions.length
    subscriptions = subscriptions.filter((s) => (id ? s.id !== id : true) && (endpoint ? s.endpoint !== endpoint : true))
    if (subscriptions.length !== before) {
      savePushSubscriptions(subsPath, subscriptions)
    }
    return { ok: true, removed: before - subscriptions.length, subscriptions: redactPushSubscriptions(subscriptions) }
  }

  async function dispatchWebPush(notice, { onlyId } = {}) {
    const targets = onlyId ? subscriptions.filter((s) => s.id === onlyId) : [...subscriptions]
    const results = []
    const expiredIds = new Set()
    let mutated = false

    for (const sub of targets) {
      const outcome = await sendWebPushNotification({
        subscription: sub,
        payload: {
          title: notice.title,
          body: notice.body,
          event: notice.event,
          sessionId: notice.sessionId ?? null,
          url: '/',
          ts: notice.ts,
        },
        vapid,
        fetchImpl,
      })
      results.push({ id: sub.id, label: sub.label, ok: outcome.ok, status: outcome.status, expired: outcome.expired, error: outcome.error })
      if (outcome.expired) {
        expiredIds.add(sub.id)
        mutated = true
      } else if (outcome.ok) {
        sub.lastSuccessAt = new Date().toISOString()
        sub.lastError = null
        mutated = true
      } else if (outcome.error) {
        sub.lastError = outcome.error
        mutated = true
      }
    }

    if (expiredIds.size > 0) {
      subscriptions = subscriptions.filter((s) => !expiredIds.has(s.id))
    }
    if (mutated) {
      savePushSubscriptions(subsPath, subscriptions)
    }
    return results
  }

  async function dispatchNotice(notice, { force = false, webhookId, includeWebPush = true } = {}) {
    if (!force && !config.enabled) {
      return { webhooks: [], webPush: [] }
    }
    const activeWebhooks = config.webhooks.filter((w) => {
      if (webhookId) return w.id === webhookId
      return w.enabled
    })
    const webhookResults = await Promise.all(
      activeWebhooks.map((w) => deliverWebhook(w, notice, { fetchImpl })),
    )
    const webPushResults = includeWebPush ? await dispatchWebPush(notice) : []
    return { webhooks: webhookResults, webPush: webPushResults }
  }

  async function handleEvent(kind, title, body, sessionId) {
    if (!config.enabled) return
    if (kind === 'approval' && !config.events.approval) return
    if (kind === 'questions' && !config.events.questions) return
    if (kind === 'longTurn' && !config.events.longTurn) return
    if (kind === 'schedule' && !config.events.schedule) return
    if (config.webhooks.every((w) => !w.enabled) && subscriptions.length === 0) return

    await dispatchNotice({
      event: kind,
      title,
      body,
      sessionId,
      ts: new Date().toISOString(),
    })
  }

  return {
    getPublicState,
    updateConfig,
    upsertSubscription,
    removeSubscription,
    dispatchNotice,
    dispatchWebPush,
    vapidPublicInfo() {
      return { publicKey: vapid.publicKey, subject: vapid.subject }
    },
    onApproval(request) {
      const tool = typeof request?.toolName === 'string' ? request.toolName : 'protected tool'
      const sid = typeof request?.agent?.id === 'string' ? request.agent.id : undefined
      return handleEvent('approval', 'DSH · Approval Required', `Agent requested approval to run: ${tool}`, sid)
    },
    onQuestions(request) {
      const firstQ = Array.isArray(request?.questions) ? request.questions[0]?.question : undefined
      const summary = typeof firstQ === 'string' && firstQ.trim() ? firstQ.trim().slice(0, 140) : 'Agent is waiting for your input.'
      const sid = typeof request?.agent?.id === 'string' ? request.agent.id : undefined
      return handleEvent('questions', 'DSH · Input Requested', summary, sid)
    },
    onSessionStatus(sessionId, running) {
      if (typeof sessionId !== 'string' || !sessionId) return Promise.resolve()
      if (running) {
        if (!turnStartTimes.has(sessionId)) {
          turnStartTimes.set(sessionId, Date.now())
        }
        return Promise.resolve()
      }
      const startedAt = turnStartTimes.get(sessionId)
      turnStartTimes.delete(sessionId)
      if (startedAt === undefined) return Promise.resolve()
      const elapsedSec = (Date.now() - startedAt) / 1000
      if (elapsedSec < config.minTurnSeconds) return Promise.resolve()
      return handleEvent(
        'longTurn',
        'DSH · Turn Completed',
        `Session ${sessionId.slice(0, 12)} finished after ${Math.round(elapsedSec)}s.`,
        sessionId,
      )
    },
    onScheduleChanged(args) {
      const first = args?.[0]
      const status = typeof first?.status === 'string' ? first.status : ''
      if (status && !['completed', 'failed', 'delivered'].includes(status)) {
        return Promise.resolve()
      }
      const title = typeof first?.title === 'string' && first.title.trim() ? first.title.trim() : 'Scheduled task updated'
      return handleEvent('schedule', 'DSH · Schedule Update', `${title}${status ? ` (${status})` : ''}`)
    },
    onHandoffPublished(record) {
      if (!record || typeof record !== 'object') return Promise.resolve()
      const title = typeof record.title === 'string' && record.title.trim()
        ? record.title.trim()
        : (typeof record.sessionId === 'string' ? record.sessionId : 'Session')
      const source = typeof record.sourceDevice === 'string' && record.sourceDevice.trim()
        ? record.sourceDevice.trim()
        : 'DSH Desktop'
      const nodeSuffix = typeof record.nodeName === 'string' && record.nodeName.trim()
        ? ` [${record.nodeName.trim()}]`
        : ''
      const sid = typeof record.sessionId === 'string' ? record.sessionId : undefined
      return handleEvent(
        'handoff',
        'DSH · Continue on Mobile',
        `${source} sent session "${title}"${nodeSuffix} to your mobile client.`,
        sid,
      )
    },
  }
}

/**
 * Cordis plugin entry registering authenticated notification & Web Push APIs and non-blocking event observers.
 * @param {import('@deepseek-ai/cordis').Context} ctx
 */
export function apply(ctx) {
  const dshHome = resolve(process.env.DSH_HOME?.trim() || '/var/lib/dsh')
  const vapidSubject = process.env.DSH_VAPID_SUBJECT?.trim() || undefined
  const relay = createNotificationRelay({ dshHome, vapidSubject })

  ctx.effect(() => ctx.connection.fetch.register({
    path: CONFIG_PATH,
    methods: ['GET', 'PUT'],
    requestBody: 'buffered',
    fetch: async (request) => {
      if (request.method === 'GET') {
        return Response.json(relay.getPublicState(), {
          status: 200,
          headers: { 'cache-control': 'no-store' },
        })
      }
      let body
      try {
        body = await request.json()
      } catch {
        return Response.json({ error: 'Invalid JSON body.' }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      const res = relay.updateConfig(body)
      if (!res.ok) {
        return Response.json({ error: res.error }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      return Response.json(res.state, { status: 200, headers: { 'cache-control': 'no-store' } })
    },
  }), 'notification-relay: /api/notifications/config')

  ctx.effect(() => ctx.connection.fetch.register({
    path: TEST_PATH,
    methods: ['POST'],
    requestBody: 'buffered',
    fetch: async (request) => {
      let body = {}
      try {
        const text = await request.text()
        if (text.trim()) body = JSON.parse(text)
      } catch {
        return Response.json({ error: 'Invalid JSON body.' }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      const webhookId = typeof body?.webhookId === 'string' && body.webhookId.trim() ? body.webhookId.trim() : undefined
      const includeWebPush = body?.includeWebPush !== false
      const result = await relay.dispatchNotice(
        {
          event: 'test',
          title: 'DSH Desktop · Test Notification',
          body: 'Background notification channel is connected and working.',
          ts: new Date().toISOString(),
        },
        { force: true, webhookId, includeWebPush },
      )
      return Response.json(result, { status: 200, headers: { 'cache-control': 'no-store' } })
    },
  }), 'notification-relay: /api/notifications/test')

  ctx.effect(() => ctx.connection.fetch.register({
    path: PUSH_VAPID_PATH,
    methods: ['GET'],
    requestBody: 'buffered',
    fetch: () => Promise.resolve(
      Response.json(relay.vapidPublicInfo(), {
        status: 200,
        headers: { 'cache-control': 'no-store' },
      }),
    ),
  }), 'notification-relay: /api/push/vapid-public-key')

  ctx.effect(() => ctx.connection.fetch.register({
    path: PUSH_SUBSCRIBE_PATH,
    methods: ['POST', 'DELETE'],
    requestBody: 'buffered',
    fetch: async (request) => {
      let body
      try {
        body = await request.json()
      } catch {
        return Response.json({ error: 'Invalid JSON body.' }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      if (request.method === 'POST') {
        const res = relay.upsertSubscription(body)
        if (!res.ok) {
          return Response.json({ error: res.error }, { status: 400, headers: { 'cache-control': 'no-store' } })
        }
        return Response.json(res, { status: 200, headers: { 'cache-control': 'no-store' } })
      }
      const res = relay.removeSubscription(body)
      if (!res.ok) {
        return Response.json({ error: res.error }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      return Response.json(res, { status: 200, headers: { 'cache-control': 'no-store' } })
    },
  }), 'notification-relay: /api/push/subscribe')

  ctx.effect(() => ctx.connection.fetch.register({
    path: PUSH_TEST_PATH,
    methods: ['POST'],
    requestBody: 'buffered',
    fetch: async (request) => {
      let onlyId
      try {
        const text = await request.text()
        if (text.trim()) {
          const parsed = JSON.parse(text)
          if (typeof parsed?.id === 'string' && parsed.id.trim()) onlyId = parsed.id.trim()
        }
      } catch {
        return Response.json({ error: 'Invalid JSON body.' }, { status: 400, headers: { 'cache-control': 'no-store' } })
      }
      const results = await relay.dispatchWebPush(
        {
          event: 'test',
          title: 'DSH Desktop · Web Push Test',
          body: 'Browser push notifications are active for background approvals and long turns.',
          ts: new Date().toISOString(),
        },
        { onlyId },
      )
      return Response.json({ results }, { status: 200, headers: { 'cache-control': 'no-store' } })
    },
  }), 'notification-relay: /api/push/test')

  // Non-blocking Cordis observers (waterfalls MUST always delegate via `return next()`).
  ctx.on('approval/request', (request, next) => {
    void relay.onApproval(request).catch(() => {})
    return next()
  })

  ctx.on('user-questions/request', (request, next) => {
    void relay.onQuestions(request).catch(() => {})
    return next()
  })

  ctx.on('api-session/status', (sessionId, running) => {
    void relay.onSessionStatus(sessionId, running).catch(() => {})
  })

  ctx.on('schedule/changed', (...args) => {
    void relay.onScheduleChanged(args).catch(() => {})
  })

  ctx.on('dsh-handoff/published', (record) => {
    void relay.onHandoffPublished(record).catch(() => {})
  })
}
