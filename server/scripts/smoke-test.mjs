#!/usr/bin/env node
/**
 * Zero-dependency end-to-end verification suite for the clientless DSH API Server.
 *
 * Modes:
 *   default:              Protocol, auth, trust-fence, controller RPCs, WS /api/remote.mux ($events)
 *   --live:               Also runs workspace/session creation, skill discovery, real LLM prompt + tool check
 *   --verify-session ID:  Verifies a previously created session survived a container restart
 *
 * Environment:
 *   DSH_URL        Base URL (default: http://127.0.0.1:23080)
 *   DSH_API_TOKEN  Required Bearer token
 */
import assert from 'node:assert/strict'
import { createHash, randomBytes, randomUUID } from 'node:crypto'
import http from 'node:http'
import https from 'node:https'

const BASE_URL = (process.env.DSH_URL ?? 'http://127.0.0.1:23080').replace(/\/+$/, '')
const TOKEN = process.env.DSH_API_TOKEN ?? ''
const ARGS = process.argv.slice(2)
const LIVE_MODE = ARGS.includes('--live')
const VERIFY_IDX = ARGS.indexOf('--verify-session')
const VERIFY_SESSION_ID = VERIFY_IDX !== -1 ? ARGS[VERIFY_IDX + 1] : undefined
const WORKSPACE_PATH = process.env.DSH_SMOKE_WORKSPACE ?? '/workspaces/smoke-demo'

if (!TOKEN) {
  console.error('[smoke-test] ERROR: DSH_API_TOKEN environment variable is required')
  process.exit(1)
}

function logStep(label) {
  console.log(`[smoke-test] PASS: ${label}`)
}

/**
 * Low-level HTTP request helper supporting explicit Host header override.
 */
function rawRequest(urlStr, options = {}) {
  const url = new URL(urlStr)
  const transport = url.protocol === 'https:' ? https : http
  const bodyBuf = options.body !== undefined ? Buffer.from(options.body, 'utf8') : undefined
  const headers = { ...(options.headers ?? {}) }
  if (bodyBuf !== undefined && headers['content-length'] === undefined) {
    headers['content-length'] = String(bodyBuf.length)
  }
  return new Promise((resolve, reject) => {
    const req = transport.request(
      {
        hostname: url.hostname,
        port: url.port || (url.protocol === 'https:' ? 443 : 80),
        path: `${url.pathname}${url.search}`,
        method: options.method ?? 'GET',
        headers,
      },
      (res) => {
        const chunks = []
        res.on('data', chunk => chunks.push(chunk))
        res.on('end', () => {
          resolve({
            status: res.statusCode ?? 0,
            headers: res.headers,
            text: Buffer.concat(chunks).toString('utf8'),
          })
        })
      },
    )
    req.on('error', reject)
    req.setTimeout(options.timeoutMs ?? 60_000, () => {
      req.destroy(new Error(`HTTP timeout after ${String(options.timeoutMs ?? 60_000)}ms`))
    })
    if (bodyBuf !== undefined) req.write(bodyBuf)
    req.end()
  })
}

/**
 * Call one unary Typert Remote endpoint over POST /api/<endpoint>.
 */
async function rpcCall(endpoint, args = {}, { token = TOKEN, hostHeader, timeoutMs = 60_000 } = {}) {
  const rpcId = `smoke-${randomUUID()}`
  const body = JSON.stringify({
    type: 'client-request',
    rpcId,
    method: endpoint,
    payload: { args },
  })
  const headers = {
    'content-type': 'application/json',
  }
  if (token) headers.authorization = `Bearer ${token}`
  if (hostHeader !== undefined) headers.host = hostHeader
  const response = await rawRequest(`${BASE_URL}/api/${endpoint}`, {
    method: 'POST',
    headers,
    body,
    timeoutMs,
  })
  let json
  try {
    json = JSON.parse(response.text)
  } catch {
    json = undefined
  }
  return { status: response.status, text: response.text, json, rpcId }
}

/**
 * Assert a unary RPC call returned HTTP 200 and `{ ok: true, value }`.
 */
async function rpcOk(endpoint, args = {}, opts = {}) {
  const res = await rpcCall(endpoint, args, opts)
  assert.equal(res.status, 200, `${endpoint} HTTP status ${res.status}: ${res.text}`)
  assert.equal(res.json?.type, 'server-response', `${endpoint} unexpected envelope: ${res.text}`)
  assert.equal(res.json?.rpcId, res.rpcId, `${endpoint} rpcId mismatch`)
  assert.equal(res.json?.result?.ok, true, `${endpoint} RPC failed: ${res.text}`)
  return res.json.result.value
}

/**
 * Encode one masked RFC 6455 client frame.
 */
function encodeClientFrame(opcode, payloadBuf) {
  const mask = randomBytes(4)
  const len = payloadBuf.length
  let header
  if (len < 126) {
    header = Buffer.alloc(6)
    header[0] = 0x80 | opcode
    header[1] = 0x80 | len
    mask.copy(header, 2)
  } else if (len < 65536) {
    header = Buffer.alloc(8)
    header[0] = 0x80 | opcode
    header[1] = 0x80 | 126
    header.writeUInt16BE(len, 2)
    mask.copy(header, 4)
  } else {
    header = Buffer.alloc(14)
    header[0] = 0x80 | opcode
    header[1] = 0x80 | 127
    header.writeBigUInt64BE(BigInt(len), 2)
    mask.copy(header, 10)
  }
  const masked = Buffer.alloc(len)
  for (let i = 0; i < len; i += 1) {
    masked[i] = payloadBuf[i] ^ mask[i & 3]
  }
  return Buffer.concat([header, masked])
}

/**
 * Minimal RFC 6455 WebSocket upgrade client supporting custom Authorization headers.
 */
function connectMuxWs({ token } = {}) {
  const url = new URL(`${BASE_URL}/api/remote.mux`)
  const transport = url.protocol === 'https:' ? https : http
  const wsKey = randomBytes(16).toString('base64')
  const expectedAccept = createHash('sha1')
    .update(`${wsKey}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest('base64')

  const headers = {
    connection: 'Upgrade',
    upgrade: 'websocket',
    'sec-websocket-version': '13',
    'sec-websocket-key': wsKey,
  }
  if (token !== undefined) headers.authorization = `Bearer ${token}`

  return new Promise((resolve, reject) => {
    const req = transport.request({
      hostname: url.hostname,
      port: url.port || (url.protocol === 'https:' ? 443 : 80),
      path: `${url.pathname}${url.search}`,
      method: 'GET',
      headers,
    })

    req.on('response', (res) => {
      const chunks = []
      res.on('data', chunk => chunks.push(chunk))
      res.on('end', () => {
        resolve({
          upgraded: false,
          status: res.statusCode ?? 0,
          text: Buffer.concat(chunks).toString('utf8'),
        })
      })
    })

    req.on('upgrade', (res, socket, head) => {
      if (res.headers['sec-websocket-accept'] !== expectedAccept) {
        socket.destroy()
        reject(new Error('Invalid Sec-WebSocket-Accept header'))
        return
      }
      let buffer = head.length > 0 ? Buffer.from(head) : Buffer.alloc(0)
      const listeners = []
      const queuedMessages = []

      const drainFrames = () => {
        while (buffer.length >= 2) {
          const opcode = buffer[0] & 0x0f
          const masked = (buffer[1] & 0x80) !== 0
          let payloadLen = buffer[1] & 0x7f
          let offset = 2
          if (payloadLen === 126) {
            if (buffer.length < 4) return
            payloadLen = buffer.readUInt16BE(2)
            offset = 4
          } else if (payloadLen === 127) {
            if (buffer.length < 10) return
            payloadLen = Number(buffer.readBigUInt64BE(2))
            offset = 10
          }
          const maskLen = masked ? 4 : 0
          if (buffer.length < offset + maskLen + payloadLen) return
          const payload = buffer.subarray(offset + maskLen, offset + maskLen + payloadLen)
          buffer = buffer.subarray(offset + maskLen + payloadLen)

          if (opcode === 0x9) {
            // Reply to Ping with Pong
            socket.write(encodeClientFrame(0x0a, payload))
          } else if (opcode === 0x8) {
            socket.end(encodeClientFrame(0x08, Buffer.alloc(0)))
          } else if (opcode === 0x1) {
            const text = payload.toString('utf8')
            const waiter = listeners.shift()
            if (waiter !== undefined) waiter(text)
            else queuedMessages.push(text)
          }
        }
      }

      socket.on('data', (chunk) => {
        buffer = Buffer.concat([buffer, chunk])
        drainFrames()
      })
      drainFrames()

      resolve({
        upgraded: true,
        status: 101,
        sendJson(obj) {
          socket.write(encodeClientFrame(0x1, Buffer.from(JSON.stringify(obj), 'utf8')))
        },
        nextJson(timeoutMs = 10_000) {
          if (queuedMessages.length > 0) {
            return Promise.resolve(JSON.parse(queuedMessages.shift()))
          }
          return new Promise((resMsg, rejMsg) => {
            const timer = setTimeout(() => {
              const idx = listeners.indexOf(onMsg)
              if (idx !== -1) listeners.splice(idx, 1)
              rejMsg(new Error(`WS message timeout after ${String(timeoutMs)}ms`))
            }, timeoutMs)
            const onMsg = (text) => {
              clearTimeout(timer)
              resMsg(JSON.parse(text))
            }
            listeners.push(onMsg)
          })
        },
        close() {
          socket.end(encodeClientFrame(0x08, Buffer.alloc(0)))
          socket.destroy()
        },
      })
    })

    req.on('error', reject)
    req.setTimeout(10_000, () => {
      req.destroy(new Error('WS handshake timeout'))
    })
    req.end()
  })
}

async function runProtocolChecks() {
  // 1. /healthz anonymous readiness
  const health = await rawRequest(`${BASE_URL}/healthz`)
  assert.equal(health.status, 200, `/healthz failed: ${health.status} ${health.text}`)
  const healthJson = JSON.parse(health.text)
  assert.equal(healthJson.ok, true)
  assert.equal(healthJson.ready, true)
  assert.equal(healthJson.mode, 'api-server')
  logStep('GET /healthz returns 200 ready=true')

  // 2. Unauthenticated HTTP rejected with 401
  const noAuth = await rpcCall('session/list', { _request: {} }, { token: null })
  assert.equal(noAuth.status, 401, `expected 401 without token, got ${noAuth.status}`)
  logStep('POST /api/session/list without Authorization returns 401')

  // 3. Invalid Bearer rejected with 401
  const badAuth = await rpcCall('session/list', { _request: {} }, { token: 'invalid-token-00000000000000000000000000' })
  assert.equal(badAuth.status, 401, `expected 401 with bad token, got ${badAuth.status}`)
  logStep('POST /api/session/list with wrong Bearer returns 401')

  // 4. Untrusted Host rejected with 403
  const badHost = await rpcCall('session/list', { _request: {} }, { hostHeader: 'evil.example' })
  assert.equal(badHost.status, 403, `expected 403 for untrusted Host, got ${badHost.status}`)
  logStep('POST /api/session/list with untrusted Host returns 403')

  // 5. Core unary controllers with valid Bearer
  const sessions = await rpcOk('session/list', { _request: {} })
  assert.ok(Array.isArray(sessions.items), 'session/list must return items[]')
  logStep(`session/list ok (${String(sessions.items.length)} sessions)`)

  const dirList = await rpcOk('directoryPicker/list', { path: '/workspaces' })
  assert.equal(dirList.path, '/workspaces')
  logStep(`directoryPicker/list ok (path=${dirList.path}, entries=${String(dirList.entries.length)})`)

  const inventory = await rpcOk('pluginInventory/list', {})
  assert.ok(Array.isArray(inventory.entries), 'pluginInventory/list must return entries[]')
  const names = inventory.entries.map(entry => `${entry.entryId}:${entry.moduleName}`)
  const uiLeaks = names.filter(item => item.includes('client-ui-') || item.includes('@deepseek-ai/dsh-web-app"') || item.includes('frontend-static'))
  assert.equal(uiLeaks.length, 0, `unexpected browser UI plugins loaded: ${uiLeaks.join(', ')}`)
  const brokenEntries = inventory.entries.filter(entry => entry.enabled && entry.fiberPhase !== 'active')
  assert.equal(
    brokenEntries.length,
    0,
    `expected all enabled Host plugins active, got inactive: ${JSON.stringify(brokenEntries.map(e => ({ id: e.entryId, phase: e.fiberPhase, diagnostic: e.diagnostic })))}`,
  )
  assert.ok(
    inventory.entries.some(entry => entry.entryId === 'static-token-auth' || entry.entryId.endsWith(':static-token-auth')),
    'static-token-auth must be loaded',
  )
  assert.ok(
    inventory.entries.some(entry => entry.entryId === 'api-server-runtime' || entry.entryId.endsWith(':api-server-runtime')),
    'api-server-runtime must be loaded',
  )
  logStep(`pluginInventory/list ok (${String(inventory.entries.length)} Host entries, all enabled active, 0 browser UI plugins)`)

  const bundles = await rpcOk('pluginManager/listBundles', {})
  assert.ok(Array.isArray(bundles), 'pluginManager/listBundles must return array')
  logStep(`pluginManager/listBundles ok (${String(bundles.length)} bundles)`)

  const settings = await rpcOk('settings/describe', {})
  assert.ok(Array.isArray(settings.namespaces), 'settings/describe must return namespaces[]')
  logStep(`settings/describe ok (${String(settings.namespaces.length)} namespaces)`)

  const catalog = await rpcOk('models/catalog', {})
  assert.ok(Array.isArray(catalog.groups), 'models/catalog must return groups[]')
  assert.ok(Array.isArray(catalog.routableProviders), 'models/catalog must return routableProviders[]')
  logStep(`models/catalog ok (${String(catalog.groups.length)} groups, routable=${JSON.stringify(catalog.routableProviders)}, default=${catalog.default?.provider ?? 'none'}/${catalog.default?.model ?? 'none'})`)

  // 6. WebSocket /api/remote.mux unauthenticated rejected with 401
  const wsUnauth = await connectMuxWs({ token: undefined })
  assert.equal(wsUnauth.upgraded, false, 'WS without token must not upgrade')
  assert.equal(wsUnauth.status, 401, `expected WS 401 without token, got ${wsUnauth.status}`)
  logStep('WS /api/remote.mux without Authorization returns 401')

  // 7. WebSocket /api/remote.mux authenticated + open $events stream
  const ws = await connectMuxWs({ token: TOKEN })
  assert.equal(ws.upgraded, true, `WS upgrade failed: ${ws.status} ${ws.text ?? ''}`)
  try {
    ws.sendJson({
      type: 'open',
      streamId: 'events-1',
      endpoint: '$events',
      payload: { args: {} },
    })
    const readyFrame = await ws.nextJson(10_000)
    assert.equal(readyFrame.type, 'item', `unexpected WS frame: ${JSON.stringify(readyFrame)}`)
    assert.equal(readyFrame.streamId, 'events-1')
    assert.equal(readyFrame.value?.type, 'ready')
    assert.ok(typeof readyFrame.value?.clientId === 'string' && readyFrame.value.clientId.length > 0)
    logStep(`WS /api/remote.mux $events ready (clientId=${readyFrame.value.clientId})`)

    // Also test opening workspace/follow stream over the same mux socket
    ws.sendJson({
      type: 'open',
      streamId: 'ws-1',
      endpoint: 'workspace/follow',
      payload: { args: {} },
    })
    const wsBaseline = await ws.nextJson(10_000)
    assert.equal(wsBaseline.type, 'item', `unexpected workspace/follow frame: ${JSON.stringify(wsBaseline)}`)
    assert.equal(wsBaseline.streamId, 'ws-1')
    assert.equal(wsBaseline.value?.type, 'baseline')
    assert.ok(Array.isArray(wsBaseline.value?.value?.items), `expected workspace/follow baseline.value.items[], got ${JSON.stringify(wsBaseline.value)}`)
    logStep(`WS /api/remote.mux workspace/follow baseline (${String(wsBaseline.value.value.items.length)} workspaces)`)

    ws.sendJson({ type: 'cancel', streamId: 'ws-1' })
    ws.sendJson({ type: 'cancel', streamId: 'events-1' })
  } finally {
    ws.close()
  }
}

async function runLiveChecks() {
  // 1. Register workspace pointing at /workspaces/smoke-demo
  const wsCreated = await rpcOk('workspace/create', {
    request: { path: WORKSPACE_PATH },
  })
  const workspaceId = wsCreated.workspace.workspaceId
  logStep(`workspace/create ok (id=${workspaceId}, path=${wsCreated.workspace.path})`)

  // 2. Create session in that workspace using default standard preset
  const created = await rpcOk('session/create', {
    request: { workspaceId },
  })
  const sessionId = created.sessionId
  logStep(`session/create ok (sessionId=${sessionId}, preset=${created.agentPreset ?? 'default'})`)

  // 3. Verify skill discovery scans workspace .dsh/skills/
  const skillsRes = await rpcOk('skills/list', {
    request: { sessionId },
  })
  const skillNames = skillsRes.skills.map(skill => skill.name)
  assert.ok(
    skillNames.includes('smoke-check'),
    `expected workspace skill "smoke-check" in skills/list, got: ${JSON.stringify(skillNames)}`,
  )
  logStep(`skills/list discovered workspace skill "smoke-check" (total=${String(skillNames.length)})`)

  // 4. Send a real prompt exercising a read-only tool call against DeepSeek official API
  const marker = `SMOKE_${randomBytes(4).toString('hex').toUpperCase()}`
  const promptRes = await rpcOk('session/prompt', {
    request: {
      requestId: `req-${randomUUID()}`,
      sessionId,
      mode: 'queue',
      content: [
        {
          type: 'text',
          text: `Use the read tool to read "smoke-target.txt" in the current workspace, then reply in one short line containing the exact file content and the token ${marker}. Do not run any shell commands.`,
        },
      ],
    },
  })
  assert.equal(promptRes.accepted, true)
  logStep('session/prompt accepted')

  // 5. Wait for turn completion (up to 90s)
  let waited
  for (let attempt = 0; attempt < 3; attempt += 1) {
    waited = await rpcOk('session/wait', {
      request: { sessionId, timeoutMs: 30_000 },
    }, { timeoutMs: 40_000 })
    if (waited.reason !== 'timeout') break
  }
  assert.equal(
    waited?.reason,
    'idle',
    `expected session/wait reason=idle, got: ${JSON.stringify(waited)}`,
  )
  const serializedOutput = JSON.stringify(waited.output.records)
  assert.ok(
    serializedOutput.includes('DSH_SMOKE_PAYLOAD_42') && serializedOutput.includes(marker),
    `assistant reply missing expected file content or marker (${marker}): ${serializedOutput.slice(0, 600)}`,
  )
  logStep(`session/wait idle with tool-grounded reply containing DSH_SMOKE_PAYLOAD_42 and ${marker}`)

  // 6. Verify session/events persisted the turn
  const page = await rpcOk('session/events', {
    request: {
      address: { kind: 'session', sessionId },
      maxMessages: 50,
    },
  })
  assert.ok(page.records.length >= 2, `expected >= 2 session records, got ${String(page.records.length)}`)
  logStep(`session/events persisted (${String(page.records.length)} records, cursor=${String(page.cursor)})`)

  // Emit machine-readable line for smoke-test.sh post-restart check
  console.log(`SMOKE_SESSION_ID=${sessionId}`)
  console.log(`SMOKE_MARKER=${marker}`)
}

async function runPostRestartVerify(sessionId) {
  const expectedMarker = process.env.DSH_SMOKE_MARKER ?? ''
  const sessions = await rpcOk('session/list', { _request: {} })
  const found = sessions.items.find(item => item.sessionId === sessionId)
  assert.ok(found !== undefined, `session ${sessionId} missing from session/list after restart`)
  logStep(`post-restart session/list retained session ${sessionId}`)

  const page = await rpcOk('session/events', {
    request: {
      address: { kind: 'session', sessionId },
      maxMessages: 50,
    },
  })
  assert.ok(page.records.length >= 2, 'post-restart session/events unexpectedly empty')
  if (expectedMarker) {
    const serialized = JSON.stringify(page.records)
    assert.ok(
      serialized.includes(expectedMarker),
      `post-restart session/events missing marker ${expectedMarker}`,
    )
  }
  logStep(`post-restart session/events retained durable history (${String(page.records.length)} records)`)
}

try {
  if (VERIFY_SESSION_ID !== undefined) {
    await runPostRestartVerify(VERIFY_SESSION_ID)
  } else {
    await runProtocolChecks()
    if (LIVE_MODE) {
      await runLiveChecks()
    }
  }
  console.log('[smoke-test] ALL CHECKS PASSED')
} catch (error) {
  console.error('[smoke-test] FAILED:', error)
  process.exit(1)
}
