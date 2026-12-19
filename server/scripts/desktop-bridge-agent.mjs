#!/usr/bin/env node
/**
 * Outbound WSS Desktop Bridge daemon for macOS / Linux `DSH Desktop`.
 *
 * Keeps the local DSH API Server strictly bound to `127.0.0.1` and opens an explicit,
 * opt-in outbound WSS tunnel to the user's `dsh-server` (`/api/bridge/agent`) so mobile
 * clients can remotely control local Mac projects over 5G/Wi-Fi without a Mac public IP,
 * router port forwarding, or an iOS VPN slot.
 *
 * Security invariants:
 * - Tokens are read ONLY from environment variables (never CLI argv).
 * - Local forwarding target MUST be a loopback HTTP origin (`127.0.0.1` / `localhost` / `[::1]`).
 * - Cloud credentials are never sent to the local server; local credentials never leave loopback.
 * - Optional macOS `caffeinate -i -w <pid>` prevents idle sleep ONLY (never disables screen lock).
 */
import { spawn } from 'node:child_process'
import { chmodSync, mkdirSync, renameSync, writeFileSync } from 'node:fs'
import { hostname, platform as osPlatform } from 'node:os'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { connectWebSocketClient } from '../profile/plugins/desktop-bridge/ws-codec.mjs'

const DEFAULT_TTL_SECONDS = 4 * 60 * 60
const MIN_TTL_SECONDS = 60
const MAX_TTL_SECONDS = 24 * 60 * 60
const NODE_ID_RE = /^[A-Za-z0-9._-]{1,64}$/

/**
 * Derive a deterministic, safe bridge `nodeId` from an explicit value or the machine hostname.
 * @param {string | undefined} explicit
 * @param {string} [hostName]
 * @returns {string}
 */
export function deriveNodeId(explicit, hostName = hostname()) {
  const cleanExplicit = typeof explicit === 'string' ? explicit.trim() : ''
  if (NODE_ID_RE.test(cleanExplicit)) return cleanExplicit
  const raw = String(hostName || 'desktop')
    .toLowerCase()
    .replace(/\.local$/i, '')
    .replace(/[^a-z0-9._-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48)
  const prefix = osPlatform() === 'darwin' ? 'mac' : 'desktop'
  return raw ? `${prefix}-${raw}`.slice(0, 64) : `${prefix}-node`
}

/**
 * Validate that the local forwarding base URL targets strictly loopback HTTP (`127.0.0.1`/`localhost`).
 * @param {string} rawUrl
 * @returns {{ ok: true, origin: string, wsOrigin: string, hostHeader: string } | { ok: false, error: string }}
 */
export function validateLoopbackLocalUrl(rawUrl) {
  let parsed
  try {
    parsed = new URL(String(rawUrl || '').trim())
  } catch {
    return { ok: false, error: 'Invalid local agent URL.' }
  }
  if (parsed.protocol !== 'http:') {
    return { ok: false, error: 'Local agent URL must use http:// on loopback.' }
  }
  const h = parsed.hostname.toLowerCase()
  if (h !== '127.0.0.1' && h !== 'localhost' && h !== '::1' && h !== '[::1]') {
    return { ok: false, error: `Refusing non-loopback local bridge target: ${parsed.hostname}` }
  }
  const port = parsed.port || '80'
  const origin = `${parsed.protocol}//${parsed.hostname}:${port}`
  const wsOrigin = `ws://${parsed.hostname}:${port}`
  return { ok: true, origin, wsOrigin, hostHeader: `${parsed.hostname}:${port}` }
}

/**
 * Build the authenticated outbound WSS URL (`/api/bridge/agent?...`) from a relay server base URL.
 * @param {{
 *   relayUrl: string,
 *   nodeId: string,
 *   name: string,
 *   platform: string,
 *   workspace?: string | null,
 *   expiresAt?: string | null,
 * }} spec
 * @returns {{ ok: true, url: string, hostHeader: string } | { ok: false, error: string }}
 */
export function buildBridgeAgentUrl(spec) {
  let parsed
  try {
    parsed = new URL(String(spec?.relayUrl || '').trim())
  } catch {
    return { ok: false, error: 'Invalid relay server URL.' }
  }
  if (!['http:', 'https:', 'ws:', 'wss:'].includes(parsed.protocol)) {
    return { ok: false, error: `Unsupported relay scheme: ${parsed.protocol}` }
  }
  if (parsed.username || parsed.password) {
    return { ok: false, error: 'Relay URL must not embed credentials.' }
  }
  if (!NODE_ID_RE.test(String(spec?.nodeId || ''))) {
    return { ok: false, error: 'Invalid bridge nodeId.' }
  }
  const wsProto = parsed.protocol === 'https:' || parsed.protocol === 'wss:' ? 'wss:' : 'ws:'
  const basePath = parsed.pathname.replace(/\/+$/, '')
  const out = new URL(`${wsProto}//${parsed.host}${basePath}/api/bridge/agent`)
  out.searchParams.set('nodeId', spec.nodeId)
  out.searchParams.set('name', String(spec.name || spec.nodeId).slice(0, 80))
  out.searchParams.set('platform', String(spec.platform || osPlatform()).slice(0, 32))
  if (spec.workspace) out.searchParams.set('workspace', String(spec.workspace).slice(0, 256))
  if (spec.expiresAt) out.searchParams.set('expiresAt', String(spec.expiresAt).slice(0, 64))
  return { ok: true, url: out.toString(), hostHeader: parsed.host }
}

/**
 * Attach local loopback forwarding (HTTP JSON/Multipart/binary + `/api/remote.mux` WS) to an
 * active outbound bridge tunnel `WsConnection`. Exported for deterministic unit testing.
 * @param {{
 *   tunnelWs: import('../profile/plugins/desktop-bridge/ws-codec.mjs').WsConnection,
 *   localUrl: string,
 *   localToken: string,
 *   fetchImpl?: typeof fetch,
 *   wsConnectImpl?: typeof connectWebSocketClient,
 * }} opts
 */
export function attachTunnelForwarder(opts) {
  const localSpec = validateLoopbackLocalUrl(opts.localUrl)
  if (!localSpec.ok) {
    throw new Error(localSpec.error)
  }
  const fetchImpl = opts.fetchImpl ?? globalThis.fetch
  const wsConnectImpl = opts.wsConnectImpl ?? connectWebSocketClient
  const { tunnelWs, localToken } = opts

  /** @type {Map<string, { ws: import('../profile/plugins/desktop-bridge/ws-codec.mjs').WsConnection | null, queue: Array<{ binary: boolean, data: string }>, closed: boolean }>} */
  const localMuxes = new Map()

  const closeAllLocalMuxes = () => {
    for (const [wsId, entry] of localMuxes) {
      entry.closed = true
      localMuxes.delete(wsId)
      if (entry.ws && !entry.ws.closed) {
        entry.ws.close(1001, 'Bridge tunnel closed')
      }
    }
  }

  const handleHttpReq = async (msg) => {
    const reqId = typeof msg.reqId === 'string' ? msg.reqId : ''
    const method = typeof msg.method === 'string' ? msg.method.toUpperCase() : 'GET'
    const rawPath = typeof msg.path === 'string' && msg.path.startsWith('/') ? msg.path : '/'
    if (!reqId) return
    if (rawPath.includes('\0') || rawPath.split('?')[0].split('/').some((seg) => seg === '..')) {
      tunnelWs.sendText(JSON.stringify({
        type: 'http-err',
        reqId,
        status: 400,
        error: 'Rejected unsafe path on bridge agent.',
      }))
      return
    }

    const fwdHeaders = {}
    if (msg.headers && typeof msg.headers === 'object') {
      for (const [k, v] of Object.entries(msg.headers)) {
        const lower = k.toLowerCase()
        if (lower === 'host' || lower === 'authorization' || lower === 'cookie' || lower === 'content-length') {
          continue
        }
        if (typeof v === 'string') fwdHeaders[lower] = v
      }
    }
    fwdHeaders.authorization = `Bearer ${localToken}`

    const bodyBuf = typeof msg.bodyBase64 === 'string' && msg.bodyBase64.length > 0
      ? Buffer.from(msg.bodyBase64, 'base64')
      : undefined
    const init = {
      method,
      headers: fwdHeaders,
      ...(method !== 'GET' && method !== 'HEAD' && bodyBuf !== undefined ? { body: bodyBuf } : {}),
    }

    try {
      const resp = await fetchImpl(`${localSpec.origin}${rawPath}`, init)
      const arrayBuf = await resp.arrayBuffer()
      const resBuf = Buffer.from(arrayBuf)
      /** @type {Record<string, string>} */
      const resHeaders = {}
      resp.headers.forEach((value, key) => {
        resHeaders[key.toLowerCase()] = value
      })
      tunnelWs.sendText(JSON.stringify({
        type: 'http-res',
        reqId,
        status: resp.status,
        headers: resHeaders,
        bodyBase64: resBuf.length > 0 ? resBuf.toString('base64') : '',
      }))
    } catch (err) {
      tunnelWs.sendText(JSON.stringify({
        type: 'http-err',
        reqId,
        status: 502,
        error: `Local agent unreachable: ${err instanceof Error ? err.message : String(err)}`,
      }))
    }
  }

  const handleWsOpen = async (msg) => {
    const wsId = typeof msg.wsId === 'string' ? msg.wsId : ''
    if (!wsId || localMuxes.has(wsId)) return
    const targetPath = typeof msg.path === 'string' && msg.path.startsWith('/api/')
      ? msg.path
      : '/api/remote.mux'
    const entry = { ws: null, queue: [], closed: false }
    localMuxes.set(wsId, entry)

    try {
      const localWs = await wsConnectImpl(`${localSpec.wsOrigin}${targetPath}`, {
        headers: {
          Authorization: `Bearer ${localToken}`,
          Host: localSpec.hostHeader,
        },
        timeoutMs: 10_000,
      })
      if (entry.closed || tunnelWs.closed) {
        localWs.close(1000, 'Closed before ready')
        return
      }
      entry.ws = localWs
      localWs.on('message', (data, isBinary) => {
        if (tunnelWs.closed) return
        tunnelWs.sendText(JSON.stringify({
          type: 'ws-data',
          wsId,
          binary: isBinary === true,
          data: isBinary === true
            ? (Buffer.isBuffer(data) ? data.toString('base64') : Buffer.from(data).toString('base64'))
            : String(data),
        }))
      })
      localWs.on('close', (code, reason) => {
        if (localMuxes.delete(wsId) && !tunnelWs.closed) {
          tunnelWs.sendText(JSON.stringify({
            type: 'ws-close',
            wsId,
            code: typeof code === 'number' ? code : 1000,
            reason: typeof reason === 'string' ? reason : '',
          }))
        }
      })
      localWs.on('error', () => {
        if (localMuxes.delete(wsId) && !tunnelWs.closed) {
          tunnelWs.sendText(JSON.stringify({
            type: 'ws-close',
            wsId,
            code: 1011,
            reason: 'Local mux socket error',
          }))
        }
      })
      // Flush any frames queued while loopback WS handshake was in flight.
      for (const pending of entry.queue.splice(0)) {
        if (pending.binary) localWs.sendBinary(Buffer.from(pending.data, 'base64'))
        else localWs.sendText(pending.data)
      }
    } catch (err) {
      localMuxes.delete(wsId)
      if (!tunnelWs.closed) {
        tunnelWs.sendText(JSON.stringify({
          type: 'ws-close',
          wsId,
          code: 1011,
          reason: `Local mux connect failed: ${err instanceof Error ? err.message : String(err)}`.slice(0, 110),
        }))
      }
    }
  }

  tunnelWs.on('message', (raw, isBinary) => {
    if (isBinary || typeof raw !== 'string') return
    let msg
    try {
      msg = JSON.parse(raw)
    } catch {
      return
    }
    if (!msg || typeof msg !== 'object') return

    if (msg.type === 'http-req') {
      void handleHttpReq(msg)
    } else if (msg.type === 'ws-open') {
      void handleWsOpen(msg)
    } else if (msg.type === 'ws-data' && typeof msg.wsId === 'string') {
      const entry = localMuxes.get(msg.wsId)
      if (!entry || entry.closed) return
      const binary = msg.binary === true
      const data = typeof msg.data === 'string' ? msg.data : ''
      if (entry.ws) {
        if (binary) entry.ws.sendBinary(Buffer.from(data, 'base64'))
        else entry.ws.sendText(data)
      } else if (entry.queue.length < 128) {
        entry.queue.push({ binary, data })
      }
    } else if (msg.type === 'ws-close' && typeof msg.wsId === 'string') {
      const entry = localMuxes.get(msg.wsId)
      if (!entry) return
      entry.closed = true
      localMuxes.delete(msg.wsId)
      if (entry.ws && !entry.ws.closed) {
        entry.ws.close(typeof msg.code === 'number' ? msg.code : 1000, typeof msg.reason === 'string' ? msg.reason : '')
      }
    }
  })

  tunnelWs.once('close', closeAllLocalMuxes)
  tunnelWs.once('error', closeAllLocalMuxes)

  return {
    closeAllLocalMuxes,
    activeMuxCount: () => localMuxes.size,
  }
}

/**
 * Atomically write redacted bridge status JSON (`0600`, zero secrets).
 * @param {string | undefined} statusFile
 * @param {Record<string, unknown>} payload
 */
function writeStatusAtomic(statusFile, payload) {
  if (!statusFile) return
  try {
    mkdirSync(dirname(statusFile), { recursive: true, mode: 0o700 })
    const tmp = `${statusFile}.tmp.${process.pid}`
    writeFileSync(tmp, `${JSON.stringify(payload)}\n`, { encoding: 'utf8', mode: 0o600 })
    chmodSync(tmp, 0o600)
    renameSync(tmp, statusFile)
    chmodSync(statusFile, 0o600)
  } catch {
    // Non-fatal if status snapshot cannot be written.
  }
}

async function runDaemon() {
  const relayUrl = (process.env.DSH_BRIDGE_RELAY_URL || '').trim()
  const relayToken = (process.env.DSH_BRIDGE_RELAY_TOKEN || '').trim()
  const localUrl = (process.env.DSH_BRIDGE_LOCAL_URL || 'http://127.0.0.1:23081').trim()
  const localToken = (process.env.DSH_BRIDGE_LOCAL_TOKEN || '').trim()
  const statusFile = (process.env.DSH_BRIDGE_STATUS_FILE || '').trim() || undefined
  const workspace = (process.env.DSH_BRIDGE_WORKSPACE || '').trim() || null
  const enableCaffeinate = process.env.DSH_BRIDGE_CAFFEINATE === '1'
    || process.env.DSH_BRIDGE_CAFFEINATE === 'true'

  if (!relayUrl || !relayToken) {
    console.error('[desktop-bridge-agent] ERROR: DSH_BRIDGE_RELAY_URL and DSH_BRIDGE_RELAY_TOKEN are required.')
    process.exit(2)
  }
  if (!localToken) {
    console.error('[desktop-bridge-agent] ERROR: DSH_BRIDGE_LOCAL_TOKEN is required.')
    process.exit(2)
  }
  const localCheck = validateLoopbackLocalUrl(localUrl)
  if (!localCheck.ok) {
    console.error(`[desktop-bridge-agent] ERROR: ${localCheck.error}`)
    process.exit(2)
  }

  const ttlRaw = Number(process.env.DSH_BRIDGE_TTL_SECONDS || DEFAULT_TTL_SECONDS)
  const ttlSeconds = Number.isFinite(ttlRaw)
    ? Math.min(MAX_TTL_SECONDS, Math.max(MIN_TTL_SECONDS, Math.floor(ttlRaw)))
    : DEFAULT_TTL_SECONDS
  const expiresAtMs = Date.now() + ttlSeconds * 1000
  const expiresAt = new Date(expiresAtMs).toISOString()

  const nodeId = deriveNodeId(process.env.DSH_BRIDGE_NODE_ID)
  const nodeName = (process.env.DSH_BRIDGE_NODE_NAME || '').trim() || hostname().replace(/\.local$/i, '') || nodeId
  const platformName = osPlatform()

  const agentUrl = buildBridgeAgentUrl({
    relayUrl,
    nodeId,
    name: nodeName,
    platform: platformName,
    workspace,
    expiresAt,
  })
  if (!agentUrl.ok) {
    console.error(`[desktop-bridge-agent] ERROR: ${agentUrl.error}`)
    process.exit(2)
  }

  let caffeinateChild = null
  let caffeinateActive = false
  if (enableCaffeinate && platformName === 'darwin') {
    try {
      // `-i` prevents idle system sleep ONLY; display sleep and screen lock remain intact.
      // `-w <pid>` ties caffeinate lifetime strictly to this daemon process.
      caffeinateChild = spawn('/usr/bin/caffeinate', ['-i', '-w', String(process.pid)], {
        stdio: 'ignore',
      })
      caffeinateChild.unref()
      caffeinateActive = true
    } catch {
      caffeinateActive = false
    }
  }

  let stopping = false
  /** @type {import('../profile/plugins/desktop-bridge/ws-codec.mjs').WsConnection | null} */
  let activeTunnel = null

  const publishStatus = (connected, lastError = null) => {
    writeStatusAtomic(statusFile, {
      running: !stopping,
      connected,
      pid: process.pid,
      node_id: nodeId,
      node_name: nodeName,
      relay_url: relayUrl.replace(/\/+$/, ''),
      expires_at: expiresAt,
      caffeinate: caffeinateActive,
      last_error: lastError,
      updated_at: new Date().toISOString(),
    })
  }

  const shutdown = (reason) => {
    if (stopping) return
    stopping = true
    console.log(`[desktop-bridge-agent] stopping (${reason})...`)
    if (activeTunnel && !activeTunnel.closed) {
      activeTunnel.close(1000, reason)
    }
    if (caffeinateChild && !caffeinateChild.killed) {
      try {
        caffeinateChild.kill('SIGTERM')
      } catch {
        // Ignore already-exited caffeinate process.
      }
    }
    publishStatus(false, null)
    process.exit(0)
  }

  process.on('SIGTERM', () => shutdown('SIGTERM'))
  process.on('SIGINT', () => shutdown('SIGINT'))

  const expiryTimer = setTimeout(() => {
    shutdown('TTL expired')
  }, Math.max(1_000, expiresAtMs - Date.now()))
  expiryTimer.unref?.()

  let backoffMs = 1_000
  publishStatus(false, null)
  console.log(
    `[desktop-bridge-agent] starting outbound bridge node=${nodeId} ("${nodeName}") -> ${relayUrl} (expires ${expiresAt}, caffeinate=${caffeinateActive})`,
  )

  while (!stopping && Date.now() < expiresAtMs) {
    try {
      const ws = await connectWebSocketClient(agentUrl.url, {
        headers: {
          Authorization: `Bearer ${relayToken}`,
          Host: agentUrl.hostHeader,
        },
        timeoutMs: 15_000,
      })
      activeTunnel = ws
      backoffMs = 1_000
      attachTunnelForwarder({
        tunnelWs: ws,
        localUrl,
        localToken,
      })
      publishStatus(true, null)
      console.log(`[desktop-bridge-agent] connected to ${relayUrl} as ${nodeId}`)

      await new Promise((done) => {
        ws.once('close', (code, reason) => {
          console.log(`[desktop-bridge-agent] tunnel closed (code=${code}, reason=${reason || 'none'})`)
          done()
        })
      })
      activeTunnel = null
      if (!stopping) {
        publishStatus(false, 'Tunnel disconnected; reconnecting...')
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      console.error(`[desktop-bridge-agent] connect failed: ${msg}`)
      publishStatus(false, msg.slice(0, 200))
    }

    if (stopping || Date.now() >= expiresAtMs) break
    await new Promise((r) => setTimeout(r, backoffMs))
    backoffMs = Math.min(20_000, backoffMs * 2)
  }

  shutdown('TTL reached')
}

const isEntrypoint = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isEntrypoint) {
  void runDaemon()
}
