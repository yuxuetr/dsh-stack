import assert from 'node:assert/strict'
import { createDecipheriv, createECDH, createHmac, hkdfSync, randomBytes, verify as cryptoVerify } from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
  buildWebhookRequest,
  createNotificationRelay,
  redactDisplayUrl,
  validateOutboundUrl,
} from '../profile/plugins/notification-relay/index.mjs'
import {
  buildVapidAuthHeader,
  encryptWebPushPayload,
  fromBase64Url,
  generateVapidKeys,
  importVapidPublicKey,
  loadOrCreateVapidKeys,
  toBase64Url,
} from '../profile/plugins/notification-relay/web-push.mjs'

/** Reference RFC 8291 aes128gcm decryptor used to verify our encoder round-trips cleanly. */
function decryptRfc8291(body, uaEcdh, authSecret) {
  const salt = body.subarray(0, 16)
  const recordSize = body.readUInt32BE(16)
  assert.equal(recordSize, 4096)
  const idLen = body.readUInt8(20)
  assert.equal(idLen, 65)
  const asPublic = body.subarray(21, 21 + idLen)
  const rest = body.subarray(21 + idLen)
  const ciphertext = rest.subarray(0, rest.length - 16)
  const authTag = rest.subarray(rest.length - 16)

  const uaPublic = uaEcdh.getPublicKey(null, 'uncompressed')
  const ecdhSecret = uaEcdh.computeSecret(asPublic)
  const keyInfo = Buffer.concat([Buffer.from('WebPush: info\0', 'utf8'), uaPublic, asPublic])
  const ikm = Buffer.from(hkdfSync('sha256', ecdhSecret, authSecret, keyInfo, 32))
  const cek = Buffer.from(
    hkdfSync('sha256', ikm, salt, Buffer.from('Content-Encoding: aes128gcm\0', 'utf8'), 16),
  )
  const nonce = Buffer.from(
    hkdfSync('sha256', ikm, salt, Buffer.from('Content-Encoding: nonce\0', 'utf8'), 12),
  )
  const decipher = createDecipheriv('aes-128-gcm', cek, nonce)
  decipher.setAuthTag(authTag)
  const padded = Buffer.concat([decipher.update(ciphertext), decipher.final()])
  assert.equal(padded[padded.length - 1], 0x02, 'expected RFC 8291 final-record delimiter 0x02')
  return padded.subarray(0, padded.length - 1).toString('utf8')
}

test('validateOutboundUrl allows HTTPS and blocks HTTP, credentials, loopback, and private SSRF ranges', () => {
  assert.equal(validateOutboundUrl('https://open.feishu.cn/open-apis/bot/v2/hook/abc').ok, true)
  assert.equal(validateOutboundUrl('http://open.feishu.cn/hook').ok, false)
  assert.equal(validateOutboundUrl('https://user:pass@example.com/hook').ok, false)
  assert.equal(validateOutboundUrl('https://127.0.0.1/hook').ok, false)
  assert.equal(validateOutboundUrl('https://169.254.169.254/latest/meta-data').ok, false)
  assert.equal(validateOutboundUrl('https://10.0.0.5/internal').ok, false)
  assert.equal(validateOutboundUrl('https://192.168.1.10/hook').ok, false)
  assert.equal(validateOutboundUrl('https://172.16.0.1/hook').ok, false)
})

test('buildWebhookRequest formats Feishu signed, Telegram, Bark, and Generic HMAC-SHA256 payloads accurately', () => {
  const notice = {
    event: 'approval',
    title: 'DSH · Approval Required',
    body: 'Run bash',
    sessionId: 'sess-123',
    ts: '2026-12-14T12:00:00Z',
  }

  const feishu = buildWebhookRequest(
    { kind: 'feishu', url: 'https://open.feishu.cn/open-apis/bot/v2/hook/hookid1234567890', secret: 'feishu-sec' },
    notice,
  )
  const feishuBody = JSON.parse(feishu.body)
  assert.equal(feishuBody.msg_type, 'text')
  assert.ok(feishuBody.sign && feishuBody.timestamp)
  const expectedFeishuSign = createHmac('sha256', `${feishuBody.timestamp}\nfeishu-sec`).update('').digest('base64')
  assert.equal(feishuBody.sign, expectedFeishuSign)

  const tg = buildWebhookRequest(
    { kind: 'telegram', url: 'https://api.telegram.org', secret: '123:TG_BOT_TOKEN', chatId: '4242' },
    notice,
  )
  assert.equal(tg.url, 'https://api.telegram.org/bot123%3ATG_BOT_TOKEN/sendMessage')
  assert.equal(JSON.parse(tg.body).chat_id, '4242')

  const bark = buildWebhookRequest({ kind: 'bark', url: 'https://api.day.app/devicekey1234567890' }, notice)
  assert.equal(JSON.parse(bark.body).group, 'DSH Desktop')

  const generic = buildWebhookRequest(
    { kind: 'generic', url: 'https://hooks.example.dev/dsh', secret: 'hmac-secret' },
    notice,
  )
  const expectedHmac = `sha256=${createHmac('sha256', 'hmac-secret').update(generic.body).digest('hex')}`
  assert.equal(generic.headers['X-DSH-Signature-256'], expectedHmac)
})

test('RFC 8292 VAPID ES256 JWT and RFC 8291 aes128gcm payload verify and decrypt cleanly', () => {
  const vapid = generateVapidKeys('mailto:test@example.com')
  const authHeader = buildVapidAuthHeader({
    endpoint: 'https://web.push.apple.com/QTestSubscriptionEndpoint',
    vapid,
  })
  assert.match(authHeader, /^vapid t=[^,]+, k=[^,]+$/)
  const jwt = authHeader.slice('vapid t='.length, authHeader.indexOf(', k='))
  const [hB64, pB64, sigB64] = jwt.split('.')
  const header = JSON.parse(fromBase64Url(hB64).toString('utf8'))
  const payload = JSON.parse(fromBase64Url(pB64).toString('utf8'))
  assert.equal(header.alg, 'ES256')
  assert.equal(payload.aud, 'https://web.push.apple.com')
  assert.equal(payload.sub, 'mailto:test@example.com')

  const pubKeyObj = importVapidPublicKey(vapid.publicKey)
  const sigValid = cryptoVerify(
    'sha256',
    Buffer.from(`${hB64}.${pB64}`, 'utf8'),
    { key: pubKeyObj, dsaEncoding: 'ieee-p1363' },
    fromBase64Url(sigB64),
  )
  assert.equal(sigValid, true, 'VAPID ES256 signature must verify with VAPID public key')

  // Simulate a real browser PushSubscription keypair
  const uaEcdh = createECDH('prime256v1')
  uaEcdh.generateKeys()
  const authSecret = randomBytes(16)
  const subKeys = {
    p256dh: toBase64Url(uaEcdh.getPublicKey(null, 'uncompressed')),
    auth: toBase64Url(authSecret),
  }
  const message = JSON.stringify({ title: 'DSH · Approval', body: 'Approve bash tool', url: '/' })
  const { body } = encryptWebPushPayload(subKeys, message)
  const decrypted = decryptRfc8291(body, uaEcdh, authSecret)
  assert.equal(decrypted, message)
})

test('createNotificationRelay persists 0600 configs, redacts secrets, delivers webhooks/push, and prunes 410 subscriptions', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-notify-relay-'))
  try {
    const calls = []
    const mockFetch = async (url, init) => {
      calls.push({ url, headers: init.headers, body: init.body })
      if (String(url).includes('expired-sub')) {
        return new Response('Gone', { status: 410 })
      }
      return new Response('{"ok":true}', { status: 201 })
    }

    const relay = createNotificationRelay({ dshHome: dir, fetchImpl: mockFetch })
    const vapidPath = path.join(dir, 'web-push-vapid.json')
    assert.equal(fs.statSync(vapidPath).mode & 0o777, 0o600)
    const vapidReloaded = loadOrCreateVapidKeys(vapidPath)
    assert.equal(vapidReloaded.publicKey, relay.vapidPublicInfo().publicKey)

    // Save Feishu + Generic webhooks
    const saved = relay.updateConfig({
      enabled: true,
      minTurnSeconds: 5,
      events: { approval: true, questions: true, longTurn: true, schedule: true },
      webhooks: [
        {
          id: 'wh-feishu',
          name: 'Feishu',
          kind: 'feishu',
          enabled: true,
          url: 'https://open.feishu.cn/open-apis/bot/v2/hook/secretHookSegment123456',
          secret: 'SUPER_SECRET_SIGN_KEY',
        },
      ],
    })
    assert.equal(saved.ok, true)
    assert.equal(fs.statSync(path.join(dir, 'notifications.json')).mode & 0o777, 0o600)

    // Verify zero secret leakage in public API state
    const pubJson = JSON.stringify(relay.getPublicState())
    assert.equal(pubJson.includes('SUPER_SECRET_SIGN_KEY'), false)
    assert.equal(pubJson.includes('secretHookSegment123456'), false)
    assert.equal(saved.state.config.webhooks[0].secretSet, true)
    assert.equal(
      saved.state.config.webhooks[0].url,
      redactDisplayUrl('https://open.feishu.cn/open-apis/bot/v2/hook/secretHookSegment123456'),
    )

    // Register two browser push subscriptions (one active, one returning 410 Gone)
    const ua1 = createECDH('prime256v1')
    ua1.generateKeys()
    const ua2 = createECDH('prime256v1')
    ua2.generateKeys()
    const s1 = relay.upsertSubscription({
      endpoint: 'https://fcm.googleapis.com/fcm/send/active-sub-1',
      keys: { p256dh: toBase64Url(ua1.getPublicKey(null, 'uncompressed')), auth: toBase64Url(randomBytes(16)) },
      label: 'iPhone Safari PWA',
    })
    assert.equal(s1.ok, true)
    const s2 = relay.upsertSubscription({
      endpoint: 'https://fcm.googleapis.com/fcm/send/expired-sub-2',
      keys: { p256dh: toBase64Url(ua2.getPublicKey(null, 'uncompressed')), auth: toBase64Url(randomBytes(16)) },
      label: 'Old Browser',
    })
    assert.equal(s2.ok, true)

    // Trigger approval notification: sends to Feishu + both push endpoints, then prunes expired 410 sub
    await relay.onApproval({ toolName: 'bash', agent: { id: 'sess-99' } })
    assert.equal(calls.length, 3)
    assert.equal(relay.getPublicState().webPush.subscriptions.length, 1)
    assert.equal(relay.getPublicState().webPush.subscriptions[0].label, 'iPhone Safari PWA')
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})
