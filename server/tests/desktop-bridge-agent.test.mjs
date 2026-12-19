import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { Duplex } from 'node:stream'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { WsConnection } from '../profile/plugins/desktop-bridge/ws-codec.mjs'
import {
  attachTunnelForwarder,
  buildBridgeAgentUrl,
  deriveNodeId,
  validateLoopbackLocalUrl,
} from '../scripts/desktop-bridge-agent.mjs'

const __dirname = dirname(fileURLToPath(import.meta.url))
const LOCAL_AGENT_SCRIPT = resolve(__dirname, '../scripts/local-agent.sh')

function createAsyncSocketPair() {
  let aClosed = false
  let bClosed = false
  const sockA = new Duplex({
    read() {},
    write(chunk, _enc, cb) {
      const copy = Buffer.from(chunk)
      setImmediate(() => { if (!bClosed) sockB.push(copy) })
      cb()
    },
    final(cb) {
      aClosed = true
      setImmediate(() => { if (!bClosed) sockB.push(null) })
      cb()
    },
    destroy(err, cb) {
      aClosed = true
      setImmediate(() => { if (!bClosed) sockB.push(null) })
      cb(err)
    },
  })
  const sockB = new Duplex({
    read() {},
    write(chunk, _enc, cb) {
      const copy = Buffer.from(chunk)
      setImmediate(() => { if (!aClosed) sockA.push(copy) })
      cb()
    },
    final(cb) {
      bClosed = true
      setImmediate(() => { if (!aClosed) sockA.push(null) })
      cb()
    },
    destroy(err, cb) {
      bClosed = true
      setImmediate(() => { if (!aClosed) sockA.push(null) })
      cb(err)
    },
  })
  return [sockA, sockB]
}

test('desktop-bridge-agent validates loopback targets, derives safe nodeId, and builds wss agent URL', () => {
  assert.equal(validateLoopbackLocalUrl('http://127.0.0.1:23081').ok, true)
  assert.equal(validateLoopbackLocalUrl('http://localhost:23081').ok, true)
  assert.equal(validateLoopbackLocalUrl('http://192.168.1.50:23081').ok, false)
  assert.equal(validateLoopbackLocalUrl('https://127.0.0.1:23081').ok, false)

  assert.equal(deriveNodeId('custom-mac_1'), 'custom-mac_1')
  const derived = deriveNodeId('', 'Dev Studio.local')
  assert.match(derived, /^(mac|desktop)-dev-studio$/)

  const built = buildBridgeAgentUrl({
    relayUrl: 'https://dsh.example.dev/',
    nodeId: 'mac-work',
    name: 'Work Mac',
    platform: 'darwin',
    workspace: '/Users/dev/project',
    expiresAt: '2026-12-19T18:00:00Z',
  })
  assert.equal(built.ok, true)
  assert.ok(built.url.startsWith('wss://dsh.example.dev/api/bridge/agent?'))
  assert.ok(built.url.includes('nodeId=mac-work'))
  assert.equal(built.hostHeader, 'dsh.example.dev')

  // Rejects embedded credentials in relay URL
  assert.equal(
    buildBridgeAgentUrl({
      relayUrl: 'https://user:pass@dsh.example.dev',
      nodeId: 'mac-work',
      name: 'Work Mac',
      platform: 'darwin',
    }).ok,
    false,
  )
})

test('attachTunnelForwarder injects loopback token for HTTP/binary and relays local WS mux frames', async () => {
  const [serverSock, agentSock] = createAsyncSocketPair()
  const serverWs = new WsConnection(serverSock, { maskOutbound: false })
  const agentWs = new WsConnection(agentSock, { maskOutbound: true })

  const seenFetchCalls = []
  const fakeFetch = async (url, init) => {
    seenFetchCalls.push({ url, init })
    return new Response(Buffer.from([0x01, 0x02, 0xff]), {
      status: 200,
      headers: { 'content-type': 'application/octet-stream' },
    })
  }

  let localServerSideWs = null
  const fakeWsConnect = async (url, opts) => {
    assert.equal(url, 'ws://127.0.0.1:23081/api/remote.mux')
    assert.equal(opts.headers.Authorization, 'Bearer local-secret-token-only')
    const [a, b] = createAsyncSocketPair()
    localServerSideWs = new WsConnection(a, { maskOutbound: false })
    localServerSideWs.on('message', (data) => {
      localServerSideWs.sendText(`local:${data}`)
    })
    return new WsConnection(b, { maskOutbound: true })
  }

  const fwd = attachTunnelForwarder({
    tunnelWs: agentWs,
    localUrl: 'http://127.0.0.1:23081',
    localToken: 'local-secret-token-only',
    fetchImpl: fakeFetch,
    wsConnectImpl: fakeWsConnect,
  })

  // 1) Forward HTTP request and verify cloud Authorization header is replaced by local loopback token
  const httpResPromise = new Promise((resolve) => {
    const onMsg = (raw) => {
      const msg = JSON.parse(String(raw))
      if (msg.type === 'http-res' && msg.reqId === 'req-1') {
        serverWs.off('message', onMsg)
        resolve(msg)
      }
    }
    serverWs.on('message', onMsg)
  })
  serverWs.sendText(JSON.stringify({
    type: 'http-req',
    reqId: 'req-1',
    method: 'POST',
    path: '/api/session/list',
    headers: { authorization: 'Bearer wrong-cloud-token', 'content-type': 'application/json' },
    bodyBase64: Buffer.from('{}').toString('base64'),
  }))
  const httpRes = await httpResPromise
  assert.equal(httpRes.status, 200)
  assert.deepEqual(Buffer.from(httpRes.bodyBase64, 'base64'), Buffer.from([0x01, 0x02, 0xff]))
  assert.equal(seenFetchCalls[0].url, 'http://127.0.0.1:23081/api/session/list')
  assert.equal(seenFetchCalls[0].init.headers.authorization, 'Bearer local-secret-token-only')

  // 2) Reject path traversal on bridge agent
  const errPromise = new Promise((resolve) => {
    const onMsg = (raw) => {
      const msg = JSON.parse(String(raw))
      if (msg.type === 'http-err' && msg.reqId === 'req-bad') {
        serverWs.off('message', onMsg)
        resolve(msg)
      }
    }
    serverWs.on('message', onMsg)
  })
  serverWs.sendText(JSON.stringify({
    type: 'http-req',
    reqId: 'req-bad',
    method: 'GET',
    path: '/api/../etc/passwd',
    headers: {},
    bodyBase64: '',
  }))
  const badRes = await errPromise
  assert.equal(badRes.status, 400)

  // 3) Forward WS mux frames (including queued early frame sent before local handshake settles)
  const muxReply = new Promise((resolve) => {
    const onMsg = (raw) => {
      const msg = JSON.parse(String(raw))
      if (msg.type === 'ws-data' && msg.wsId === 'ws-1') {
        serverWs.off('message', onMsg)
        resolve(msg)
      }
    }
    serverWs.on('message', onMsg)
  })
  serverWs.sendText(JSON.stringify({ type: 'ws-open', wsId: 'ws-1', path: '/api/remote.mux' }))
  serverWs.sendText(JSON.stringify({ type: 'ws-data', wsId: 'ws-1', binary: false, data: 'ping-mux' }))
  const muxMsg = await muxReply
  assert.equal(muxMsg.data, 'local:ping-mux')
  assert.equal(fwd.activeMuxCount(), 1)

  // 4) Closing tunnel immediately tears down all local mux sockets
  const localClosed = new Promise((resolve) => localServerSideWs.once('close', resolve))
  serverWs.close(1000, 'done')
  await localClosed
  assert.equal(fwd.activeMuxCount(), 0)
})

test('local-agent.sh bridge-status reports redacted JSON without leaking secrets', () => {
  const tmpState = mkdtempSync(join(tmpdir(), 'dsh-bridge-script-'))
  try {
    execFileSync('bash', ['-n', LOCAL_AGENT_SCRIPT])
    const out = execFileSync('bash', [LOCAL_AGENT_SCRIPT, 'bridge-status'], {
      env: { ...process.env, DSH_LOCAL_AGENT_DIR: tmpState },
      encoding: 'utf8',
    }).trim()
    const parsed = JSON.parse(out)
    assert.equal(parsed.running, false)
    assert.equal(parsed.connected, false)
    assert.equal(parsed.pid, null)
    assert.equal(parsed.caffeinate, false)
    assert.equal(parsed.token, undefined)
  } finally {
    rmSync(tmpState, { recursive: true, force: true })
  }
})
