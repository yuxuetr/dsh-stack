import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import { MIME_TYPES, resolveStaticTarget } from '../profile/plugins/api-server-runtime/index.mjs'

const HERE = dirname(fileURLToPath(import.meta.url))
const PWA_DIR = resolve(HERE, '../../client/apps/dsh-app/assets/pwa')

test('manifest.webmanifest is valid standalone PWA JSON with required icons', () => {
  const raw = readFileSync(join(PWA_DIR, 'manifest.webmanifest'), 'utf8')
  const manifest = JSON.parse(raw)
  assert.equal(manifest.display, 'standalone')
  assert.equal(manifest.start_url, '/')
  assert.equal(manifest.scope, '/')
  assert.ok(typeof manifest.name === 'string' && manifest.name.length > 0)
  assert.ok(typeof manifest.short_name === 'string' && manifest.short_name.length > 0)
  assert.ok(Array.isArray(manifest.icons) && manifest.icons.length >= 2)
  assert.ok(manifest.icons.some((icon) => icon.sizes === '192x192' && icon.type === 'image/png'))
  assert.ok(manifest.icons.some((icon) => icon.sizes === '512x512' && icon.type === 'image/png'))
})

test('resolveStaticTarget serves manifest.webmanifest and sw.js with no-cache and bypasses /api and /auth', () => {
  const root = mkdtempSync(join(tmpdir(), 'dsh-pwa-test-'))
  try {
    mkdirSync(join(root, 'assets'), { recursive: true })
    mkdirSync(join(root, 'icons'), { recursive: true })
    writeFileSync(join(root, 'index.html'), '<!doctype html><html></html>')
    writeFileSync(join(root, 'manifest.webmanifest'), '{}')
    writeFileSync(join(root, 'sw.js'), 'self.addEventListener("install", () => {})')
    writeFileSync(join(root, 'assets', 'app-abc123.wasm'), 'wasm')
    writeFileSync(join(root, 'icons', 'icon-192.png'), 'png')

    assert.equal(MIME_TYPES['.webmanifest'], 'application/manifest+json; charset=utf-8')

    const manifestTarget = resolveStaticTarget(root, '/manifest.webmanifest')
    assert.equal(manifestTarget.kind, 'file')
    assert.equal(manifestTarget.cacheControl, 'no-cache')

    const swTarget = resolveStaticTarget(root, '/sw.js')
    assert.equal(swTarget.kind, 'file')
    assert.equal(swTarget.cacheControl, 'no-cache')
    assert.equal(swTarget.isServiceWorker, true)

    const wasmTarget = resolveStaticTarget(root, '/assets/app-abc123.wasm')
    assert.equal(wasmTarget.kind, 'file')
    assert.equal(wasmTarget.cacheControl, 'public, max-age=31536000, immutable')

    assert.equal(resolveStaticTarget(root, '/api/remote.mux').kind, 'not-found')
    assert.equal(resolveStaticTarget(root, '/api/changes.summary').kind, 'not-found')
    assert.equal(resolveStaticTarget(root, '/auth/status').kind, 'not-found')
    assert.equal(resolveStaticTarget(root, '/auth/session').kind, 'not-found')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('sw.js strictly bypasses /api/*, /auth/*, /healthz, and non-GET requests', () => {
  const swSource = readFileSync(join(PWA_DIR, 'sw.js'), 'utf8')
  assert.ok(swSource.includes("request.method !== 'GET'"))
  assert.ok(swSource.includes("path.startsWith('/api/')"))
  assert.ok(swSource.includes("path.startsWith('/auth/')"))
  assert.ok(swSource.includes("path === '/healthz'"))
  assert.ok(!swSource.includes('eval('))
  assert.ok(!swSource.includes('<script'))
})
