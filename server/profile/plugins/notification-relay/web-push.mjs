/**
 * Pure-Node (zero external dependencies) RFC 8292 VAPID ES256 & RFC 8291 aes128gcm
 * Web Push encoder/sender built directly on Node 24 `node:crypto`.
 */
import {
  createCipheriv,
  createECDH,
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  hkdfSync,
  randomBytes,
  sign as cryptoSign,
} from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'

const DEFAULT_VAPID_SUBJECT = 'mailto:dsh-ops@example.com'
const DEFAULT_RECORD_SIZE = 4096

/**
 * Convert a Buffer/Uint8Array to unpadded base64url string.
 * @param {Uint8Array | Buffer} buf
 * @returns {string}
 */
export function toBase64Url(buf) {
  return Buffer.from(buf).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '')
}

/**
 * Decode a base64url string to Buffer.
 * @param {string} raw
 * @returns {Buffer}
 */
export function fromBase64Url(raw) {
  const norm = raw.replace(/-/g, '+').replace(/_/g, '/')
  const pad = norm.length % 4 === 0 ? '' : '='.repeat(4 - (norm.length % 4))
  return Buffer.from(norm + pad, 'base64')
}

/**
 * Atomically write a JSON file with owner-only `0600` permissions.
 * @param {string} filePath
 * @param {unknown} data
 */
export function writeJsonAtomic0600(filePath, data) {
  mkdirSync(dirname(filePath), { recursive: true })
  const tmpPath = `${filePath}.tmp.${process.pid}.${randomBytes(4).toString('hex')}`
  const body = `${JSON.stringify(data, null, 2)}\n`
  writeFileSync(tmpPath, body, { mode: 0o600, encoding: 'utf8' })
  chmodSync(tmpPath, 0o600)
  renameSync(tmpPath, filePath)
}

/**
 * Extract the 65-byte uncompressed SEC1 public key (`0x04 || X || Y`) from a P-256 KeyObject.
 * @param {import('node:crypto').KeyObject} publicKeyObj
 * @returns {Buffer}
 */
function exportUncompressedP256PublicKey(publicKeyObj) {
  const jwk = publicKeyObj.export({ format: 'jwk' })
  const x = fromBase64Url(jwk.x)
  const y = fromBase64Url(jwk.y)
  if (x.length !== 32 || y.length !== 32) {
    throw new Error('Expected 32-byte P-256 coordinates')
  }
  return Buffer.concat([Buffer.from([0x04]), x, y])
}

/**
 * Generate a fresh P-256 VAPID keypair record.
 * @param {string} [subject]
 */
export function generateVapidKeys(subject = DEFAULT_VAPID_SUBJECT) {
  const { publicKey, privateKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' })
  const rawPub = exportUncompressedP256PublicKey(publicKey)
  return {
    version: 1,
    subject,
    publicKey: toBase64Url(rawPub),
    privateKeyPem: privateKey.export({ type: 'pkcs8', format: 'pem' }).toString(),
    createdAt: new Date().toISOString(),
  }
}

/**
 * Load existing VAPID keypair from `filePath` or generate and persist one (`0600`).
 * @param {string} filePath
 * @param {string} [subjectOverride]
 */
export function loadOrCreateVapidKeys(filePath, subjectOverride) {
  const fallbackSubject = subjectOverride?.trim() || DEFAULT_VAPID_SUBJECT
  if (existsSync(filePath)) {
    try {
      const parsed = JSON.parse(readFileSync(filePath, 'utf8'))
      if (
        parsed &&
        typeof parsed.publicKey === 'string' &&
        parsed.publicKey.length >= 80 &&
        typeof parsed.privateKeyPem === 'string' &&
        parsed.privateKeyPem.includes('BEGIN PRIVATE KEY')
      ) {
        return {
          ...parsed,
          subject: subjectOverride?.trim() || parsed.subject || fallbackSubject,
        }
      }
    } catch {
      // Fall through to regenerate corrupted file
    }
  }
  const fresh = generateVapidKeys(fallbackSubject)
  writeJsonAtomic0600(filePath, fresh)
  return fresh
}

/**
 * Build a RFC 8292 VAPID ES256 `Authorization` header value for a push endpoint origin.
 * @param {{ endpoint: string, vapid: { publicKey: string, privateKeyPem: string, subject: string }, ttlSeconds?: number }} opts
 * @returns {string}
 */
export function buildVapidAuthHeader({ endpoint, vapid, ttlSeconds = 12 * 3600 }) {
  const origin = new URL(endpoint).origin
  const exp = Math.floor(Date.now() / 1000) + Math.min(Math.max(ttlSeconds, 60), 24 * 3600)
  const headerB64 = toBase64Url(Buffer.from(JSON.stringify({ typ: 'JWT', alg: 'ES256' })))
  const payloadB64 = toBase64Url(
    Buffer.from(
      JSON.stringify({
        aud: origin,
        exp,
        sub: vapid.subject || DEFAULT_VAPID_SUBJECT,
      }),
    ),
  )
  const signingInput = `${headerB64}.${payloadB64}`
  const privateKey = createPrivateKey(vapid.privateKeyPem)
  const sig = cryptoSign('sha256', Buffer.from(signingInput, 'utf8'), {
    key: privateKey,
    dsaEncoding: 'ieee-p1363',
  })
  const jwt = `${signingInput}.${toBase64Url(sig)}`
  return `vapid t=${jwt}, k=${vapid.publicKey}`
}

/**
 * Encrypt a UTF-8 JSON push payload according to RFC 8291 (`aes128gcm` content coding).
 * @param {{ p256dh: string, auth: string }} subscriptionKeys
 * @param {string | Buffer} payload
 * @returns {{ body: Buffer, salt: Buffer, serverPublicKey: Buffer }}
 */
export function encryptWebPushPayload(subscriptionKeys, payload) {
  const uaPublic = fromBase64Url(subscriptionKeys.p256dh)
  const authSecret = fromBase64Url(subscriptionKeys.auth)
  if (uaPublic.length !== 65 || uaPublic[0] !== 0x04) {
    throw new Error('Invalid subscription p256dh key (expected 65-byte uncompressed P-256 point)')
  }
  if (authSecret.length !== 16) {
    throw new Error('Invalid subscription auth secret (expected 16 bytes)')
  }

  const plaintext = Buffer.isBuffer(payload) ? payload : Buffer.from(String(payload), 'utf8')
  const salt = randomBytes(16)
  const ecdh = createECDH('prime256v1')
  ecdh.generateKeys()
  const asPublic = ecdh.getPublicKey(null, 'uncompressed')
  const ecdhSecret = ecdh.computeSecret(uaPublic)

  const keyInfo = Buffer.concat([Buffer.from('WebPush: info\0', 'utf8'), uaPublic, asPublic])
  const ikm = Buffer.from(hkdfSync('sha256', ecdhSecret, authSecret, keyInfo, 32))
  const cek = Buffer.from(
    hkdfSync('sha256', ikm, salt, Buffer.from('Content-Encoding: aes128gcm\0', 'utf8'), 16),
  )
  const nonce = Buffer.from(
    hkdfSync('sha256', ikm, salt, Buffer.from('Content-Encoding: nonce\0', 'utf8'), 12),
  )

  const paddedRecord = Buffer.concat([plaintext, Buffer.from([0x02])])
  const cipher = createCipheriv('aes-128-gcm', cek, nonce)
  const encrypted = Buffer.concat([cipher.update(paddedRecord), cipher.final()])
  const authTag = cipher.getAuthTag()

  const header = Buffer.alloc(16 + 4 + 1 + asPublic.length)
  salt.copy(header, 0)
  header.writeUInt32BE(DEFAULT_RECORD_SIZE, 16)
  header.writeUInt8(asPublic.length, 20)
  asPublic.copy(header, 21)

  return {
    body: Buffer.concat([header, encrypted, authTag]),
    salt,
    serverPublicKey: asPublic,
  }
}

/**
 * Send one encrypted Web Push notification to a browser subscription endpoint.
 * @param {{
 *   subscription: { endpoint: string, keys: { p256dh: string, auth: string } },
 *   payload: Record<string, unknown>,
 *   vapid: { publicKey: string, privateKeyPem: string, subject: string },
 *   fetchImpl?: typeof fetch,
 *   timeoutMs?: number,
 * }} opts
 * @returns {Promise<{ ok: boolean, status: number, expired: boolean, error?: string }>}
 */
export async function sendWebPushNotification({
  subscription,
  payload,
  vapid,
  fetchImpl = globalThis.fetch,
  timeoutMs = 10_000,
}) {
  const { body } = encryptWebPushPayload(subscription.keys, JSON.stringify(payload))
  const authorization = buildVapidAuthHeader({ endpoint: subscription.endpoint, vapid })
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  try {
    const res = await fetchImpl(subscription.endpoint, {
      method: 'POST',
      headers: {
        Authorization: authorization,
        'Content-Encoding': 'aes128gcm',
        'Content-Type': 'application/octet-stream',
        TTL: '86400',
        Urgency: 'high',
      },
      body,
      signal: controller.signal,
    })
    const expired = res.status === 404 || res.status === 410
    if (res.ok) {
      return { ok: true, status: res.status, expired: false }
    }
    let detail = ''
    try {
      detail = (await res.text()).slice(0, 200)
    } catch {
      // Ignore body read error
    }
    return {
      ok: false,
      status: res.status,
      expired,
      error: `HTTP ${res.status}${detail ? `: ${detail}` : ''}`,
    }
  } catch (err) {
    return {
      ok: false,
      status: 0,
      expired: false,
      error: err instanceof Error ? err.message : String(err),
    }
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Convert an uncompressed 65-byte base64url VAPID public key into a Node KeyObject (for verification/tests).
 * @param {string} publicKeyB64Url
 */
export function importVapidPublicKey(publicKeyB64Url) {
  const raw = fromBase64Url(publicKeyB64Url)
  if (raw.length !== 65 || raw[0] !== 0x04) {
    throw new Error('Invalid VAPID public key')
  }
  return createPublicKey({
    key: {
      kty: 'EC',
      crv: 'P-256',
      x: toBase64Url(raw.subarray(1, 33)),
      y: toBase64Url(raw.subarray(33, 65)),
    },
    format: 'jwk',
  })
}
