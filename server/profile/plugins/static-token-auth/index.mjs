/**
 * Persistent multi-device Bearer Token + same-origin HttpOnly session cookie auth plugin
 * with per-device revocation and redacted structured JSONL audit logging.
 *
 * Backward-compatible with a single static `DSH_API_TOKEN` (`primary` token and legacy v1
 * session cookies). Optional `auth-tokens.json` stores only SHA-256 digests of additional
 * device tokens (`{ id, label, sha256, createdAt, revokedAt }`), hot-reloaded on file
 * stat changes so revoking one device immediately invalidates both its Bearer token and
 * its device-bound Web Cookie without restarting the server or affecting other devices.
 */
import { createHash, createHmac, timingSafeEqual } from 'node:crypto'
import { appendFileSync, chmodSync, mkdirSync, readFileSync, renameSync, statSync } from 'node:fs'
import { dirname } from 'node:path'

export const name = 'static-token-auth'
export const inject = ['connection', 'connection.authentication', 'webServer']

const MIN_TOKEN_BYTES = 32
const SESSION_COOKIE_NAME = 'dsh_session'
const SESSION_COOKIE_MAX_AGE_SECONDS = 30 * 24 * 60 * 60
const AUDIT_LOG_MAX_BYTES = 5 * 1024 * 1024
const SHA256_HEX_RE = /^[a-f0-9]{64}$/i
const TOKEN_ID_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/**
 * Extract one case-insensitive header value from either Fetch Headers or node:http headers.
 * @param {Headers | Record<string, string | readonly string[] | undefined>} headers
 * @param {string} targetLower
 * @returns {string | undefined}
 */
function readHeader(headers, targetLower) {
  if (!headers) return undefined
  if (headers instanceof Headers) {
    return headers.get(targetLower) ?? undefined
  }
  const direct = headers[targetLower]
  if (typeof direct === 'string') return direct
  if (Array.isArray(direct) && direct.length > 0) {
    return direct.join('; ')
  }
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === targetLower) {
      if (typeof value === 'string') return value
      if (Array.isArray(value) && value.length > 0) return value.join('; ')
    }
  }
  return undefined
}

/**
 * Parse a Bearer token from an Authorization header value.
 * @param {string | undefined} raw
 * @returns {string | undefined}
 */
function parseBearerToken(raw) {
  if (typeof raw !== 'string') return undefined
  const match = /^Bearer[ \t]+([^\s]+)[ \t]*$/i.exec(raw.trim())
  return match?.[1]
}

/**
 * Parse one named cookie value from a Cookie header string.
 * @param {string | undefined} cookieHeader
 * @param {string} targetName
 * @returns {string | undefined}
 */
function readCookie(cookieHeader, targetName) {
  if (typeof cookieHeader !== 'string' || cookieHeader.length === 0) return undefined
  const parts = cookieHeader.split(';')
  for (const part of parts) {
    const eq = part.indexOf('=')
    if (eq === -1) continue
    const k = part.slice(0, eq).trim()
    if (k === targetName) {
      const val = part.slice(eq + 1).trim()
      return val.length > 0 ? val : undefined
    }
  }
  return undefined
}

/**
 * Compute a fixed 32-byte SHA-256 digest so timingSafeEqual never leaks token length.
 * @param {string} value
 * @returns {Buffer}
 */
export function digestToken(value) {
  return createHash('sha256').update(value, 'utf8').digest()
}

/**
 * Derive a device-bound opaque cookie value (`<tokenId>.<hmac>`) using the server's
 * primary secret and the device token's SHA-256 hex digest (no plaintext token storage).
 * @param {string} primaryToken
 * @param {string} tokenId
 * @param {string} tokenSha256Hex
 * @returns {string}
 */
export function deriveDeviceCookieValue(primaryToken, tokenId, tokenSha256Hex) {
  const mac = createHmac('sha256', primaryToken)
    .update(`dsh-web-session-cookie-v2:${tokenId}:${tokenSha256Hex.toLowerCase()}`, 'utf8')
    .digest('hex')
  return `${tokenId}.${mac}`
}

/**
 * Detect whether the incoming request arrived over HTTPS (directly or behind a TLS reverse proxy).
 * @param {import('node:http').IncomingMessage} req
 * @param {string} serverProtocol
 * @returns {boolean}
 */
function isHttpsRequest(req, serverProtocol) {
  if (serverProtocol === 'https:') return true
  const forwarded = readHeader(req.headers, 'x-forwarded-proto')
  if (typeof forwarded !== 'string') return false
  return forwarded.split(',')[0]?.trim().toLowerCase() === 'https'
}

/**
 * Sanitize a short metadata field for audit JSONL (strips control chars and caps length).
 * @param {unknown} raw
 * @param {number} maxLen
 * @returns {string}
 */
function cleanAuditField(raw, maxLen = 128) {
  if (typeof raw !== 'string') return ''
  return raw.replace(/[\r\n\t\x00-\x1f\x7f]/g, ' ').trim().slice(0, maxLen)
}

/**
 * Extract a client IP string from proxy headers or socket remoteAddress.
 * @param {Headers | Record<string, string | readonly string[] | undefined>} headers
 * @param {string | undefined} remoteAddress
 * @returns {string}
 */
function extractClientIp(headers, remoteAddress) {
  const xff = readHeader(headers, 'x-forwarded-for')
  if (typeof xff === 'string' && xff.trim().length > 0) {
    return cleanAuditField(xff.split(',')[0], 64)
  }
  const realIp = readHeader(headers, 'x-real-ip')
  if (typeof realIp === 'string' && realIp.trim().length > 0) {
    return cleanAuditField(realIp, 64)
  }
  return cleanAuditField(remoteAddress ?? 'unknown', 64) || 'unknown'
}

/**
 * Strip query strings from a URL/path before writing to audit logs so query parameters are never logged.
 * @param {string | undefined} rawUrl
 * @returns {string}
 */
function sanitizeAuditPath(rawUrl) {
  if (typeof rawUrl !== 'string' || rawUrl.length === 0) return '/'
  let path = rawUrl
  if (/^https?:\/\//i.test(path)) {
    try {
      path = new URL(path).pathname
    } catch {
      path = '/'
    }
  }
  const qIdx = path.indexOf('?')
  if (qIdx !== -1) path = path.slice(0, qIdx)
  return cleanAuditField(path, 200) || '/'
}

/**
 * Write one JSON response with `Cache-Control: no-store`.
 * @param {import('node:http').ServerResponse} res
 * @param {number} status
 * @param {unknown} payload
 * @param {Record<string, string | string[]>} [extraHeaders]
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
 * Build a standalone multi-token verifier + redacted audit logger (testable without Cordis).
 * @param {{
 *   token: string,
 *   tokensFile?: string,
 *   auditLogPath?: string,
 *   auditMaxBytes?: number,
 * }} options
 */
export function createAuthController(options) {
  const token = options?.token
  if (typeof token !== 'string' || token.length === 0) {
    throw new Error('static-token-auth: DSH_API_TOKEN is required and must be a non-empty string')
  }
  if (token.trim() !== token || /\s/.test(token)) {
    throw new Error('static-token-auth: DSH_API_TOKEN must not contain whitespace')
  }
  if (Buffer.byteLength(token, 'utf8') < MIN_TOKEN_BYTES) {
    throw new Error(`static-token-auth: DSH_API_TOKEN must be at least ${String(MIN_TOKEN_BYTES)} bytes`)
  }

  const tokensFile = typeof options.tokensFile === 'string' && options.tokensFile.trim().length > 0
    ? options.tokensFile.trim()
    : undefined
  const rawAuditPath = typeof options.auditLogPath === 'string' ? options.auditLogPath.trim() : ''
  const auditLogPath = rawAuditPath.length > 0 && rawAuditPath.toLowerCase() !== 'off'
    ? rawAuditPath
    : undefined
  const auditMaxBytes = typeof options.auditMaxBytes === 'number' && options.auditMaxBytes >= 4096
    ? options.auditMaxBytes
    : AUDIT_LOG_MAX_BYTES

  const primaryDigest = digestToken(token)
  const primarySha256Hex = primaryDigest.toString('hex')
  const primaryCookieV2 = deriveDeviceCookieValue(token, 'primary', primarySha256Hex)
  const primaryCookieV2Digest = digestToken(primaryCookieV2)
  // Legacy v1 cookie derived prior to Task 43 so existing logged-in browser sessions stay valid.
  const primaryCookieV1 = createHmac('sha256', token)
    .update('dsh-web-session-cookie-v1', 'utf8')
    .digest('hex')
  const primaryCookieV1Digest = digestToken(primaryCookieV1)

  const primaryRecord = {
    id: 'primary',
    label: 'primary',
    sha256Hex: primarySha256Hex,
    digest: primaryDigest,
    cookieValue: primaryCookieV2,
    cookieDigest: primaryCookieV2Digest,
    legacyCookieDigest: primaryCookieV1Digest,
    revoked: false,
  }

  /** @type {{ signature: string, devices: Array<typeof primaryRecord> }} */
  let cache = { signature: '', devices: [] }

  const parseDeviceRecords = (rawText) => {
    const parsed = JSON.parse(rawText)
    const list = Array.isArray(parsed)
      ? parsed
      : (parsed && typeof parsed === 'object' && Array.isArray(parsed.tokens) ? parsed.tokens : [])
    const out = []
    const seen = new Set(['primary'])
    for (const item of list) {
      if (!item || typeof item !== 'object') continue
      const id = typeof item.id === 'string' ? item.id.trim() : ''
      const sha256Hex = typeof item.sha256 === 'string' ? item.sha256.trim().toLowerCase() : ''
      if (!TOKEN_ID_RE.test(id) || seen.has(id) || !SHA256_HEX_RE.test(sha256Hex)) continue
      seen.add(id)
      const label = cleanAuditField(typeof item.label === 'string' && item.label.trim() ? item.label : id, 80)
      const revoked = typeof item.revokedAt === 'string' && item.revokedAt.trim().length > 0
      const cookieValue = deriveDeviceCookieValue(token, id, sha256Hex)
      out.push({
        id,
        label,
        sha256Hex,
        digest: Buffer.from(sha256Hex, 'hex'),
        cookieValue,
        cookieDigest: digestToken(cookieValue),
        legacyCookieDigest: undefined,
        revoked,
      })
    }
    return out
  }

  const getAllRecords = () => {
    if (!tokensFile) return [primaryRecord]
    try {
      const st = statSync(tokensFile)
      const sig = `${String(st.mtimeMs)}:${String(st.size)}:${String(st.ino)}`
      if (sig !== cache.signature) {
        const raw = readFileSync(tokensFile, 'utf8')
        cache = { signature: sig, devices: parseDeviceRecords(raw) }
      }
    } catch (err) {
      if (err && typeof err === 'object' && 'code' in err && err.code === 'ENOENT') {
        cache = { signature: 'ENOENT', devices: [] }
      }
      // On transient read/parse failure, retain last good snapshot rather than locking out primary.
    }
    return [primaryRecord, ...cache.devices]
  }

  /**
   * Append one strictly redacted audit record (never accepts or writes raw tokens/cookies).
   * @param {{
   *   event: string,
   *   mechanism?: string,
   *   tokenId?: string | null,
   *   label?: string | null,
   *   method?: string,
   *   path?: string,
   *   ip?: string,
   * }} entry
   */
  const writeAudit = (entry) => {
    if (!auditLogPath) return
    try {
      mkdirSync(dirname(auditLogPath), { recursive: true, mode: 0o700 })
      try {
        const st = statSync(auditLogPath)
        if (st.size >= auditMaxBytes) {
          renameSync(auditLogPath, `${auditLogPath}.1`)
        }
      } catch (statErr) {
        // Ignore ENOENT before first log line is written.
        void statErr
      }
      const line = `${JSON.stringify({
        ts: new Date().toISOString(),
        event: cleanAuditField(entry.event, 48),
        mechanism: entry.mechanism ? cleanAuditField(entry.mechanism, 24) : 'none',
        tokenId: entry.tokenId ? cleanAuditField(entry.tokenId, 64) : null,
        label: entry.label ? cleanAuditField(entry.label, 80) : null,
        method: cleanAuditField(entry.method ?? 'UNKNOWN', 16),
        path: sanitizeAuditPath(entry.path),
        ip: cleanAuditField(entry.ip ?? 'unknown', 64) || 'unknown',
      })}\n`
      appendFileSync(auditLogPath, line, { encoding: 'utf8', mode: 0o600 })
      chmodSync(auditLogPath, 0o600)
    } catch (writeErr) {
      // Never crash request handling if audit disk append fails.
      void writeErr
    }
  }

  /**
   * Verify Bearer header or session Cookie across primary + hot-reloaded device tokens.
   * Scans all records in constant time to avoid timing leaks on token existence.
   * @param {Headers | Record<string, string | readonly string[] | undefined>} headers
   * @returns {{
   *   ok: boolean,
   *   revoked: boolean,
   *   mechanism: 'bearer' | 'cookie' | 'none',
   *   record?: typeof primaryRecord,
   * }}
   */
  const verifyHeaders = (headers) => {
    const records = getAllRecords()

    const presentedBearer = parseBearerToken(readHeader(headers, 'authorization'))
    if (presentedBearer !== undefined) {
      const presentedDigest = digestToken(presentedBearer)
      let matchedActive
      let matchedRevoked
      for (const rec of records) {
        if (timingSafeEqual(presentedDigest, rec.digest)) {
          if (rec.revoked) {
            matchedRevoked = rec
          } else {
            matchedActive = rec
          }
        }
      }
      if (matchedActive) {
        return { ok: true, revoked: false, mechanism: 'bearer', record: matchedActive }
      }
      if (matchedRevoked) {
        return { ok: false, revoked: true, mechanism: 'bearer', record: matchedRevoked }
      }
      return { ok: false, revoked: false, mechanism: 'bearer' }
    }

    const cookieVal = readCookie(readHeader(headers, 'cookie'), SESSION_COOKIE_NAME)
    if (cookieVal !== undefined) {
      const cookieDigest = digestToken(cookieVal)
      let matchedActive
      let matchedRevoked
      for (const rec of records) {
        const matchesV2 = timingSafeEqual(cookieDigest, rec.cookieDigest)
        const matchesV1 = rec.legacyCookieDigest !== undefined
          && timingSafeEqual(cookieDigest, rec.legacyCookieDigest)
        if (matchesV2 || matchesV1) {
          if (rec.revoked) {
            matchedRevoked = rec
          } else {
            matchedActive = rec
          }
        }
      }
      if (matchedActive) {
        return { ok: true, revoked: false, mechanism: 'cookie', record: matchedActive }
      }
      if (matchedRevoked) {
        return { ok: false, revoked: true, mechanism: 'cookie', record: matchedRevoked }
      }
      return { ok: false, revoked: false, mechanism: 'cookie' }
    }

    return { ok: false, revoked: false, mechanism: 'none' }
  }

  return {
    verifyHeaders,
    writeAudit,
    extractClientIp,
    sanitizeAuditPath,
  }
}

/**
 * Validate configured static token, register the multi-token Bearer/Cookie verifier,
 * and mount `/auth/status`, `/auth/session`, and `/auth/logout` for same-origin browser clients.
 * @param {import('@deepseek-ai/cordis').Context} ctx
 * @param {{ token?: string, tokensFile?: string, auditLogPath?: string }} [config]
 */
export function apply(ctx, config) {
  const controller = createAuthController({
    token: config?.token ?? '',
    tokensFile: config?.tokensFile,
    auditLogPath: config?.auditLogPath,
  })

  const ownerPeer = ctx.connection.createPeer({
    principal: { kind: 'owner' },
    interactions: 'answer',
  })

  ctx.connection.authentication.register({
    authenticate(request) {
      if (ownerPeer.signal.aborted) return undefined
      const result = controller.verifyHeaders(request.headers)
      const ip = controller.extractClientIp(request.headers, undefined)
      const method = typeof request.method === 'string' ? request.method : 'RPC'
      const path = controller.sanitizeAuditPath(typeof request.url === 'string' ? request.url : '/api')

      if (result.ok && result.record) {
        controller.writeAudit({
          event: 'auth_ok',
          mechanism: result.mechanism,
          tokenId: result.record.id,
          label: result.record.label,
          method,
          path,
          ip,
        })
        return ownerPeer
      }

      if (result.revoked && result.record) {
        controller.writeAudit({
          event: 'token_revoked_reject',
          mechanism: result.mechanism,
          tokenId: result.record.id,
          label: result.record.label,
          method,
          path,
          ip,
        })
      } else {
        controller.writeAudit({
          event: 'auth_fail',
          mechanism: result.mechanism,
          tokenId: null,
          label: null,
          method,
          path,
          ip,
        })
      }
      return undefined
    },
  })

  const buildCookieHeader = (value, maxAgeSeconds, secure) => {
    const attrs = [
      `${SESSION_COOKIE_NAME}=${value}`,
      'Path=/',
      'HttpOnly',
      'SameSite=Strict',
      `Max-Age=${String(maxAgeSeconds)}`,
    ]
    if (secure) attrs.push('Secure')
    return attrs.join('; ')
  }

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/auth/status',
    auth: 'anonymous',
    handler(req, res) {
      if (req.method !== 'GET' && req.method !== 'HEAD') {
        res.writeHead(405, { Allow: 'GET, HEAD', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      const verified = ownerPeer.signal.aborted
        ? { ok: false, revoked: false, mechanism: 'none' }
        : controller.verifyHeaders(req.headers)
      if (req.method === 'HEAD') {
        res.writeHead(200, { 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      writeJson(res, 200, {
        authenticated: verified.ok,
        ...(verified.ok && verified.record
          ? { tokenId: verified.record.id, label: verified.record.label }
          : {}),
      })
    },
  }), 'static-token-auth: /auth/status')

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/auth/session',
    auth: 'anonymous',
    handler(req, res) {
      if (req.method !== 'POST') {
        res.writeHead(405, { Allow: 'POST', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      if (ownerPeer.signal.aborted) {
        writeJson(res, 503, { ok: false, error: 'authentication unavailable' })
        return
      }
      const verified = controller.verifyHeaders(req.headers)
      const ip = controller.extractClientIp(req.headers, req.socket?.remoteAddress)
      if (!verified.ok || !verified.record) {
        controller.writeAudit({
          event: verified.revoked ? 'token_revoked_reject' : 'session_login_fail',
          mechanism: verified.mechanism,
          tokenId: verified.record?.id ?? null,
          label: verified.record?.label ?? null,
          method: req.method,
          path: '/auth/session',
          ip,
        })
        writeJson(res, 401, { ok: false, error: 'invalid bearer token' })
        return
      }
      controller.writeAudit({
        event: 'session_login_ok',
        mechanism: verified.mechanism,
        tokenId: verified.record.id,
        label: verified.record.label,
        method: req.method,
        path: '/auth/session',
        ip,
      })
      const secure = isHttpsRequest(req, ctx.webServer.protocol)
      writeJson(
        res,
        200,
        {
          ok: true,
          authenticated: true,
          tokenId: verified.record.id,
          label: verified.record.label,
        },
        { 'Set-Cookie': buildCookieHeader(verified.record.cookieValue, SESSION_COOKIE_MAX_AGE_SECONDS, secure) },
      )
    },
  }), 'static-token-auth: /auth/session')

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/auth/logout',
    auth: 'anonymous',
    handler(req, res) {
      if (req.method !== 'POST') {
        res.writeHead(405, { Allow: 'POST', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      const verified = controller.verifyHeaders(req.headers)
      const ip = controller.extractClientIp(req.headers, req.socket?.remoteAddress)
      controller.writeAudit({
        event: 'session_logout',
        mechanism: verified.mechanism,
        tokenId: verified.record?.id ?? null,
        label: verified.record?.label ?? null,
        method: req.method,
        path: '/auth/logout',
        ip,
      })
      const secure = isHttpsRequest(req, ctx.webServer.protocol)
      writeJson(
        res,
        200,
        { ok: true, authenticated: false },
        { 'Set-Cookie': buildCookieHeader('', 0, secure) },
      )
    },
  }), 'static-token-auth: /auth/logout')
}
