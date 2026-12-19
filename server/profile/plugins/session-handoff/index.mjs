/**
 * Pure-Host Session Handoff & One-Time Mobile Pairing plugin for clientless DSH API Server.
 *
 * 1. Authenticated endpoints (enforced by `webServer` + `static-token-auth`):
 *    - `POST   /api/handoff/publish`   Publish a short-TTL handoff banner for a session/node
 *    - `GET    /api/handoff/active`    List non-expired handoffs (zero-scan mobile takeover)
 *    - `DELETE /api/handoff/:id`       Dismiss an active handoff after takeover or cancel
 *    - `POST   /api/handoff/pair-code` Mint a 60s single-use pairing code (no permanent token in QR)
 * 2. Anonymous rate-limited endpoint (respects `webServer` Host/Origin trust fence):
 *    - `POST   /api/handoff/redeem`    Atomically consume one pairing code, mint a dedicated
 *      revocable device token whose SHA-256 digest is written to `auth-tokens.json` (`0600`) for
 *      immediate hot-reload by `static-token-auth`, and return the token + linked handoff metadata.
 */
import { createHash, randomBytes, timingSafeEqual } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'

export const name = 'session-handoff'
export const inject = ['webServer']

const MAX_BODY_BYTES = 8 * 1024
const DEFAULT_HANDOFF_TTL_SECONDS = 15 * 60
const MIN_HANDOFF_TTL_SECONDS = 60
const MAX_HANDOFF_TTL_SECONDS = 60 * 60
const DEFAULT_PAIR_TTL_SECONDS = 60
const MIN_PAIR_TTL_SECONDS = 15
const MAX_PAIR_TTL_SECONDS = 5 * 60
const MAX_HANDOFFS = 32
const MAX_PAIR_CODES = 16
const MAX_REDEEM_PER_MINUTE = 15

const SESSION_ID_RE = /^[A-Za-z0-9._:@/-]{1,128}$/
const NODE_ID_RE = /^[A-Za-z0-9._-]{1,64}$/
const HANDOFF_ID_RE = /^ho_[a-f0-9]{16}$/

/**
 * Strip ASCII control characters and clamp length for display metadata.
 * @param {unknown} raw
 * @param {number} maxLen
 * @returns {string}
 */
function cleanText(raw, maxLen) {
  if (typeof raw !== 'string') return ''
  return raw.replace(/[\r\n\t\x00-\x1f\x7f]/g, ' ').trim().slice(0, maxLen)
}

/**
 * Clamp an optional integer TTL within `[min, max]`.
 * @param {unknown} raw
 * @param {number} fallback
 * @param {number} min
 * @param {number} max
 * @returns {number}
 */
function clampTtl(raw, fallback, min, max) {
  const n = Number(raw)
  if (!Number.isFinite(n)) return fallback
  return Math.min(max, Math.max(min, Math.floor(n)))
}

/**
 * Compute SHA-256 digest buffer for constant-time comparison.
 * @param {string} value
 * @returns {Buffer}
 */
function sha256Buf(value) {
  return createHash('sha256').update(value, 'utf8').digest()
}

/**
 * Atomically append one revocable device token record (SHA-256 only, never plaintext) into
 * `auth-tokens.json` with `0600` permissions so `static-token-auth` hot-reloads it immediately.
 * @param {string} tokensFile
 * @param {{ id: string, label: string, sha256: string, createdAt: string }} record
 */
export function appendDeviceTokenRecord(tokensFile, record) {
  let doc = { version: 1, tokens: [] }
  if (existsSync(tokensFile)) {
    try {
      const parsed = JSON.parse(readFileSync(tokensFile, 'utf8'))
      if (Array.isArray(parsed)) {
        doc = { version: 1, tokens: parsed }
      } else if (parsed && typeof parsed === 'object') {
        doc = {
          version: typeof parsed.version === 'number' ? parsed.version : 1,
          tokens: Array.isArray(parsed.tokens) ? parsed.tokens : [],
        }
      }
    } catch {
      throw new Error('Existing auth-tokens.json is unreadable; refusing to overwrite.')
    }
  }
  doc.tokens.push({
    id: record.id,
    label: record.label,
    sha256: record.sha256,
    createdAt: record.createdAt,
    revokedAt: null,
  })
  const dir = dirname(tokensFile)
  mkdirSync(dir, { recursive: true, mode: 0o700 })
  const tmpPath = `${tokensFile}.tmp.${process.pid}.${randomBytes(4).toString('hex')}`
  const serialized = `${JSON.stringify(doc, null, 2)}\n`
  writeFileSync(tmpPath, serialized, { encoding: 'utf8', mode: 0o600 })
  chmodSync(tmpPath, 0o600)
  renameSync(tmpPath, tokensFile)
  chmodSync(tokensFile, 0o600)
}

/**
 * Write one JSON HTTP response with `Cache-Control: no-store`.
 * @param {import('node:http').ServerResponse} res
 * @param {number} status
 * @param {unknown} payload
 * @param {Record<string, string>} [extraHeaders]
 */
function writeJson(res, status, payload, extraHeaders = {}) {
  const body = JSON.stringify(payload)
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'Content-Length': String(Buffer.byteLength(body)),
    ...extraHeaders,
  })
  res.end(body)
}

/**
 * Read a bounded UTF-8 JSON body from a Node HTTP request.
 * @param {import('node:http').IncomingMessage} req
 * @param {number} [maxBytes]
 * @returns {Promise<{ ok: true, value: Record<string, unknown> } | { ok: false, status: number, error: string }>}
 */
async function readJsonBody(req, maxBytes = MAX_BODY_BYTES) {
  const chunks = []
  let total = 0
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
    total += buf.length
    if (total > maxBytes) {
      return { ok: false, status: 413, error: 'Request body exceeds maximum allowed size.' }
    }
    chunks.push(buf)
  }
  const raw = Buffer.concat(chunks).toString('utf8').trim()
  if (!raw) return { ok: true, value: {} }
  try {
    const parsed = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { ok: false, status: 400, error: 'Request body must be a JSON object.' }
    }
    return { ok: true, value: parsed }
  } catch {
    return { ok: false, status: 400, error: 'Invalid JSON request body.' }
  }
}

/**
 * Extract a normalized client IP string for redemption rate limiting.
 * @param {import('node:http').IncomingMessage} req
 * @returns {string}
 */
function extractClientIp(req) {
  const xff = req.headers['x-forwarded-for']
  if (typeof xff === 'string' && xff.trim()) {
    return cleanText(xff.split(',')[0], 64) || 'unknown'
  }
  const realIp = req.headers['x-real-ip']
  if (typeof realIp === 'string' && realIp.trim()) {
    return cleanText(realIp, 64) || 'unknown'
  }
  return cleanText(req.socket?.remoteAddress ?? 'unknown', 64) || 'unknown'
}

/**
 * Standalone testable Session Handoff & Pairing controller.
 * @param {{
 *   tokensFile?: string,
 *   now?: () => number,
 *   maxHandoffs?: number,
 *   maxPairCodes?: number,
 *   maxRedeemPerMinute?: number,
 *   onHandoffPublished?: (handoff: Record<string, unknown>) => void,
 * }} [options]
 */
export function createHandoffController(options = {}) {
  const tokensFile = typeof options.tokensFile === 'string' && options.tokensFile.trim()
    ? options.tokensFile.trim()
    : undefined
  const now = typeof options.now === 'function' ? options.now : () => Date.now()
  const maxHandoffs = options.maxHandoffs ?? MAX_HANDOFFS
  const maxPairCodes = options.maxPairCodes ?? MAX_PAIR_CODES
  const maxRedeemPerMinute = options.maxRedeemPerMinute ?? MAX_REDEEM_PER_MINUTE
  const onHandoffPublished = typeof options.onHandoffPublished === 'function'
    ? options.onHandoffPublished
    : undefined

  /** @type {Map<string, { record: Record<string, unknown>, expiresAtMs: number, createdAtMs: number }>} */
  const handoffs = new Map()
  /** @type {Map<string, { id: string, codeDigest: Buffer, label: string, handoffId: string | null, expiresAtMs: number }>} */
  const pairCodes = new Map()
  /** @type {Map<string, number[]>} */
  const redeemBuckets = new Map()

  const prune = () => {
    const t = now()
    for (const [id, entry] of handoffs) {
      if (entry.expiresAtMs <= t) handoffs.delete(id)
    }
    for (const [id, entry] of pairCodes) {
      if (entry.expiresAtMs <= t) pairCodes.delete(id)
    }
    const cutoff = t - 60_000
    for (const [ip, stamps] of redeemBuckets) {
      const fresh = stamps.filter((ts) => ts > cutoff)
      if (fresh.length === 0) redeemBuckets.delete(ip)
      else redeemBuckets.set(ip, fresh)
    }
  }

  const checkRedeemRateLimit = (ip) => {
    const t = now()
    const cutoff = t - 60_000
    const key = ip || 'unknown'
    const stamps = (redeemBuckets.get(key) ?? []).filter((ts) => ts > cutoff)
    if (stamps.length >= maxRedeemPerMinute) {
      redeemBuckets.set(key, stamps)
      return false
    }
    stamps.push(t)
    redeemBuckets.set(key, stamps)
    if (redeemBuckets.size > 512) {
      const oldestKey = redeemBuckets.keys().next().value
      if (oldestKey !== undefined) redeemBuckets.delete(oldestKey)
    }
    return true
  }

  /**
   * Publish or refresh one short-TTL session handoff record (metadata only, never secrets).
   * @param {Record<string, unknown>} body
   */
  const publishHandoff = (body) => {
    prune()
    const sessionId = typeof body?.sessionId === 'string' ? body.sessionId.trim() : ''
    if (!SESSION_ID_RE.test(sessionId)) {
      return { ok: false, status: 400, error: 'Valid sessionId is required (1-128 safe characters).' }
    }
    const rawNodeId = typeof body?.nodeId === 'string' ? body.nodeId.trim() : ''
    if (rawNodeId && !NODE_ID_RE.test(rawNodeId)) {
      return { ok: false, status: 400, error: 'Invalid nodeId format.' }
    }

    const ttlSeconds = clampTtl(
      body?.ttlSeconds,
      DEFAULT_HANDOFF_TTL_SECONDS,
      MIN_HANDOFF_TTL_SECONDS,
      MAX_HANDOFF_TTL_SECONDS,
    )
    const nowMs = now()
    const expiresAtMs = nowMs + ttlSeconds * 1000
    const nodeId = rawNodeId || null

    // Replace prior active handoff targeting the same `(nodeId, sessionId)` to avoid duplicate banners.
    for (const [existingId, existing] of handoffs) {
      if (existing.record.sessionId === sessionId && existing.record.nodeId === nodeId) {
        handoffs.delete(existingId)
      }
    }

    const id = `ho_${randomBytes(8).toString('hex')}`
    const record = {
      id,
      sessionId,
      title: cleanText(body?.title, 160) || sessionId,
      nodeId,
      nodeName: cleanText(body?.nodeName, 80) || null,
      sourceDevice: cleanText(body?.sourceDevice, 80) || 'DSH Desktop',
      workspacePath: cleanText(body?.workspacePath, 256) || null,
      createdAt: new Date(nowMs).toISOString(),
      expiresAt: new Date(expiresAtMs).toISOString(),
    }

    while (handoffs.size >= maxHandoffs) {
      const oldest = handoffs.keys().next().value
      if (oldest === undefined) break
      handoffs.delete(oldest)
    }
    handoffs.set(id, { record, expiresAtMs, createdAtMs: nowMs })

    if (body?.notify !== false && onHandoffPublished) {
      try {
        onHandoffPublished(record)
      } catch {
        // Notification dispatch must never fail the handoff API response.
      }
    }
    return { ok: true, status: 200, handoff: record }
  }

  /** Return all non-expired handoffs sorted newest-first. */
  const listActiveHandoffs = () => {
    prune()
    return [...handoffs.values()]
      .sort((a, b) => b.createdAtMs - a.createdAtMs)
      .map((entry) => entry.record)
  }

  /** Look up one active handoff by id. */
  const getHandoff = (id) => {
    prune()
    return handoffs.get(id)?.record ?? null
  }

  /**
   * Dismiss one active handoff by id.
   * @param {string} id
   */
  const dismissHandoff = (id) => {
    prune()
    if (!HANDOFF_ID_RE.test(id)) {
      return { ok: false, status: 400, error: 'Invalid handoff id.' }
    }
    const deleted = handoffs.delete(id)
    return { ok: true, status: 200, deleted }
  }

  /**
   * Create a short-TTL (default 60s) single-use mobile pairing code.
   * @param {Record<string, unknown>} body
   */
  const createPairCode = (body) => {
    prune()
    if (!tokensFile) {
      return { ok: false, status: 503, error: 'Device token store (DSH_TOKENS_FILE) is not configured.' }
    }
    const label = cleanText(body?.label, 64) || 'Mobile Device'
    const rawHandoffId = typeof body?.handoffId === 'string' ? body.handoffId.trim() : ''
    let handoffId = null
    if (rawHandoffId) {
      if (!HANDOFF_ID_RE.test(rawHandoffId) || !handoffs.has(rawHandoffId)) {
        return { ok: false, status: 404, error: 'Referenced handoff was not found or has expired.' }
      }
      handoffId = rawHandoffId
    }

    const ttlSeconds = clampTtl(
      body?.ttlSeconds,
      DEFAULT_PAIR_TTL_SECONDS,
      MIN_PAIR_TTL_SECONDS,
      MAX_PAIR_TTL_SECONDS,
    )
    const nowMs = now()
    const expiresAtMs = nowMs + ttlSeconds * 1000
    const code = randomBytes(24).toString('base64url')
    const id = `pc_${randomBytes(6).toString('hex')}`

    while (pairCodes.size >= maxPairCodes) {
      const oldest = pairCodes.keys().next().value
      if (oldest === undefined) break
      pairCodes.delete(oldest)
    }
    pairCodes.set(id, {
      id,
      codeDigest: sha256Buf(code),
      label,
      handoffId,
      expiresAtMs,
    })

    return {
      ok: true,
      status: 200,
      code,
      label,
      handoffId,
      ttlSeconds,
      expiresAt: new Date(expiresAtMs).toISOString(),
    }
  }

  /**
   * Atomically consume a single-use pairing code and mint a revocable per-device Bearer token.
   * @param {Record<string, unknown>} body
   * @param {string} [clientIp]
   */
  const redeemPairCode = (body, clientIp = 'unknown') => {
    prune()
    if (!checkRedeemRateLimit(clientIp)) {
      return { ok: false, status: 429, error: 'Too many pairing redemption attempts; try again later.' }
    }
    if (!tokensFile) {
      return { ok: false, status: 503, error: 'Device token store (DSH_TOKENS_FILE) is not configured.' }
    }
    const rawCode = typeof body?.code === 'string' ? body.code.trim() : ''
    if (rawCode.length < 16 || rawCode.length > 128 || /\s/.test(rawCode)) {
      return { ok: false, status: 401, error: 'Invalid or expired pairing code.' }
    }

    const candidateDigest = sha256Buf(rawCode)
    let matched = null
    for (const entry of pairCodes.values()) {
      if (timingSafeEqual(candidateDigest, entry.codeDigest)) {
        matched = entry
      }
    }
    if (!matched) {
      return { ok: false, status: 401, error: 'Invalid or expired pairing code.' }
    }

    // Consume immediately (strict single-use; replay always fails).
    pairCodes.delete(matched.id)

    const label = cleanText(body?.deviceLabel, 64) || matched.label || 'Mobile Device'
    const tokenId = `pair-${randomBytes(4).toString('hex')}`
    const bearerToken = `dsh_pair_${randomBytes(32).toString('base64url')}`
    const sha256Hex = sha256Buf(bearerToken).toString('hex')
    const createdAt = new Date(now()).toISOString()

    try {
      appendDeviceTokenRecord(tokensFile, {
        id: tokenId,
        label,
        sha256: sha256Hex,
        createdAt,
      })
    } catch (err) {
      return {
        ok: false,
        status: 500,
        error: err instanceof Error ? err.message : 'Failed to persist paired device token.',
      }
    }

    const handoff = matched.handoffId ? getHandoff(matched.handoffId) : null
    return {
      ok: true,
      status: 200,
      tokenId,
      label,
      bearerToken,
      handoff,
    }
  }

  return {
    publishHandoff,
    listActiveHandoffs,
    getHandoff,
    dismissHandoff,
    createPairCode,
    redeemPairCode,
  }
}

/**
 * Build Node HTTP handlers for `/api/handoff/redeem` (anonymous) and `/api/handoff/*` (authenticated).
 * Exported separately so unit tests can exercise real HTTP round-trips without a full Cordis tree.
 * @param {ReturnType<typeof createHandoffController>} controller
 */
export function createHandoffHttpHandlers(controller) {
  /** @param {import('node:http').IncomingMessage} req @param {import('node:http').ServerResponse} res */
  const handleRedeem = async (req, res) => {
    if (req.method !== 'POST') {
      res.writeHead(405, { Allow: 'POST', 'Cache-Control': 'no-store' })
      res.end()
      return
    }
    const parsed = await readJsonBody(req)
    if (!parsed.ok) {
      writeJson(res, parsed.status, { ok: false, error: parsed.error })
      return
    }
    const out = controller.redeemPairCode(parsed.value, extractClientIp(req))
    if (!out.ok) {
      writeJson(res, out.status, { ok: false, error: out.error })
      return
    }
    writeJson(res, 200, {
      ok: true,
      tokenId: out.tokenId,
      label: out.label,
      bearerToken: out.bearerToken,
      handoff: out.handoff,
    })
  }

  /** @param {import('node:http').IncomingMessage} req @param {import('node:http').ServerResponse} res */
  const handleAuthenticated = async (req, res) => {
    const target = new URL(req.url ?? '/', 'http://localhost')
    const pathname = target.pathname

    if (pathname === '/api/handoff/active') {
      if (req.method !== 'GET') {
        res.writeHead(405, { Allow: 'GET', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      writeJson(res, 200, { ok: true, handoffs: controller.listActiveHandoffs() })
      return
    }

    if (pathname === '/api/handoff/publish') {
      if (req.method !== 'POST') {
        res.writeHead(405, { Allow: 'POST', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      const parsed = await readJsonBody(req)
      if (!parsed.ok) {
        writeJson(res, parsed.status, { ok: false, error: parsed.error })
        return
      }
      const out = controller.publishHandoff(parsed.value)
      if (!out.ok) {
        writeJson(res, out.status, { ok: false, error: out.error })
        return
      }
      writeJson(res, 200, { ok: true, handoff: out.handoff })
      return
    }

    if (pathname === '/api/handoff/pair-code') {
      if (req.method !== 'POST') {
        res.writeHead(405, { Allow: 'POST', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      const parsed = await readJsonBody(req)
      if (!parsed.ok) {
        writeJson(res, parsed.status, { ok: false, error: parsed.error })
        return
      }
      const out = controller.createPairCode(parsed.value)
      if (!out.ok) {
        writeJson(res, out.status, { ok: false, error: out.error })
        return
      }
      writeJson(res, 200, {
        ok: true,
        code: out.code,
        label: out.label,
        handoffId: out.handoffId,
        ttlSeconds: out.ttlSeconds,
        expiresAt: out.expiresAt,
      })
      return
    }

    if (pathname.startsWith('/api/handoff/')) {
      const id = decodeURIComponent(pathname.slice('/api/handoff/'.length))
      if (req.method === 'DELETE') {
        const out = controller.dismissHandoff(id)
        if (!out.ok) {
          writeJson(res, out.status, { ok: false, error: out.error })
          return
        }
        writeJson(res, 200, { ok: true, deleted: out.deleted })
        return
      }
      if (req.method === 'GET') {
        const record = controller.getHandoff(id)
        if (!record) {
          writeJson(res, 404, { ok: false, error: 'Handoff not found or expired.' })
          return
        }
        writeJson(res, 200, { ok: true, handoff: record })
        return
      }
      res.writeHead(405, { Allow: 'GET, DELETE', 'Cache-Control': 'no-store' })
      res.end()
      return
    }

    writeJson(res, 404, { ok: false, error: 'Not found.' })
  }

  return { handleRedeem, handleAuthenticated }
}

/**
 * Cordis plugin entrypoint registering `/api/handoff/*` routes under `webServer`.
 * @param {any} ctx
 * @param {{ tokensFile?: string }} [config]
 */
export function apply(ctx, config = {}) {
  const defaultTokensFile = `${process.env.DSH_HOME || '/var/lib/dsh'}/auth-tokens.json`
  const tokensFile = typeof config?.tokensFile === 'string' && config.tokensFile.trim()
    ? config.tokensFile.trim()
    : (process.env.DSH_TOKENS_FILE || defaultTokensFile)

  const controller = createHandoffController({
    tokensFile,
    onHandoffPublished(record) {
      ctx.emit('dsh-handoff/published', record)
    },
  })
  const { handleRedeem, handleAuthenticated } = createHandoffHttpHandlers(controller)

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/api/handoff/redeem',
    auth: 'anonymous',
    handler: handleRedeem,
  }), 'session-handoff: /api/handoff/redeem')

  ctx.effect(() => ctx.webServer.register({
    kind: 'prefix',
    path: '/api/handoff',
    handler: handleAuthenticated,
  }), 'session-handoff: /api/handoff/*')
}
