/**
 * Pure-Host Outbound WSS Reverse Bridge plugin for clientless DSH API Server (`desktop-bridge`).
 *
 * Allows a Mac/Linux `DSH Desktop` running a strictly loopback-only Local Agent (`127.0.0.1:23081`)
 * to opt in to remote control by opening an authenticated outbound WSS tunnel to `dsh-server`:
 *   - `UPGRADE /api/bridge/agent`           Desktop outbound WSS tunnel (auth, heartbeat, single-active)
 *   - `GET     /api/bridge/nodes`           Redacted list of online bridged desktop nodes
 *   - `*       /api/bridge/proxy/<id>/*`    Transparent HTTP JSON / Multipart / binary / Git / Changes proxy
 *   - `UPGRADE /api/bridge/mux?node=<id>`   Transparent bidirectional `/api/remote.mux` WS frame relay
 *
 * All four endpoints sit inside `webServer` + `static-token-auth`'s default `'required'` auth fence,
 * requiring zero public IP/port forwarding on Mac and zero VPN slots on iOS.
 */
import { randomBytes } from 'node:crypto'

import {
  DEFAULT_MAX_WS_PAYLOAD_BYTES,
  acceptWebSocketUpgrade,
} from './ws-codec.mjs'

export const name = 'desktop-bridge'
export const inject = ['webServer']

const NODE_ID_RE = /^[A-Za-z0-9._-]{1,64}$/
const DEFAULT_HEARTBEAT_MS = 20_000
const DEFAULT_HTTP_TIMEOUT_MS = 120_000
const MAX_HTTP_BODY_BYTES = DEFAULT_MAX_WS_PAYLOAD_BYTES
const MAX_PENDING_REQUESTS_PER_NODE = 64
const MAX_CLIENT_SOCKETS_PER_NODE = 16

const STRIPPED_REQ_HEADERS = new Set([
  'host',
  'authorization',
  'cookie',
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailers',
  'transfer-encoding',
  'upgrade',
  'content-length',
  'accept-encoding',
])

const ALLOWED_RES_HEADERS = new Set([
  'content-type',
  'content-disposition',
  'cache-control',
  'etag',
  'last-modified',
  'allow',
  'vary',
])

/**
 * Strip ASCII control characters and cap display metadata length.
 * @param {unknown} raw
 * @param {number} maxLen
 * @returns {string}
 */
function cleanText(raw, maxLen) {
  if (typeof raw !== 'string') return ''
  return raw.replace(/[\r\n\t\x00-\x1f\x7f]/g, ' ').trim().slice(0, maxLen)
}

/**
 * Write a JSON response with `Cache-Control: no-store`.
 * @param {import('node:http').ServerResponse} res
 * @param {number} status
 * @param {unknown} payload
 */
function writeJson(res, status, payload) {
  const body = JSON.stringify(payload)
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'Content-Length': String(Buffer.byteLength(body)),
  })
  res.end(body)
}

/**
 * Reject a pre-upgrade HTTP socket with a clean status line and close.
 * @param {import('node:stream').Duplex} socket
 * @param {number} status
 * @param {string} reason
 * @param {string} body
 */
function rejectUpgrade(socket, status, reason, body) {
  const text = `${body}\n`
  socket.end(
    `HTTP/1.1 ${status} ${reason}\r\n`
      + 'Connection: close\r\n'
      + 'Cache-Control: no-store\r\n'
      + 'Content-Type: text/plain; charset=utf-8\r\n'
      + `Content-Length: ${Buffer.byteLength(text)}\r\n\r\n`
      + text,
  )
}

/**
 * Read a bounded raw request body buffer from Node `IncomingMessage`.
 * @param {import('node:http').IncomingMessage} req
 * @param {number} [maxBytes]
 * @returns {Promise<{ ok: true, body: Buffer } | { ok: false, status: number, error: string }>}
 */
async function readRawBody(req, maxBytes = MAX_HTTP_BODY_BYTES) {
  const chunks = []
  let total = 0
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
    total += buf.length
    if (total > maxBytes) {
      return { ok: false, status: 413, error: 'Request body exceeds maximum bridge proxy size.' }
    }
    chunks.push(buf)
  }
  return { ok: true, body: chunks.length > 0 ? Buffer.concat(chunks) : Buffer.alloc(0) }
}

/**
 * Filter incoming client HTTP request headers before forwarding over the bridge tunnel.
 * Explicitly strips `Authorization`, `Cookie`, and `Host` so the remote desktop bridge agent
 * injects its own loopback credentials without ever receiving cloud credentials.
 * @param {Record<string, string | string[] | undefined>} rawHeaders
 * @returns {Record<string, string>}
 */
export function sanitizeForwardedRequestHeaders(rawHeaders) {
  /** @type {Record<string, string>} */
  const out = {}
  for (const [key, val] of Object.entries(rawHeaders ?? {})) {
    const lower = key.toLowerCase()
    if (STRIPPED_REQ_HEADERS.has(lower)) continue
    if (typeof val === 'string') {
      out[lower] = val
    } else if (Array.isArray(val) && val.length > 0) {
      out[lower] = val.join(', ')
    }
  }
  return out
}

/**
 * Filter HTTP response headers returned by a desktop bridge agent.
 * @param {unknown} rawHeaders
 * @returns {Record<string, string>}
 */
export function sanitizeForwardedResponseHeaders(rawHeaders) {
  /** @type {Record<string, string>} */
  const out = {}
  if (!rawHeaders || typeof rawHeaders !== 'object') return out
  for (const [key, val] of Object.entries(rawHeaders)) {
    const lower = key.toLowerCase()
    if (!ALLOWED_RES_HEADERS.has(lower) && !lower.startsWith('x-dsh-')) continue
    if (typeof val === 'string') {
      out[lower] = val.replace(/[\r\n]/g, '')
    }
  }
  return out
}

/**
 * Parse `/api/bridge/proxy/<nodeId>/<innerPath>?<query>` safely, rejecting invalid nodeIds
 * or path traversal segments.
 * @param {string} rawUrl
 * @returns {{ ok: true, nodeId: string, innerPath: string } | { ok: false, status: number, error: string }}
 */
export function parseBridgeProxyTarget(rawUrl) {
  const rawStr = typeof rawUrl === 'string' && rawUrl.length > 0 ? rawUrl : '/'
  const qIdx = rawStr.indexOf('?')
  const rawPathname = qIdx === -1 ? rawStr : rawStr.slice(0, qIdx)
  let rawDecoded
  try {
    rawDecoded = decodeURIComponent(rawPathname)
  } catch {
    return { ok: false, status: 400, error: 'Invalid percent-encoding in proxy URL.' }
  }
  if (rawDecoded.includes('\0') || rawDecoded.split('/').some((seg) => seg === '..')) {
    return { ok: false, status: 400, error: 'Path traversal is not permitted across bridge proxy.' }
  }
  let target
  try {
    target = new URL(rawStr, 'http://localhost')
  } catch {
    return { ok: false, status: 400, error: 'Malformed proxy URL.' }
  }
  const prefix = '/api/bridge/proxy/'
  if (!target.pathname.startsWith(prefix)) {
    return { ok: false, status: 404, error: 'Unknown bridge proxy route.' }
  }
  const rest = target.pathname.slice(prefix.length)
  const slashIdx = rest.indexOf('/')
  const rawNodeId = slashIdx === -1 ? rest : rest.slice(0, slashIdx)
  let nodeId
  try {
    nodeId = decodeURIComponent(rawNodeId)
  } catch {
    return { ok: false, status: 400, error: 'Invalid percent-encoding in nodeId.' }
  }
  if (!NODE_ID_RE.test(nodeId)) {
    return { ok: false, status: 400, error: 'Invalid bridge nodeId.' }
  }
  const innerPathname = slashIdx === -1 ? '/' : rest.slice(slashIdx)
  return {
    ok: true,
    nodeId,
    innerPath: `${innerPathname}${target.search}`,
  }
}

/**
 * Standalone testable Desktop Bridge registry managing outbound agent tunnels, HTTP RPC/binary
 * forwarding, and concurrent `/api/remote.mux` WebSocket relays.
 * @param {{
 *   heartbeatMs?: number,
 *   httpTimeoutMs?: number,
 *   now?: () => number,
 * }} [options]
 */
export function createBridgeRegistry(options = {}) {
  const heartbeatMs = options.heartbeatMs ?? DEFAULT_HEARTBEAT_MS
  const httpTimeoutMs = options.httpTimeoutMs ?? DEFAULT_HTTP_TIMEOUT_MS
  const now = typeof options.now === 'function' ? options.now : () => Date.now()

  /**
   * @typedef {{
   *   nodeId: string,
   *   name: string,
   *   platform: string,
   *   workspace: string | null,
   *   connectedAt: string,
   *   lastSeenMs: number,
   *   expiresAt: string | null,
   *   ws: import('./ws-codec.mjs').WsConnection,
   *   pendingHttp: Map<string, { resolve: Function, reject: Function, timer: NodeJS.Timeout }>,
   *   clientSockets: Map<string, import('./ws-codec.mjs').WsConnection>,
   *   heartbeatTimer: NodeJS.Timeout | null,
   * }} BridgeNodeSession
   */

  /** @type {Map<string, BridgeNodeSession>} */
  const nodes = new Map()

  /**
   * Tear down one session and release all pending HTTP calls and proxied client WS channels.
   * @param {BridgeNodeSession} session
   * @param {string} reason
   */
  const cleanupSession = (session, reason) => {
    if (session.heartbeatTimer) {
      clearInterval(session.heartbeatTimer)
      session.heartbeatTimer = null
    }
    if (nodes.get(session.nodeId) === session) {
      nodes.delete(session.nodeId)
    }
    for (const [reqId, pending] of session.pendingHttp) {
      clearTimeout(pending.timer)
      session.pendingHttp.delete(reqId)
      pending.reject({ status: 503, error: reason })
    }
    for (const [wsId, clientWs] of session.clientSockets) {
      session.clientSockets.delete(wsId)
      clientWs.close(1012, reason)
    }
  }

  /**
   * Register one authenticated Desktop agent tunnel (single-active per `nodeId`).
   * @param {import('./ws-codec.mjs').WsConnection} agentWs
   * @param {{ nodeId: string, name?: string, platform?: string, workspace?: string | null, expiresAt?: string | null }} meta
   */
  const registerAgent = (agentWs, meta) => {
    const nodeId = typeof meta?.nodeId === 'string' ? meta.nodeId.trim() : ''
    if (!NODE_ID_RE.test(nodeId)) {
      agentWs.close(1008, 'Invalid nodeId')
      return null
    }

    const previous = nodes.get(nodeId)
    const nowMs = now()
    /** @type {BridgeNodeSession} */
    const session = {
      nodeId,
      name: cleanText(meta?.name, 80) || nodeId,
      platform: cleanText(meta?.platform, 32) || 'desktop',
      workspace: cleanText(meta?.workspace, 256) || null,
      connectedAt: new Date(nowMs).toISOString(),
      lastSeenMs: nowMs,
      expiresAt: cleanText(meta?.expiresAt, 64) || null,
      ws: agentWs,
      pendingHttp: new Map(),
      clientSockets: new Map(),
      heartbeatTimer: null,
    }

    // Install new session before closing previous so single-active replacement never creates an offline gap.
    nodes.set(nodeId, session)
    if (previous) {
      cleanupSession(previous, 'Superseded by newer desktop bridge connection')
      previous.ws.close(1000, 'Replaced by newer connection')
    }

    agentWs.on('pong', () => {
      session.lastSeenMs = now()
    })

    agentWs.on('message', (data, isBinary) => {
      session.lastSeenMs = now()
      if (isBinary || typeof data !== 'string') return
      let msg
      try {
        msg = JSON.parse(data)
      } catch {
        return
      }
      if (!msg || typeof msg !== 'object') return

      if (msg.type === 'hello') {
        const nextName = cleanText(msg.name, 80)
        if (nextName) session.name = nextName
        const nextPlatform = cleanText(msg.platform, 32)
        if (nextPlatform) session.platform = nextPlatform
        if (typeof msg.workspace === 'string') {
          session.workspace = cleanText(msg.workspace, 256) || null
        }
        if (typeof msg.expiresAt === 'string') {
          session.expiresAt = cleanText(msg.expiresAt, 64) || null
        }
        agentWs.sendText(JSON.stringify({
          type: 'welcome',
          nodeId: session.nodeId,
          serverTime: new Date(now()).toISOString(),
        }))
        return
      }

      if (msg.type === 'http-res' && typeof msg.reqId === 'string') {
        const pending = session.pendingHttp.get(msg.reqId)
        if (!pending) return
        clearTimeout(pending.timer)
        session.pendingHttp.delete(msg.reqId)
        const status = Number.isInteger(msg.status) && msg.status >= 100 && msg.status <= 599
          ? msg.status
          : 502
        const bodyBuf = typeof msg.bodyBase64 === 'string' && msg.bodyBase64.length > 0
          ? Buffer.from(msg.bodyBase64, 'base64')
          : Buffer.alloc(0)
        pending.resolve({
          status,
          headers: sanitizeForwardedResponseHeaders(msg.headers),
          bodyBuf,
        })
        return
      }

      if (msg.type === 'http-err' && typeof msg.reqId === 'string') {
        const pending = session.pendingHttp.get(msg.reqId)
        if (!pending) return
        clearTimeout(pending.timer)
        session.pendingHttp.delete(msg.reqId)
        const status = Number.isInteger(msg.status) && msg.status >= 400 && msg.status <= 599
          ? msg.status
          : 502
        pending.reject({
          status,
          error: cleanText(msg.error, 240) || 'Desktop local agent request failed.',
        })
        return
      }

      if (msg.type === 'ws-data' && typeof msg.wsId === 'string') {
        const clientWs = session.clientSockets.get(msg.wsId)
        if (!clientWs || clientWs.closed) return
        if (msg.binary === true) {
          const buf = typeof msg.data === 'string' ? Buffer.from(msg.data, 'base64') : Buffer.alloc(0)
          clientWs.sendBinary(buf)
        } else if (typeof msg.data === 'string') {
          clientWs.sendText(msg.data)
        }
        return
      }

      if (msg.type === 'ws-close' && typeof msg.wsId === 'string') {
        const clientWs = session.clientSockets.get(msg.wsId)
        if (!clientWs) return
        session.clientSockets.delete(msg.wsId)
        const code = Number.isInteger(msg.code) && msg.code >= 1000 && msg.code <= 4999 ? msg.code : 1000
        const reason = cleanText(msg.reason, 120)
        clientWs.close(code, reason)
      }
    })

    agentWs.on('close', () => {
      cleanupSession(session, 'Desktop bridge node disconnected')
    })

    agentWs.on('error', () => {
      cleanupSession(session, 'Desktop bridge tunnel error')
    })

    if (heartbeatMs > 0) {
      session.heartbeatTimer = setInterval(() => {
        if (agentWs.closed) {
          cleanupSession(session, 'Desktop bridge tunnel closed')
          return
        }
        if (now() - session.lastSeenMs > heartbeatMs * 2 + 5_000) {
          cleanupSession(session, 'Desktop bridge heartbeat timed out')
          agentWs.close(1001, 'Heartbeat timeout')
          return
        }
        agentWs.ping()
      }, heartbeatMs)
      session.heartbeatTimer.unref?.()
    }

    agentWs.sendText(JSON.stringify({
      type: 'welcome',
      nodeId: session.nodeId,
      serverTime: new Date(nowMs).toISOString(),
    }))

    return session
  }

  /** Return redacted metadata for all online desktop nodes. */
  const listNodes = () => {
    return [...nodes.values()].map((s) => ({
      nodeId: s.nodeId,
      name: s.name,
      platform: s.platform,
      workspace: s.workspace,
      connectedAt: s.connectedAt,
      lastSeenAt: new Date(s.lastSeenMs).toISOString(),
      expiresAt: s.expiresAt,
      activeStreams: s.clientSockets.size,
    }))
  }

  /** Check whether `nodeId` is currently online. */
  const hasNode = (nodeId) => nodes.has(nodeId)

  /**
   * Forward one HTTP request across the outbound WSS tunnel to `nodeId`.
   * @param {string} nodeId
   * @param {{ method: string, path: string, headers: Record<string, string>, bodyBuf: Buffer }} reqSpec
   * @returns {Promise<{ status: number, headers: Record<string, string>, bodyBuf: Buffer }>}
   */
  const forwardHttp = (nodeId, reqSpec) => {
    const session = nodes.get(nodeId)
    if (!session || session.ws.closed) {
      return Promise.reject({ status: 503, error: `Desktop bridge node "${nodeId}" is offline.` })
    }
    if (session.pendingHttp.size >= MAX_PENDING_REQUESTS_PER_NODE) {
      return Promise.reject({ status: 429, error: 'Too many concurrent requests to desktop bridge node.' })
    }

    const reqId = `req_${randomBytes(8).toString('hex')}`
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        session.pendingHttp.delete(reqId)
        reject({ status: 504, error: 'Desktop bridge request timed out.' })
      }, httpTimeoutMs)
      timer.unref?.()

      session.pendingHttp.set(reqId, { resolve, reject, timer })
      const ok = session.ws.sendText(JSON.stringify({
        type: 'http-req',
        reqId,
        method: reqSpec.method,
        path: reqSpec.path,
        headers: reqSpec.headers,
        bodyBase64: reqSpec.bodyBuf.length > 0 ? reqSpec.bodyBuf.toString('base64') : '',
      }))
      if (!ok) {
        clearTimeout(timer)
        session.pendingHttp.delete(reqId)
        reject({ status: 503, error: 'Desktop bridge tunnel is not writable.' })
      }
    })
  }

  /**
   * Attach one authenticated client `/api/remote.mux` WebSocket to `nodeId`'s outbound tunnel.
   * @param {string} nodeId
   * @param {import('./ws-codec.mjs').WsConnection} clientWs
   * @returns {boolean}
   */
  const attachClientMux = (nodeId, clientWs) => {
    const session = nodes.get(nodeId)
    if (!session || session.ws.closed) {
      clientWs.close(1013, 'Desktop bridge node is offline')
      return false
    }
    if (session.clientSockets.size >= MAX_CLIENT_SOCKETS_PER_NODE) {
      clientWs.close(1013, 'Too many concurrent bridge mux streams')
      return false
    }

    const wsId = `ws_${randomBytes(8).toString('hex')}`
    session.clientSockets.set(wsId, clientWs)

    const opened = session.ws.sendText(JSON.stringify({
      type: 'ws-open',
      wsId,
      path: '/api/remote.mux',
    }))
    if (!opened) {
      session.clientSockets.delete(wsId)
      clientWs.close(1013, 'Desktop bridge tunnel unavailable')
      return false
    }

    clientWs.on('message', (data, isBinary) => {
      if (session.ws.closed) {
        clientWs.close(1012, 'Desktop bridge disconnected')
        return
      }
      session.ws.sendText(JSON.stringify({
        type: 'ws-data',
        wsId,
        binary: isBinary === true,
        data: isBinary === true
          ? (Buffer.isBuffer(data) ? data.toString('base64') : Buffer.from(data).toString('base64'))
          : String(data),
      }))
    })

    clientWs.on('close', (code, reason) => {
      if (session.clientSockets.delete(wsId) && !session.ws.closed) {
        session.ws.sendText(JSON.stringify({
          type: 'ws-close',
          wsId,
          code: typeof code === 'number' ? code : 1000,
          reason: typeof reason === 'string' ? reason : '',
        }))
      }
    })

    return true
  }

  /** Cleanly close every active tunnel and release all resources (called on Cordis disposal). */
  const disposeAll = () => {
    for (const session of [...nodes.values()]) {
      cleanupSession(session, 'Server shutting down')
      session.ws.close(1001, 'Server shutting down')
    }
    nodes.clear()
  }

  return {
    registerAgent,
    listNodes,
    hasNode,
    forwardHttp,
    attachClientMux,
    disposeAll,
  }
}

/**
 * Build Node HTTP & Upgrade handlers for `/api/bridge/*` backed by `registry`.
 * @param {ReturnType<typeof createBridgeRegistry>} registry
 */
export function createBridgeHttpHandlers(registry) {
  /** @param {import('node:http').IncomingMessage} req @param {import('node:http').ServerResponse} res */
  const handleNodes = (req, res) => {
    if (req.method !== 'GET') {
      res.writeHead(405, { Allow: 'GET', 'Cache-Control': 'no-store' })
      res.end()
      return
    }
    writeJson(res, 200, { ok: true, nodes: registry.listNodes() })
  }

  /** @param {import('node:http').IncomingMessage} req @param {import('node:http').ServerResponse} res */
  const handleProxy = async (req, res) => {
    const parsed = parseBridgeProxyTarget(req.url ?? '/')
    if (!parsed.ok) {
      writeJson(res, parsed.status, { ok: false, error: parsed.error })
      return
    }
    if (!registry.hasNode(parsed.nodeId)) {
      writeJson(res, 503, { ok: false, error: `Desktop bridge node "${parsed.nodeId}" is offline.` })
      return
    }
    const method = (req.method || 'GET').toUpperCase()
    const bodyResult = method === 'GET' || method === 'HEAD'
      ? { ok: true, body: Buffer.alloc(0) }
      : await readRawBody(req)
    if (!bodyResult.ok) {
      writeJson(res, bodyResult.status, { ok: false, error: bodyResult.error })
      return
    }

    try {
      const proxied = await registry.forwardHttp(parsed.nodeId, {
        method,
        path: parsed.innerPath,
        headers: sanitizeForwardedRequestHeaders(req.headers),
        bodyBuf: bodyResult.body,
      })
      const headers = {
        'cache-control': 'no-store',
        ...proxied.headers,
        'content-length': String(proxied.bodyBuf.length),
      }
      res.writeHead(proxied.status, headers)
      res.end(method === 'HEAD' ? undefined : proxied.bodyBuf)
    } catch (err) {
      const status = typeof err?.status === 'number' ? err.status : 502
      const message = typeof err?.error === 'string' ? err.error : 'Bridge proxy error.'
      writeJson(res, status, { ok: false, error: message })
    }
  }

  /**
   * @param {import('node:http').IncomingMessage} req
   * @param {import('node:stream').Duplex} socket
   * @param {Buffer} head
   */
  const handleAgentUpgrade = (req, socket, head) => {
    const target = new URL(req.url ?? '/', 'http://localhost')
    const nodeId = target.searchParams.get('nodeId')?.trim() ?? ''
    if (!NODE_ID_RE.test(nodeId)) {
      rejectUpgrade(socket, 400, 'Bad Request', 'invalid or missing nodeId query parameter')
      return
    }
    const ws = acceptWebSocketUpgrade(req, socket, head)
    if (!ws) return
    registry.registerAgent(ws, {
      nodeId,
      name: target.searchParams.get('name') ?? nodeId,
      platform: target.searchParams.get('platform') ?? 'desktop',
      workspace: target.searchParams.get('workspace'),
      expiresAt: target.searchParams.get('expiresAt'),
    })
  }

  /**
   * @param {import('node:http').IncomingMessage} req
   * @param {import('node:stream').Duplex} socket
   * @param {Buffer} head
   */
  const handleMuxUpgrade = (req, socket, head) => {
    const target = new URL(req.url ?? '/', 'http://localhost')
    const nodeId = target.searchParams.get('node')?.trim() ?? ''
    if (!NODE_ID_RE.test(nodeId)) {
      rejectUpgrade(socket, 400, 'Bad Request', 'invalid or missing node query parameter')
      return
    }
    if (!registry.hasNode(nodeId)) {
      rejectUpgrade(socket, 503, 'Service Unavailable', `desktop bridge node "${nodeId}" is offline`)
      return
    }
    const clientWs = acceptWebSocketUpgrade(req, socket, head)
    if (!clientWs) return
    registry.attachClientMux(nodeId, clientWs)
  }

  return {
    handleNodes,
    handleProxy,
    handleAgentUpgrade,
    handleMuxUpgrade,
  }
}

/**
 * Cordis plugin entrypoint mounting `/api/bridge/*` under `webServer`'s authentication fence.
 * @param {any} ctx
 */
export function apply(ctx) {
  const registry = createBridgeRegistry()
  const { handleNodes, handleProxy, handleAgentUpgrade, handleMuxUpgrade } =
    createBridgeHttpHandlers(registry)

  ctx.effect(() => () => {
    registry.disposeAll()
  }, 'desktop-bridge: dispose tunnels')

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/api/bridge/nodes',
    handler: handleNodes,
  }), 'desktop-bridge: /api/bridge/nodes')

  ctx.effect(() => ctx.webServer.register({
    kind: 'prefix',
    path: '/api/bridge/proxy',
    handler: handleProxy,
  }), 'desktop-bridge: /api/bridge/proxy/*')

  ctx.effect(() => ctx.webServer.registerUpgrade({
    path: '/api/bridge/agent',
    handler: handleAgentUpgrade,
  }), 'desktop-bridge: /api/bridge/agent')

  ctx.effect(() => ctx.webServer.registerUpgrade({
    path: '/api/bridge/mux',
    handler: handleMuxUpgrade,
  }), 'desktop-bridge: /api/bridge/mux')
}
