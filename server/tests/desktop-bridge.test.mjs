import assert from 'node:assert/strict'
import { randomBytes } from 'node:crypto'
import { Duplex, Readable } from 'node:stream'
import test from 'node:test'

import {
  createBridgeHttpHandlers,
  createBridgeRegistry,
  parseBridgeProxyTarget,
  sanitizeForwardedRequestHeaders,
  sanitizeForwardedResponseHeaders,
} from '../profile/plugins/desktop-bridge/index.mjs'
import {
  WS_OPCODE_BINARY,
  WS_OPCODE_CONT,
  WS_OPCODE_PING,
  WS_OPCODE_TEXT,
  WsConnection,
  WsFrameParser,
  computeAcceptKey,
  encodeWsFrame,
} from '../profile/plugins/desktop-bridge/ws-codec.mjs'

/**
 * Create a pair of directly linked in-memory `Duplex` sockets (zero TCP ports, CI-sandbox safe).
 */
function createSocketPair() {
  let aClosed = false
  let bClosed = false
  const sockA = new Duplex({
    read() {},
    write(chunk, _enc, cb) {
      const copy = Buffer.from(chunk)
      setImmediate(() => {
        if (!bClosed) sockB.push(copy)
      })
      cb()
    },
    final(cb) {
      aClosed = true
      setImmediate(() => {
        if (!bClosed) sockB.push(null)
      })
      cb()
    },
    destroy(err, cb) {
      aClosed = true
      setImmediate(() => {
        if (!bClosed) sockB.push(null)
      })
      cb(err)
    },
  })
  const sockB = new Duplex({
    read() {},
    write(chunk, _enc, cb) {
      const copy = Buffer.from(chunk)
      setImmediate(() => {
        if (!aClosed) sockA.push(copy)
      })
      cb()
    },
    final(cb) {
      bClosed = true
      setImmediate(() => {
        if (!aClosed) sockA.push(null)
      })
      cb()
    },
    destroy(err, cb) {
      bClosed = true
      setImmediate(() => {
        if (!aClosed) sockA.push(null)
      })
      cb(err)
    },
  })
  return [sockA, sockB]
}

/**
 * Strip the initial `HTTP/1.1 101 Switching Protocols\r\n...\r\n\r\n` header from a client-side
 * in-memory upgrade socket and wrap the remainder in a client `WsConnection`.
 */
function acceptClientSideHandshake(clientSock, expectedKey) {
  return new Promise((resolve, reject) => {
    let acc = Buffer.alloc(0)
    const onData = (chunk) => {
      acc = Buffer.concat([acc, Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)])
      const idx = acc.indexOf('\r\n\r\n')
      if (idx === -1) return
      clientSock.off('data', onData)
      const headerText = acc.subarray(0, idx).toString('utf8')
      const rest = acc.subarray(idx + 4)
      if (!headerText.startsWith('HTTP/1.1 101 ')) {
        reject(new Error(`Unexpected handshake response: ${headerText}`))
        return
      }
      const expectedAccept = computeAcceptKey(expectedKey)
      if (!headerText.includes(`Sec-WebSocket-Accept: ${expectedAccept}`)) {
        reject(new Error('Missing or mismatched Sec-WebSocket-Accept'))
        return
      }
      resolve(new WsConnection(clientSock, { maskOutbound: true, head: rest }))
    }
    clientSock.on('data', onData)
  })
}

async function invokeHttp(handler, method, url, { headers = {}, body = Buffer.alloc(0) } = {}) {
  const req = Readable.from(body.length > 0 ? [body] : [])
  req.method = method
  req.url = url
  req.headers = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), v]))

  let status = 200
  let resHeaders = {}
  const chunks = []
  const res = {
    writeHead(code, hdrs = {}) {
      status = code
      resHeaders = hdrs
    },
    end(chunk) {
      if (chunk !== undefined) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk))
    },
  }
  await handler(req, res)
  return { status, headers: resHeaders, body: Buffer.concat(chunks) }
}

test('RFC 6455 WsFrameParser handles masked, unmasked, 16-bit, fragmented, interleaved ping, and oversized frames', () => {
  const parser = new WsFrameParser({ maxPayloadBytes: 256 })

  // Masked small text frame split across 1-byte chunks
  const masked = encodeWsFrame(WS_OPCODE_TEXT, Buffer.from('hello-bridge', 'utf8'), true)
  const collected = []
  for (let i = 0; i < masked.length; i += 1) {
    const res = parser.push(masked.subarray(i, i + 1))
    assert.equal(res.ok, true)
    collected.push(...res.frames)
  }
  assert.equal(collected.length, 1)
  assert.equal(collected[0].opcode, WS_OPCODE_TEXT)
  assert.equal(collected[0].payload.toString('utf8'), 'hello-bridge')

  // 16-bit extended payload (200 bytes)
  const payload200 = randomBytes(200)
  const binFrame = encodeWsFrame(WS_OPCODE_BINARY, payload200, false)
  const binRes = parser.push(binFrame)
  assert.equal(binRes.ok, true)
  assert.equal(binRes.frames.length, 1)
  assert.deepEqual(binRes.frames[0].payload, payload200)

  // Fragmented text frame with an interleaved Ping control frame
  const frag1 = Buffer.from([0x01, 0x03, 0x61, 0x62, 0x63]) // fin=0, TEXT, "abc"
  const ping = encodeWsFrame(WS_OPCODE_PING, Buffer.from('p'), false)
  const frag2 = Buffer.from([0x80 | WS_OPCODE_CONT, 0x03, 0x64, 0x65, 0x66]) // fin=1, CONT, "def"
  const fragRes = parser.push(Buffer.concat([frag1, ping, frag2]))
  assert.equal(fragRes.ok, true)
  assert.equal(fragRes.frames.length, 2)
  assert.equal(fragRes.frames[0].opcode, WS_OPCODE_PING)
  assert.equal(fragRes.frames[1].opcode, WS_OPCODE_TEXT)
  assert.equal(fragRes.frames[1].payload.toString('utf8'), 'abcdef')

  // Oversized frame (> 256 bytes) is rejected with 1009
  const huge = encodeWsFrame(WS_OPCODE_BINARY, Buffer.alloc(300), false)
  const hugeRes = parser.push(huge)
  assert.equal(hugeRes.ok, false)
  assert.equal(hugeRes.code, 1009)
})

test('parseBridgeProxyTarget and header sanitizers strip credentials and block traversal', () => {
  const ok = parseBridgeProxyTarget('/api/bridge/proxy/mac-pro/api/git/status?path=src')
  assert.equal(ok.ok, true)
  assert.equal(ok.nodeId, 'mac-pro')
  assert.equal(ok.innerPath, '/api/git/status?path=src')

  assert.equal(parseBridgeProxyTarget('/api/bridge/proxy/bad%20id/healthz').status, 400)
  assert.equal(parseBridgeProxyTarget('/api/bridge/proxy/mac-pro/api/../etc/passwd').status, 400)

  const reqHdrs = sanitizeForwardedRequestHeaders({
    Host: 'dsh.example.dev',
    Authorization: 'Bearer cloud-secret-token',
    Cookie: 'dsh_session=secret',
    'Content-Type': 'application/json',
    'X-Custom': 'yes',
  })
  assert.equal(reqHdrs.authorization, undefined)
  assert.equal(reqHdrs.cookie, undefined)
  assert.equal(reqHdrs.host, undefined)
  assert.equal(reqHdrs['content-type'], 'application/json')
  assert.equal(reqHdrs['x-custom'], 'yes')

  const resHdrs = sanitizeForwardedResponseHeaders({
    'Content-Type': 'multipart/mixed; boundary=b1',
    'Content-Disposition': 'attachment; filename="sess.zip"',
    'Set-Cookie': 'evil=1',
  })
  assert.equal(resHdrs['content-type'], 'multipart/mixed; boundary=b1')
  assert.equal(resHdrs['content-disposition'], 'attachment; filename="sess.zip"')
  assert.equal(resHdrs['set-cookie'], undefined)
})

test('desktop-bridge relays HTTP JSON, binary multipart, and /api/bridge/mux frames, and cleans up on disconnect', async () => {
  const registry = createBridgeRegistry({ heartbeatMs: 0, httpTimeoutMs: 5_000 })
  const handlers = createBridgeHttpHandlers(registry)

  // Offline node -> 503
  const offlineRes = await invokeHttp(handlers.handleProxy, 'GET', '/api/bridge/proxy/mac-1/healthz')
  assert.equal(offlineRes.status, 503)

  // Connect simulated Mac desktop bridge agent over in-memory socket pair
  const [serverAgentSock, clientAgentSock] = createSocketPair()
  const agentKey = randomBytes(16).toString('base64')
  const agentWsReady = acceptClientSideHandshake(clientAgentSock, agentKey)
  handlers.handleAgentUpgrade(
    {
      url: '/api/bridge/agent?nodeId=mac-1&name=Work%20Mac&platform=darwin&workspace=%2FUsers%2Fdev%2Fapp',
      headers: { upgrade: 'websocket', 'sec-websocket-key': agentKey },
    },
    serverAgentSock,
    Buffer.alloc(0),
  )
  const agentWs = await agentWsReady

  // Agent receives welcome frame and responds to proxied HTTP + WS mux messages
  const seenHttpHeaders = []
  const seenMuxOpens = []
  agentWs.on('message', (raw) => {
    const msg = JSON.parse(String(raw))
    if (msg.type === 'http-req') {
      seenHttpHeaders.push(msg.headers)
      if (msg.path === '/api/session/list') {
        agentWs.sendText(JSON.stringify({
          type: 'http-res',
          reqId: msg.reqId,
          status: 200,
          headers: { 'content-type': 'application/json' },
          bodyBase64: Buffer.from(JSON.stringify({ ok: true, items: ['s1'] })).toString('base64'),
        }))
      } else if (msg.path.startsWith('/api/session/uploadFileBinary')) {
        // Echo raw binary upload inside a multipart/mixed binary response
        const uploaded = Buffer.from(msg.bodyBase64, 'base64')
        const multipart = Buffer.concat([
          Buffer.from('--b1\r\nContent-Type: application/octet-stream\r\n\r\n'),
          uploaded,
          Buffer.from('\r\n--b1--\r\n'),
        ])
        agentWs.sendText(JSON.stringify({
          type: 'http-res',
          reqId: msg.reqId,
          status: 200,
          headers: { 'content-type': 'multipart/mixed; boundary=b1' },
          bodyBase64: multipart.toString('base64'),
        }))
      }
    } else if (msg.type === 'ws-open') {
      seenMuxOpens.push(msg)
      agentWs.sendText(JSON.stringify({
        type: 'ws-data',
        wsId: msg.wsId,
        binary: false,
        data: JSON.stringify({ t: 'ready', node: 'mac-1' }),
      }))
    } else if (msg.type === 'ws-data') {
      // Echo client mux message back with prefix
      agentWs.sendText(JSON.stringify({
        type: 'ws-data',
        wsId: msg.wsId,
        binary: msg.binary,
        data: msg.binary ? msg.data : `echo:${msg.data}`,
      }))
    }
  })

  // 1) GET /api/bridge/nodes returns redacted online node metadata
  const nodesRes = await invokeHttp(handlers.handleNodes, 'GET', '/api/bridge/nodes')
  assert.equal(nodesRes.status, 200)
  const nodesJson = JSON.parse(nodesRes.body.toString('utf8'))
  assert.equal(nodesJson.nodes.length, 1)
  assert.equal(nodesJson.nodes[0].nodeId, 'mac-1')
  assert.equal(nodesJson.nodes[0].name, 'Work Mac')
  assert.equal(nodesJson.nodes[0].platform, 'darwin')

  // 2) Transparent HTTP JSON RPC proxy (stripping Authorization header)
  const rpcRes = await invokeHttp(
    handlers.handleProxy,
    'POST',
    '/api/bridge/proxy/mac-1/api/session/list',
    {
      headers: {
        Authorization: 'Bearer cloud-token-must-not-forward',
        'Content-Type': 'application/json',
      },
      body: Buffer.from(JSON.stringify({ id: '1', params: {} })),
    },
  )
  assert.equal(rpcRes.status, 200)
  assert.deepEqual(JSON.parse(rpcRes.body.toString('utf8')), { ok: true, items: ['s1'] })
  assert.equal(seenHttpHeaders[0].authorization, undefined)

  // 3) Lossless binary upload + multipart/mixed binary response
  const rawBinary = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x00, 0xff, 0x42, 0x10])
  const binRes = await invokeHttp(
    handlers.handleProxy,
    'POST',
    '/api/bridge/proxy/mac-1/api/session/uploadFileBinary?name=img.png',
    {
      headers: { 'Content-Type': 'application/octet-stream' },
      body: rawBinary,
    },
  )
  assert.equal(binRes.status, 200)
  assert.equal(binRes.headers['content-type'], 'multipart/mixed; boundary=b1')
  assert.ok(binRes.body.includes(rawBinary), 'binary payload must round-trip losslessly')

  // 4) Bidirectional /api/bridge/mux?node=mac-1 relay
  const [serverMuxSock, clientMuxSock] = createSocketPair()
  const muxKey = randomBytes(16).toString('base64')
  const muxMessages = []
  let resolveTwoMessages
  const twoMessages = new Promise((resolve) => {
    resolveTwoMessages = resolve
  })
  const muxWsReady = acceptClientSideHandshake(clientMuxSock, muxKey).then((ws) => {
    ws.on('message', (data) => {
      muxMessages.push(String(data))
      if (muxMessages.length === 2) resolveTwoMessages()
    })
    return ws
  })
  handlers.handleMuxUpgrade(
    {
      url: '/api/bridge/mux?node=mac-1',
      headers: { upgrade: 'websocket', 'sec-websocket-key': muxKey },
    },
    serverMuxSock,
    Buffer.alloc(0),
  )
  const clientMuxWs = await muxWsReady
  clientMuxWs.sendText('{"t":"open","s":1}')
  await twoMessages
  assert.equal(seenMuxOpens.length, 1)
  assert.equal(muxMessages[0], JSON.stringify({ t: 'ready', node: 'mac-1' }))
  assert.equal(muxMessages[1], 'echo:{"t":"open","s":1}')

  // 4b) Single-active replacement: new agent for same nodeId supersedes old without offline gap
  const oldAgentClosed = new Promise((resolve) => agentWs.once('close', resolve))
  const [serverAgentSock2, clientAgentSock2] = createSocketPair()
  const agentKey2 = randomBytes(16).toString('base64')
  const agentWs2Ready = acceptClientSideHandshake(clientAgentSock2, agentKey2)
  handlers.handleAgentUpgrade(
    {
      url: '/api/bridge/agent?nodeId=mac-1&name=Work%20Mac%20v2&platform=darwin',
      headers: { upgrade: 'websocket', 'sec-websocket-key': agentKey2 },
    },
    serverAgentSock2,
    Buffer.alloc(0),
  )
  const agentWs2 = await agentWs2Ready
  await oldAgentClosed
  assert.equal(registry.listNodes().length, 1)
  assert.equal(registry.listNodes()[0].name, 'Work Mac v2')

  // 5) Disconnect cleanup closes active mux socket, fails in-flight HTTP with 503, and removes node
  const [serverMux2, clientMux2] = createSocketPair()
  const muxKey2 = randomBytes(16).toString('base64')
  const mux2Ready = acceptClientSideHandshake(clientMux2, muxKey2)
  handlers.handleMuxUpgrade(
    {
      url: '/api/bridge/mux?node=mac-1',
      headers: { upgrade: 'websocket', 'sec-websocket-key': muxKey2 },
    },
    serverMux2,
    Buffer.alloc(0),
  )
  const clientMuxWs2 = await mux2Ready
  const muxClosed = new Promise((resolve) => {
    clientMuxWs2.once('close', (code) => resolve(code))
  })
  const inflightHttp = invokeHttp(handlers.handleProxy, 'GET', '/api/bridge/proxy/mac-1/slow-hang')
  agentWs2.close(1000, 'Mac going to sleep')

  const [closeCode, hungRes] = await Promise.all([muxClosed, inflightHttp])
  assert.equal(closeCode, 1012)
  assert.equal(hungRes.status, 503)
  assert.equal(registry.listNodes().length, 0)

  // Offline /api/bridge/mux returns pre-upgrade 503
  const [offSrv, offCli] = createSocketPair()
  const offBuf = []
  offCli.on('data', (c) => offBuf.push(c))
  const offDone = new Promise((resolve) => offCli.once('end', resolve))
  handlers.handleMuxUpgrade(
    { url: '/api/bridge/mux?node=mac-1', headers: { upgrade: 'websocket', 'sec-websocket-key': muxKey } },
    offSrv,
    Buffer.alloc(0),
  )
  await offDone
  assert.ok(Buffer.concat(offBuf).toString('utf8').startsWith('HTTP/1.1 503 Service Unavailable'))

  registry.disposeAll()
})
