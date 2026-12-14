import test from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { collectOpsStatus } from '../profile/plugins/api-server-runtime/index.mjs'

test('collectOpsStatus reports disk, latest backup, redacted tokens, and audit with zero secret leakage', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-ops-status-'))
  try {
    const dshHome = path.join(root, 'data')
    const workspaces = path.join(root, 'workspaces')
    const backups = path.join(root, 'backups')
    fs.mkdirSync(dshHome, { recursive: true })
    fs.mkdirSync(workspaces, { recursive: true })
    fs.mkdirSync(backups, { recursive: true })

    // Write decoy secrets that MUST NEVER appear in ops status output
    fs.writeFileSync(path.join(root, '.env'), 'DEEPSEEK_API_KEY=sk-live-secret-9999\nDSH_API_TOKEN=super-secret-primary\n')
    const tokensFile = path.join(dshHome, 'auth-tokens.json')
    fs.writeFileSync(
      tokensFile,
      JSON.stringify({
        version: 1,
        tokens: [
          {
            id: 'dev-mac',
            label: 'MacBook Pro',
            sha256: 'deadbeef0123456789abcdef0123456789abcdef0123456789abcdef01234567',
            createdAt: '2026-12-14T00:00:00Z',
            revokedAt: null,
          },
          {
            id: 'dev-old',
            label: 'Old iPhone',
            sha256: 'cafebabe0123456789abcdef0123456789abcdef0123456789abcdef01234567',
            createdAt: '2026-12-10T00:00:00Z',
            revokedAt: '2026-12-13T12:00:00Z',
          },
        ],
      }),
    )

    const auditPath = path.join(dshHome, 'auth-audit.jsonl')
    fs.writeFileSync(
      auditPath,
      [
        JSON.stringify({
          ts: '2026-12-14T01:00:00Z',
          event: 'auth.bearer',
          outcome: 'allow',
          tokenId: 'dev-mac',
          method: 'GET',
          path: '/api/ops/status',
          cookieSecret: 'MUST_BE_STRIPPED',
        }),
        JSON.stringify({
          ts: '2026-12-14T01:05:00Z',
          event: 'auth.bearer',
          outcome: 'deny',
          tokenId: 'dev-old',
          method: 'POST',
          path: '/api/session/list',
        }),
      ].join('\n') + '\n',
    )

    // Write two backup archives
    const b1 = path.join(backups, 'dsh-backup-20261213-033000.tar.gz')
    const b2 = path.join(backups, 'dsh-backup-20261214-033000.tar.gz')
    fs.writeFileSync(b1, 'older')
    fs.writeFileSync(b2, 'newer-archive-bytes')
    fs.writeFileSync(`${b2}.sha256`, 'abc  dsh-backup-20261214-033000.tar.gz\n')

    const status = collectOpsStatus({
      dshHome,
      workspaceRoot: workspaces,
      backupDir: backups,
      tokensFile,
      auditLogPath: auditPath,
      env: {
        ...process.env,
        DSH_ENABLE_LSP: '1',
        DSH_ENABLE_BROWSER: '0',
        DSH_EXTRA_PATCHES: '/app/dsh-stack/server/profile/im-connector.patch.yml',
        DSH_TELEGRAM_BOT_TOKEN: '999999:SUPER_SECRET_TELEGRAM_TOKEN',
      },
    })

    assert.equal(status.readOnly, true)
    assert.ok(status.dataDisk && status.dataDisk.totalBytes > 0)
    assert.ok(status.workspacesDisk && status.workspacesDisk.totalBytes > 0)
    assert.equal(status.backups.count, 2)
    assert.equal(status.backups.latest.filename, 'dsh-backup-20261214-033000.tar.gz')
    assert.equal(status.backups.latest.hasSha256, true)

    assert.equal(status.tokens.total, 3)
    assert.equal(status.tokens.active, 2)
    assert.equal(status.tokens.revoked, 1)
    assert.equal(status.audit.recentCount, 2)
    assert.equal(status.audit.recent[0].outcome, 'deny')
    assert.equal(status.capabilities.imConnector.overlayEnabled, true)
    assert.equal(status.capabilities.imConnector.telegramConfigured, true)
    assert.equal(typeof status.capabilities.lsp.enabled, 'boolean')
    assert.equal(typeof status.capabilities.browserUse.chromiumAvailable, 'boolean')

    const serialized = JSON.stringify(status)
    for (const secret of [
      'sk-live-secret-9999',
      'super-secret-primary',
      'deadbeef0123456789',
      'cafebabe0123456789',
      'MUST_BE_STRIPPED',
      'SUPER_SECRET_TELEGRAM_TOKEN',
      'sha256',
    ]) {
      assert.ok(!serialized.includes(secret), `ops status must NOT leak ${secret}`)
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
})
