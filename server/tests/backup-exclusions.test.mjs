import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const SCRIPT_PATH = path.resolve(
  new URL('../scripts/backup-cu.sh', import.meta.url).pathname,
)

function createTestFixture(baseDir) {
  const dataDir = path.join(baseDir, 'data')
  const sshDir = path.join(dataDir, 'ssh')
  fs.mkdirSync(sshDir, { recursive: true })

  // Secrets that MUST be excluded from backups
  fs.writeFileSync(path.join(baseDir, '.env'), 'DEEPSEEK_API_KEY=sk-test-secret\n')
  fs.writeFileSync(path.join(dataDir, '.env.local'), 'DSH_API_TOKEN=secret\n')
  fs.writeFileSync(
    path.join(sshDir, 'id_ed25519'),
    '-----BEGIN OPENSSH PRIVATE KEY-----\nfake-key-material\n-----END OPENSSH PRIVATE KEY-----\n',
  )
  fs.writeFileSync(
    path.join(sshDir, 'custom_deploy_secret'),
    '-----BEGIN RSA PRIVATE KEY-----\nfake-rsa-material\n-----END RSA PRIVATE KEY-----\n',
  )
  fs.writeFileSync(path.join(dataDir, 'tls.key'), 'private-tls-key\n')
  fs.writeFileSync(path.join(dataDir, 'cert.pem'), 'pem-material\n')

  // Safe config & runtime state that MUST be preserved
  fs.writeFileSync(path.join(sshDir, 'config'), 'Host github.com\n  IdentityFile ~/.ssh/id_ed25519\n')
  fs.writeFileSync(path.join(sshDir, 'known_hosts'), 'github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI\n')
  fs.writeFileSync(path.join(dataDir, 'gitconfig'), '[user]\n  name = DSH Agent\n')

  // Real WAL-mode SQLite DB
  execFileSync('python3', [
    '-c',
    [
      'import sqlite3, sys',
      'conn = sqlite3.connect(sys.argv[1])',
      'conn.execute("PRAGMA journal_mode=WAL")',
      'conn.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT)")',
      'conn.execute("INSERT INTO items (label) VALUES (\'ok\')")',
      'conn.commit()',
      'conn.close()',
    ].join('; '),
    path.join(dataDir, 'session-query.sqlite'),
  ])
}

test('backup-cu.sh excludes private keys and .env while preserving safe ssh/git config and SQLite DB', () => {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-backup-test-'))
  try {
    const remoteDir = path.join(tmpRoot, 'dsh-server')
    const backupDir = path.join(tmpRoot, 'backups')
    fs.mkdirSync(remoteDir, { recursive: true })
    createTestFixture(remoteDir)

    const env = {
      ...process.env,
      DSH_REMOTE_DIR: remoteDir,
      DSH_BACKUP_DIR: backupDir,
    }

    const out = execFileSync('bash', [SCRIPT_PATH, '--local', '--retain-days', '7'], {
      env,
      encoding: 'utf8',
    })
    assert.match(out, /remote archive ready:/)

    const archives = fs.readdirSync(backupDir).filter((name) => name.endsWith('.tar.gz'))
    assert.equal(archives.length, 1)
    const archivePath = path.join(backupDir, archives[0])

    // List archive members and confirm secrets are absent while safe files exist
    const listing = execFileSync('tar', ['-tzf', archivePath], { encoding: 'utf8' })
      .split('\n')
      .map((line) => line.replace(/^\.\//, ''))
      .filter(Boolean)

    assert.ok(listing.includes('data/gitconfig'), 'gitconfig must be preserved')
    assert.ok(listing.includes('data/ssh/config'), 'ssh/config must be preserved')
    assert.ok(listing.includes('data/ssh/known_hosts'), 'ssh/known_hosts must be preserved')
    assert.ok(listing.includes('data/session-query.sqlite'), 'SQLite DB must be preserved')

    for (const forbidden of [
      '.env',
      'data/.env.local',
      'data/ssh/id_ed25519',
      'data/ssh/custom_deploy_secret',
      'data/tls.key',
      'data/cert.pem',
    ]) {
      assert.ok(!listing.includes(forbidden), `secret ${forbidden} must NOT be archived`)
    }

    // Verify passes on clean archive
    const verifyOut = execFileSync('bash', [SCRIPT_PATH, '--local', '--verify', archivePath], {
      env,
      encoding: 'utf8',
    })
    assert.match(verifyOut, /verification PASSED \(1 SQLite database\(s\) verified, 0 secrets archived\)/)

    // Reverse check: a tampered archive containing a private key MUST fail --verify
    const tamperDir = path.join(tmpRoot, 'tamper')
    fs.mkdirSync(path.join(tamperDir, 'data', 'ssh'), { recursive: true })
    fs.writeFileSync(
      path.join(tamperDir, 'data', 'ssh', 'leaked'),
      '-----BEGIN OPENSSH PRIVATE KEY-----\nbad\n-----END OPENSSH PRIVATE KEY-----\n',
    )
    const badArchive = path.join(backupDir, 'bad-secret.tar.gz')
    execFileSync('tar', ['-C', tamperDir, '-czf', badArchive, '.'])

    assert.throws(
      () =>
        execFileSync('bash', [SCRIPT_PATH, '--local', '--verify', badArchive], {
          env,
          encoding: 'utf8',
          stdio: 'pipe',
        }),
      /unexpectedly contains secret/,
    )
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true })
  }
})
