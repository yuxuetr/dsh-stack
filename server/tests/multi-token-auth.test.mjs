import assert from 'node:assert/strict'
import { createHmac } from 'node:crypto'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

import {
  createAuthController,
  deriveDeviceCookieValue,
  digestToken,
} from '../profile/plugins/static-token-auth/index.mjs'

const PRIMARY_TOKEN = 'primary-secret-token-for-unit-test-1234567890abcdef'
const DEVICE_A_TOKEN = 'dsh_device_a_secret_token_00112233445566778899aabbccddeeff'
const DEVICE_B_TOKEN = 'dsh_device_b_secret_token_ffeeddccbbaa99887766554433221100'
const BAD_TOKEN = 'dsh_invalid_secret_token_zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz'

test('backward compatibility with single DSH_API_TOKEN and legacy v1 cookie', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-auth-compat-'))
  try {
    const tokensFile = join(dir, 'missing-tokens.json')
    const auditLog = join(dir, 'auth-audit.jsonl')
    const ctrl = createAuthController({
      token: PRIMARY_TOKEN,
      tokensFile,
      auditLogPath: auditLog,
    })

    const bearerRes = ctrl.verifyHeaders({ authorization: `Bearer ${PRIMARY_TOKEN}` })
    assert.equal(bearerRes.ok, true)
    assert.equal(bearerRes.mechanism, 'bearer')
    assert.equal(bearerRes.record?.id, 'primary')

    const legacyV1Cookie = createHmac('sha256', PRIMARY_TOKEN)
      .update('dsh-web-session-cookie-v1', 'utf8')
      .digest('hex')
    const v1Res = ctrl.verifyHeaders({ cookie: `dsh_session=${legacyV1Cookie}` })
    assert.equal(v1Res.ok, true)
    assert.equal(v1Res.mechanism, 'cookie')
    assert.equal(v1Res.record?.id, 'primary')

    const v2Cookie = deriveDeviceCookieValue(
      PRIMARY_TOKEN,
      'primary',
      digestToken(PRIMARY_TOKEN).toString('hex'),
    )
    const v2Res = ctrl.verifyHeaders({ cookie: `dsh_session=${v2Cookie}` })
    assert.equal(v2Res.ok, true)
    assert.equal(v2Res.record?.id, 'primary')
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('multi-device auth, immediate single-device revocation (Bearer + Cookie), and zero plaintext audit leaks', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-auth-multi-'))
  try {
    const tokensFile = join(dir, 'auth-tokens.json')
    const auditLog = join(dir, 'auth-audit.jsonl')
    const shaA = digestToken(DEVICE_A_TOKEN).toString('hex')
    const shaB = digestToken(DEVICE_B_TOKEN).toString('hex')

    const writeRegistry = (revokedA) => {
      writeFileSync(
        tokensFile,
        JSON.stringify({
          version: 1,
          tokens: [
            {
              id: 'dev-mac',
              label: 'MacBook Pro',
              sha256: shaA,
              createdAt: '2026-12-14T01:00:00Z',
              revokedAt: revokedA,
            },
            {
              id: 'dev-iphone',
              label: 'iPhone PWA',
              sha256: shaB,
              createdAt: '2026-12-14T01:00:00Z',
              revokedAt: null,
            },
          ],
        }),
        'utf8',
      )
    }

    writeRegistry(null)
    const ctrl = createAuthController({
      token: PRIMARY_TOKEN,
      tokensFile,
      auditLogPath: auditLog,
    })

    // Both devices authenticate concurrently via Bearer and their distinct v2 Cookies
    const resA = ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_A_TOKEN}` })
    const resB = ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_B_TOKEN}` })
    assert.equal(resA.ok, true)
    assert.equal(resA.record?.id, 'dev-mac')
    assert.equal(resB.ok, true)
    assert.equal(resB.record?.id, 'dev-iphone')

    const cookieA = resA.record.cookieValue
    const cookieB = resB.record.cookieValue
    assert.notEqual(cookieA, cookieB)
    assert.equal(ctrl.verifyHeaders({ cookie: `dsh_session=${cookieA}` }).ok, true)
    assert.equal(ctrl.verifyHeaders({ cookie: `dsh_session=${cookieB}` }).ok, true)

    ctrl.writeAudit({
      event: 'auth_ok',
      mechanism: 'bearer',
      tokenId: resA.record.id,
      label: resA.record.label,
      method: 'POST',
      path: '/api/session/list?secret=must-strip',
      ip: '203.0.113.10',
    })

    // Revoke ONLY dev-mac (hot-reloaded immediately)
    writeRegistry('2026-12-14T01:05:00Z')

    const revokedBearerA = ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_A_TOKEN}` })
    assert.equal(revokedBearerA.ok, false)
    assert.equal(revokedBearerA.revoked, true)
    assert.equal(revokedBearerA.record?.id, 'dev-mac')

    const revokedCookieA = ctrl.verifyHeaders({ cookie: `dsh_session=${cookieA}` })
    assert.equal(revokedCookieA.ok, false)
    assert.equal(revokedCookieA.revoked, true)
    assert.equal(revokedCookieA.record?.id, 'dev-mac')

    ctrl.writeAudit({
      event: 'token_revoked_reject',
      mechanism: 'cookie',
      tokenId: revokedCookieA.record?.id,
      label: revokedCookieA.record?.label,
      method: 'GET',
      path: '/api/remote.mux',
      ip: '203.0.113.10',
    })

    // dev-iphone (Bearer + Cookie) and primary remain 100% unaffected
    assert.equal(ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_B_TOKEN}` }).ok, true)
    assert.equal(ctrl.verifyHeaders({ cookie: `dsh_session=${cookieB}` }).ok, true)
    assert.equal(ctrl.verifyHeaders({ authorization: `Bearer ${PRIMARY_TOKEN}` }).ok, true)

    // Unknown token fails without revoked flag
    const badRes = ctrl.verifyHeaders({ authorization: `Bearer ${BAD_TOKEN}` })
    assert.equal(badRes.ok, false)
    assert.equal(badRes.revoked, false)
    ctrl.writeAudit({
      event: 'auth_fail',
      mechanism: 'bearer',
      tokenId: null,
      label: null,
      method: 'POST',
      path: '/auth/session',
      ip: '198.51.100.7',
    })

    // Corrupt file mid-flight retains last valid snapshot instead of crashing
    writeFileSync(tokensFile, '{broken-json', 'utf8')
    assert.equal(ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_B_TOKEN}` }).ok, true)
    assert.equal(ctrl.verifyHeaders({ authorization: `Bearer ${DEVICE_A_TOKEN}` }).ok, false)

    // Audit log contains structured metadata and ZERO plaintext secrets, cookies, or query strings
    const rawAudit = readFileSync(auditLog, 'utf8')
    for (const secret of [PRIMARY_TOKEN, DEVICE_A_TOKEN, DEVICE_B_TOKEN, BAD_TOKEN, cookieA, cookieB, 'must-strip']) {
      assert.equal(rawAudit.includes(secret), false, `audit log leaked sensitive value: ${secret.slice(0, 12)}`)
    }
    const entries = rawAudit.trim().split('\n').map((line) => JSON.parse(line))
    assert.equal(entries.length, 3)
    assert.equal(entries[0].event, 'auth_ok')
    assert.equal(entries[0].tokenId, 'dev-mac')
    assert.equal(entries[0].path, '/api/session/list')
    assert.equal(entries[1].event, 'token_revoked_reject')
    assert.equal(entries[1].tokenId, 'dev-mac')
    assert.equal(entries[2].event, 'auth_fail')
    assert.equal(entries[2].tokenId, null)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
