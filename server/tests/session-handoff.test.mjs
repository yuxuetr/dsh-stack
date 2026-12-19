import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { Readable } from 'node:stream'
import test from 'node:test'

import {
  createHandoffController,
  createHandoffHttpHandlers,
} from '../profile/plugins/session-handoff/index.mjs'
import { createAuthController } from '../profile/plugins/static-token-auth/index.mjs'

const PRIMARY_TOKEN = 'test-primary-token-with-sufficient-entropy-0123456789abcdef'

test('publishHandoff validates metadata, strips secret fields, deduplicates per session, and expires on TTL', () => {
  let clock = 1_700_000_000_000
  const notices = []
  const ctl = createHandoffController({
    now: () => clock,
    onHandoffPublished: (rec) => notices.push(rec),
  })

  // Reject missing/unsafe sessionId
  assert.equal(ctl.publishHandoff({}).ok, false)
  assert.equal(ctl.publishHandoff({ sessionId: 'bad id with spaces' }).ok, false)
  assert.equal(ctl.publishHandoff({ sessionId: 'sess-1', nodeId: '../escape' }).ok, false)

  // Publish valid handoff with extraneous secret keys that must never be stored
  const pub1 = ctl.publishHandoff({
    sessionId: 'sess-alpha',
    title: 'Fix mobile IME\ninput',
    nodeId: 'macbook-pro',
    nodeName: 'My Mac',
    sourceDevice: 'DSH Desktop',
    workspacePath: '/Users/dev/project',
    ttlSeconds: 120,
    bearerToken: 'should-never-appear',
    secret: 'top-secret',
  })
  assert.equal(pub1.ok, true)
  assert.equal(pub1.handoff.sessionId, 'sess-alpha')
  assert.equal(pub1.handoff.title, 'Fix mobile IME input')
  assert.equal(pub1.handoff.nodeId, 'macbook-pro')
  assert.equal(pub1.handoff.bearerToken, undefined)
  assert.equal(pub1.handoff.secret, undefined)
  assert.equal(notices.length, 1)

  // Republishing same (nodeId, sessionId) with notify:false replaces previous record silently
  clock += 5_000
  const pub2 = ctl.publishHandoff({
    sessionId: 'sess-alpha',
    title: 'Updated title',
    nodeId: 'macbook-pro',
    ttlSeconds: 60,
    notify: false,
  })
  assert.equal(pub2.ok, true)
  assert.notEqual(pub2.handoff.id, pub1.handoff.id)
  assert.equal(notices.length, 1, 'notify:false must not trigger notification callback')
  assert.equal(ctl.listActiveHandoffs().length, 1)
  assert.equal(ctl.listActiveHandoffs()[0].title, 'Updated title')

  // Dismiss works and rejects malformed ids
  assert.equal(ctl.dismissHandoff('not-a-valid-id').ok, false)
  assert.equal(ctl.dismissHandoff(pub2.handoff.id).deleted, true)
  assert.equal(ctl.listActiveHandoffs().length, 0)

  // TTL expiration prunes stale records automatically
  const pub3 = ctl.publishHandoff({ sessionId: 'sess-exp', ttlSeconds: 60, notify: false })
  assert.equal(ctl.listActiveHandoffs().length, 1)
  clock += 61_000
  assert.equal(ctl.listActiveHandoffs().length, 0)
  assert.equal(ctl.getHandoff(pub3.handoff.id), null)
})

test('pair-code single-use redemption mints 0600 SHA-256 device token hot-reloaded by static-token-auth', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-handoff-pair-'))
  try {
    const tokensFile = join(dir, 'auth-tokens.json')
    let clock = 1_700_000_000_000
    const handoffCtl = createHandoffController({
      tokensFile,
      now: () => clock,
      maxRedeemPerMinute: 4,
    })
    const authCtl = createAuthController({
      token: PRIMARY_TOKEN,
      tokensFile,
      auditLogPath: 'off',
    })

    const pub = handoffCtl.publishHandoff({
      sessionId: 'sess-handoff-1',
      title: 'Refactor Mobile Nav',
      notify: false,
    })
    assert.equal(pub.ok, true)

    // Unknown handoffId is rejected
    assert.equal(handoffCtl.createPairCode({ handoffId: 'ho_0000000000000000' }).status, 404)

    const pair = handoffCtl.createPairCode({
      label: 'Test Phone',
      handoffId: pub.handoff.id,
      ttlSeconds: 60,
    })
    assert.equal(pair.ok, true)
    assert.ok(pair.code.length >= 24)
    assert.equal(pair.handoffId, pub.handoff.id)

    // Redeem once succeeds and returns revocable bearerToken + linked handoff
    const redeemed = handoffCtl.redeemPairCode({ code: pair.code, deviceLabel: 'My iPhone' }, '203.0.113.10')
    assert.equal(redeemed.ok, true)
    assert.ok(redeemed.tokenId.startsWith('pair-'))
    assert.ok(redeemed.bearerToken.startsWith('dsh_pair_'))
    assert.equal(redeemed.label, 'My iPhone')
    assert.equal(redeemed.handoff?.sessionId, 'sess-handoff-1')

    // On-disk auth-tokens.json is 0600 and NEVER contains plaintext token
    const rawDisk = readFileSync(tokensFile, 'utf8')
    assert.ok(!rawDisk.includes(redeemed.bearerToken), 'plaintext token must NEVER be stored on disk')
    assert.ok(rawDisk.includes(redeemed.tokenId))
    assert.equal(statSync(tokensFile).mode & 0o777, 0o600)

    // static-token-auth hot-reloads the newly minted device token immediately
    const verified = authCtl.verifyHeaders({ authorization: `Bearer ${redeemed.bearerToken}` })
    assert.equal(verified.ok, true)
    assert.equal(verified.record?.id, redeemed.tokenId)
    assert.equal(verified.record?.label, 'My iPhone')

    // Strict single-use: replaying the same code immediately fails with 401
    const replay = handoffCtl.redeemPairCode({ code: pair.code }, '203.0.113.10')
    assert.equal(replay.ok, false)
    assert.equal(replay.status, 401)

    // Expired code fails with 401
    const expPair = handoffCtl.createPairCode({ ttlSeconds: 15 })
    clock += 20_000
    const expRedeem = handoffCtl.redeemPairCode({ code: expPair.code }, '203.0.113.10')
    assert.equal(expRedeem.ok, false)
    assert.equal(expRedeem.status, 401)

    // Rate limiting blocks excessive attempts from one IP with 429
    const r4 = handoffCtl.redeemPairCode({ code: 'invalid-code-padding-12345' }, '203.0.113.10')
    assert.equal(r4.status, 401)
    const r5 = handoffCtl.redeemPairCode({ code: 'invalid-code-padding-12345' }, '203.0.113.10')
    assert.equal(r5.status, 429)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('HTTP handlers enforce authentication fence on /api/handoff/* while allowing anonymous /api/handoff/redeem', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-handoff-http-'))
  const tokensFile = join(dir, 'auth-tokens.json')
  const authCtl = createAuthController({ token: PRIMARY_TOKEN, tokensFile, auditLogPath: 'off' })
  const handoffCtl = createHandoffController({ tokensFile })
  const { handleRedeem, handleAuthenticated } = createHandoffHttpHandlers(handoffCtl)

  async function invoke(method, url, { headers = {}, body = null } = {}) {
    const raw = body == null ? '' : JSON.stringify(body)
    const req = Readable.from(raw ? [Buffer.from(raw, 'utf8')] : [])
    req.method = method
    req.url = url
    req.headers = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), v]))
    req.socket = { remoteAddress: '127.0.0.1' }

    let status = 200
    let resHeaders = {}
    const chunks = []
    const res = {
      writeHead(code, hdrs = {}) {
        status = code
        resHeaders = hdrs
      },
      end(chunk) {
        if (chunk !== undefined) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)))
      },
    }

    const pathname = new URL(url, 'http://127.0.0.1').pathname
    if (pathname === '/api/handoff/redeem') {
      await handleRedeem(req, res)
    } else if (pathname.startsWith('/api/handoff/')) {
      const check = authCtl.verifyHeaders(req.headers)
      if (!check.ok) {
        res.writeHead(401, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' })
        res.end(JSON.stringify({ ok: false, error: 'unauthorized' }))
      } else {
        await handleAuthenticated(req, res)
      }
    } else {
      res.writeHead(404)
      res.end()
    }
    const text = Buffer.concat(chunks).toString('utf8')
    return { status, headers: resHeaders, json: text ? JSON.parse(text) : null }
  }

  try {
    // Unauthenticated /api/handoff/active -> 401
    const unauth = await invoke('GET', '/api/handoff/active')
    assert.equal(unauth.status, 401)

    // Wrong method on /api/handoff/redeem -> 405
    const badMethod = await invoke('GET', '/api/handoff/redeem')
    assert.equal(badMethod.status, 405)

    // Authenticated publish + list + pair-code
    const authHeaders = {
      Authorization: `Bearer ${PRIMARY_TOKEN}`,
      'Content-Type': 'application/json',
    }
    const pubRes = await invoke('POST', '/api/handoff/publish', {
      headers: authHeaders,
      body: { sessionId: 'sess-http-1', title: 'HTTP Handoff' },
    })
    assert.equal(pubRes.status, 200)
    assert.equal(pubRes.headers['Cache-Control'], 'no-store')
    assert.equal(pubRes.json.handoff.sessionId, 'sess-http-1')

    const codeRes = await invoke('POST', '/api/handoff/pair-code', {
      headers: authHeaders,
      body: { handoffId: pubRes.json.handoff.id, label: 'Phone HTTP' },
    })
    assert.equal(codeRes.status, 200)

    // Anonymous redeem mints device token without prior auth
    const redeemRes = await invoke('POST', '/api/handoff/redeem', {
      headers: { 'Content-Type': 'application/json' },
      body: { code: codeRes.json.code },
    })
    assert.equal(redeemRes.status, 200)
    assert.equal(redeemRes.json.handoff.id, pubRes.json.handoff.id)

    // Newly minted device token immediately authenticates /api/handoff/active & DELETE /api/handoff/:id
    const listRes = await invoke('GET', '/api/handoff/active', {
      headers: { Authorization: `Bearer ${redeemRes.json.bearerToken}` },
    })
    assert.equal(listRes.status, 200)
    assert.equal(listRes.json.handoffs.length, 1)

    const delRes = await invoke('DELETE', `/api/handoff/${encodeURIComponent(pubRes.json.handoff.id)}`, {
      headers: { Authorization: `Bearer ${redeemRes.json.bearerToken}` },
    })
    assert.equal(delRes.status, 200)
    assert.equal(delRes.json.deleted, true)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
