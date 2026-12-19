/**
 * Minimal, zero-dependency RFC 6455 WebSocket framing, server upgrade acceptance, and HTTP(S)
 * client upgrade helper shared by the `desktop-bridge` server plugin and `desktop-bridge-agent`.
 *
 * Avoids external npm dependencies (like `ws`, which is not hoisted under pnpm strict layout)
 * while supporting custom `Authorization: Bearer` headers on outbound TLS upgrades and in-memory
 * `Duplex` streams for deterministic sandboxed unit testing.
 */
import { createHash, randomBytes } from 'node:crypto'
import { EventEmitter } from 'node:events'
import http from 'node:http'
import https from 'node:https'

const WS_MAGIC_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
export const DEFAULT_MAX_WS_PAYLOAD_BYTES = 32 * 1024 * 1024

export const WS_OPCODE_CONT = 0x0
export const WS_OPCODE_TEXT = 0x1
export const WS_OPCODE_BINARY = 0x2
export const WS_OPCODE_CLOSE = 0x8
export const WS_OPCODE_PING = 0x9
export const WS_OPCODE_PONG = 0xa

/**
 * Compute RFC 6455 `Sec-WebSocket-Accept` digest for one client key.
 * @param {string} secWebSocketKey
 * @returns {string}
 */
export function computeAcceptKey(secWebSocketKey) {
  return createHash('sha1').update(`${secWebSocketKey}${WS_MAGIC_GUID}`, 'utf8').digest('base64')
}

/**
 * Encode one RFC 6455 frame. Client->server frames MUST set `mask = true`.
 * @param {number} opcode
 * @param {Buffer} payload
 * @param {boolean} mask
 * @returns {Buffer}
 */
export function encodeWsFrame(opcode, payload, mask) {
  const len = payload.length
  let headerLen = 2
  if (len >= 126 && len <= 0xffff) headerLen += 2
  else if (len > 0xffff) headerLen += 8
  if (mask) headerLen += 4

  const frame = Buffer.allocUnsafe(headerLen + len)
  frame[0] = 0x80 | (opcode & 0x0f)
  let offset = 2
  if (len < 126) {
    frame[1] = (mask ? 0x80 : 0) | len
  } else if (len <= 0xffff) {
    frame[1] = (mask ? 0x80 : 0) | 126
    frame.writeUInt16BE(len, 2)
    offset = 4
  } else {
    frame[1] = (mask ? 0x80 : 0) | 127
    frame.writeBigUInt64BE(BigInt(len), 2)
    offset = 10
  }

  if (mask) {
    const maskKey = randomBytes(4)
    maskKey.copy(frame, offset)
    offset += 4
    for (let i = 0; i < len; i += 1) {
      frame[offset + i] = payload[i] ^ maskKey[i & 3]
    }
  } else {
    payload.copy(frame, offset)
  }
  return frame
}

/**
 * Stateful incremental RFC 6455 frame parser handling arbitrary TCP chunk boundaries,
 * continuation fragmentation, masking, control frames, and payload length limits.
 */
export class WsFrameParser {
  /** @param {{ maxPayloadBytes?: number }} [opts] */
  constructor(opts = {}) {
    this.maxPayloadBytes = opts.maxPayloadBytes ?? DEFAULT_MAX_WS_PAYLOAD_BYTES
    this.buffer = Buffer.alloc(0)
    /** @type {number | null} */
    this.fragOpcode = null
    /** @type {Buffer[]} */
    this.fragChunks = []
    this.fragBytes = 0
  }

  /**
   * Feed raw socket bytes and emit complete decoded frames.
   * @param {Buffer} chunk
   * @returns {{ ok: true, frames: Array<{ opcode: number, payload: Buffer }> } | { ok: false, code: number, reason: string }}
   */
  push(chunk) {
    if (chunk.length > 0) {
      this.buffer = this.buffer.length === 0 ? chunk : Buffer.concat([this.buffer, chunk])
    }
    const frames = []

    while (this.buffer.length >= 2) {
      const b0 = this.buffer[0]
      const b1 = this.buffer[1]
      const fin = (b0 & 0x80) !== 0
      const opcode = b0 & 0x0f
      const masked = (b1 & 0x80) !== 0
      let payloadLen = b1 & 0x7f
      let offset = 2

      if (payloadLen === 126) {
        if (this.buffer.length < 4) break
        payloadLen = this.buffer.readUInt16BE(2)
        offset = 4
      } else if (payloadLen === 127) {
        if (this.buffer.length < 10) break
        const bigLen = this.buffer.readBigUInt64BE(2)
        if (bigLen > BigInt(this.maxPayloadBytes)) {
          return { ok: false, code: 1009, reason: 'Frame exceeds maximum payload size.' }
        }
        payloadLen = Number(bigLen)
        offset = 10
      }

      if (payloadLen > this.maxPayloadBytes) {
        return { ok: false, code: 1009, reason: 'Frame exceeds maximum payload size.' }
      }

      const maskBytes = masked ? 4 : 0
      const totalLen = offset + maskBytes + payloadLen
      if (this.buffer.length < totalLen) break

      let payload = Buffer.allocUnsafe(payloadLen)
      if (masked) {
        const m0 = this.buffer[offset]
        const m1 = this.buffer[offset + 1]
        const m2 = this.buffer[offset + 2]
        const m3 = this.buffer[offset + 3]
        const maskArr = [m0, m1, m2, m3]
        const dataStart = offset + 4
        for (let i = 0; i < payloadLen; i += 1) {
          payload[i] = this.buffer[dataStart + i] ^ maskArr[i & 3]
        }
      } else {
        this.buffer.copy(payload, 0, offset, offset + payloadLen)
      }
      this.buffer = this.buffer.subarray(totalLen)

      // Control frames (ping / pong / close) may appear between data fragments and cannot be fragmented.
      if (opcode >= 0x8) {
        if (!fin || payloadLen > 125) {
          return { ok: false, code: 1002, reason: 'Invalid control frame.' }
        }
        frames.push({ opcode, payload })
        continue
      }

      if (opcode === WS_OPCODE_CONT) {
        if (this.fragOpcode === null) {
          return { ok: false, code: 1002, reason: 'Unexpected continuation frame.' }
        }
        this.fragBytes += payload.length
        if (this.fragBytes > this.maxPayloadBytes) {
          return { ok: false, code: 1009, reason: 'Fragmented message exceeds maximum payload size.' }
        }
        this.fragChunks.push(payload)
        if (fin) {
          frames.push({ opcode: this.fragOpcode, payload: Buffer.concat(this.fragChunks) })
          this.fragOpcode = null
          this.fragChunks = []
          this.fragBytes = 0
        }
      } else if (opcode === WS_OPCODE_TEXT || opcode === WS_OPCODE_BINARY) {
        if (this.fragOpcode !== null) {
          return { ok: false, code: 1002, reason: 'Interleaved non-control frame during fragmentation.' }
        }
        if (fin) {
          frames.push({ opcode, payload })
        } else {
          this.fragOpcode = opcode
          this.fragChunks = [payload]
          this.fragBytes = payload.length
        }
      } else {
        return { ok: false, code: 1002, reason: `Unsupported WebSocket opcode 0x${opcode.toString(16)}.` }
      }
    }

    return { ok: true, frames }
  }
}

/**
 * Bidirectional WebSocket connection over any Node `Duplex` / `net.Socket`.
 */
export class WsConnection extends EventEmitter {
  /**
   * @param {import('node:stream').Duplex} socket
   * @param {{ maskOutbound?: boolean, head?: Buffer, maxPayloadBytes?: number }} [opts]
   */
  constructor(socket, opts = {}) {
    super()
    this.socket = socket
    this.maskOutbound = opts.maskOutbound === true
    this.parser = new WsFrameParser({ maxPayloadBytes: opts.maxPayloadBytes })
    this.closed = false
    this.closeSent = false

    const onData = (chunk) => {
      if (this.closed) return
      const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
      const parsed = this.parser.push(buf)
      if (!parsed.ok) {
        this.close(parsed.code, parsed.reason)
        return
      }
      for (const frame of parsed.frames) {
        if (frame.opcode === WS_OPCODE_TEXT) {
          this.emit('message', frame.payload.toString('utf8'), false)
        } else if (frame.opcode === WS_OPCODE_BINARY) {
          this.emit('message', frame.payload, true)
        } else if (frame.opcode === WS_OPCODE_PING) {
          this.sendFrame(WS_OPCODE_PONG, frame.payload)
        } else if (frame.opcode === WS_OPCODE_PONG) {
          this.emit('pong', frame.payload)
        } else if (frame.opcode === WS_OPCODE_CLOSE) {
          let code = 1000
          let reason = ''
          if (frame.payload.length >= 2) {
            code = frame.payload.readUInt16BE(0)
            reason = frame.payload.subarray(2).toString('utf8')
          }
          if (!this.closeSent) {
            this.sendCloseFrame(code, reason)
          }
          this.finishClose(code, reason)
          return
        }
      }
    }

    const onClose = () => this.finishClose(1006, 'Socket closed')
    const onError = (err) => {
      this.emit('error', err)
      this.finishClose(1006, err?.message ?? 'Socket error')
    }

    socket.on('data', onData)
    socket.once('close', onClose)
    socket.once('end', onClose)
    socket.on('error', onError)

    if (opts.head && opts.head.length > 0) {
      setImmediate(() => onData(opts.head))
    }
  }

  /** @param {number} opcode @param {Buffer} payload */
  sendFrame(opcode, payload) {
    if (this.closed || this.socket.destroyed) return false
    try {
      this.socket.write(encodeWsFrame(opcode, payload, this.maskOutbound))
      return true
    } catch {
      return false
    }
  }

  /** @param {string} text */
  sendText(text) {
    return this.sendFrame(WS_OPCODE_TEXT, Buffer.from(text, 'utf8'))
  }

  /** @param {Buffer} buf */
  sendBinary(buf) {
    return this.sendFrame(WS_OPCODE_BINARY, buf)
  }

  ping() {
    return this.sendFrame(WS_OPCODE_PING, Buffer.alloc(0))
  }

  /** @param {number} code @param {string} [reason] */
  sendCloseFrame(code = 1000, reason = '') {
    if (this.closeSent || this.socket.destroyed) return
    this.closeSent = true
    const reasonBuf = Buffer.from(reason.slice(0, 120), 'utf8')
    const payload = Buffer.allocUnsafe(2 + reasonBuf.length)
    payload.writeUInt16BE(code, 0)
    reasonBuf.copy(payload, 2)
    try {
      this.socket.write(encodeWsFrame(WS_OPCODE_CLOSE, payload, this.maskOutbound))
    } catch {
      // Ignore write failure while tearing down socket.
    }
  }

  /** @param {number} [code] @param {string} [reason] */
  close(code = 1000, reason = '') {
    if (this.closed) return
    this.sendCloseFrame(code, reason)
    this.finishClose(code, reason)
  }

  /** @param {number} code @param {string} reason */
  finishClose(code, reason) {
    if (this.closed) return
    this.closed = true
    try {
      this.socket.end()
      this.socket.destroy()
    } catch {
      // Ignore teardown errors on already-closed sockets.
    }
    this.emit('close', code, reason)
  }
}

/**
 * Accept an incoming Node HTTP Upgrade request as an RFC 6455 server WebSocket.
 * @param {import('node:http').IncomingMessage} req
 * @param {import('node:stream').Duplex} socket
 * @param {Buffer} head
 * @param {{ maxPayloadBytes?: number }} [opts]
 * @returns {WsConnection | null}
 */
export function acceptWebSocketUpgrade(req, socket, head, opts = {}) {
  const upgrade = String(req.headers.upgrade ?? '').toLowerCase()
  const key = typeof req.headers['sec-websocket-key'] === 'string'
    ? req.headers['sec-websocket-key'].trim()
    : ''
  if (upgrade !== 'websocket' || !key) {
    socket.end(
      'HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Type: text/plain\r\nContent-Length: 21\r\n\r\ninvalid websocket key',
    )
    return null
  }
  const accept = computeAcceptKey(key)
  socket.write(
    'HTTP/1.1 101 Switching Protocols\r\n'
      + 'Upgrade: websocket\r\n'
      + 'Connection: Upgrade\r\n'
      + `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
  )
  return new WsConnection(socket, {
    maskOutbound: false,
    head,
    maxPayloadBytes: opts.maxPayloadBytes,
  })
}

/**
 * Open an outbound RFC 6455 client WebSocket over HTTP or HTTPS with arbitrary headers
 * (including `Authorization: Bearer <token>` and `Host`).
 * @param {string} rawUrl
 * @param {{ headers?: Record<string, string>, timeoutMs?: number, maxPayloadBytes?: number }} [opts]
 * @returns {Promise<WsConnection>}
 */
export function connectWebSocketClient(rawUrl, opts = {}) {
  return new Promise((resolve, reject) => {
    let parsed
    try {
      parsed = new URL(rawUrl)
    } catch (err) {
      reject(new Error(`Invalid WebSocket URL: ${err instanceof Error ? err.message : String(err)}`))
      return
    }
    const isSecure = parsed.protocol === 'wss:' || parsed.protocol === 'https:'
    if (!isSecure && parsed.protocol !== 'ws:' && parsed.protocol !== 'http:') {
      reject(new Error(`Unsupported WebSocket scheme: ${parsed.protocol}`))
      return
    }
    const secKey = randomBytes(16).toString('base64')
    const expectedAccept = computeAcceptKey(secKey)
    const transport = isSecure ? https : http
    let settled = false

    const req = transport.request({
      protocol: isSecure ? 'https:' : 'http:',
      hostname: parsed.hostname,
      port: parsed.port || (isSecure ? 443 : 80),
      path: `${parsed.pathname}${parsed.search}`,
      method: 'GET',
      headers: {
        ...(opts.headers ?? {}),
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Version': '13',
        'Sec-WebSocket-Key': secKey,
      },
      timeout: opts.timeoutMs ?? 15_000,
    })

    const fail = (err) => {
      if (settled) return
      settled = true
      try {
        req.destroy()
      } catch {
        // Ignore cleanup failure.
      }
      reject(err instanceof Error ? err : new Error(String(err)))
    }

    req.once('timeout', () => fail(new Error('WebSocket upgrade timed out')))
    req.once('error', fail)
    req.once('response', (res) => {
      const chunks = []
      res.on('data', (c) => chunks.push(c))
      res.once('end', () => {
        const body = Buffer.concat(chunks).toString('utf8').slice(0, 200)
        fail(new Error(`WebSocket upgrade rejected with HTTP ${res.statusCode}${body ? `: ${body}` : ''}`))
      })
    })
    req.once('upgrade', (res, socket, head) => {
      if (settled) {
        socket.destroy()
        return
      }
      const accept = String(res.headers['sec-websocket-accept'] ?? '').trim()
      if (accept !== expectedAccept) {
        socket.destroy()
        fail(new Error('WebSocket server returned invalid Sec-WebSocket-Accept'))
        return
      }
      settled = true
      resolve(
        new WsConnection(socket, {
          maskOutbound: true,
          head,
          maxPayloadBytes: opts.maxPayloadBytes,
        }),
      )
    })
    req.end()
  })
}
