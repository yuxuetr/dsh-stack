import test from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import {
  buildGitCloneArgs,
  redactGitUrl,
  runWorkspaceClone,
  validateWorkspaceCloneRequest,
} from '../profile/plugins/api-server-runtime/index.mjs'

test('validateWorkspaceCloneRequest accepts valid https/ssh/scp URLs and derives directoryName', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-clone-root-'))
  try {
    const sub = path.join(root, 'team')
    fs.mkdirSync(sub)

    const httpsRes = validateWorkspaceCloneRequest(
      { url: 'https://github.com/deepseek-ai/demo-repo.git', depth: 1, branch: 'main' },
      root,
    )
    assert.equal(httpsRes.ok, true)
    assert.equal(httpsRes.spec.directoryName, 'demo-repo')
    assert.equal(httpsRes.spec.targetPath, path.join(fs.realpathSync(root), 'demo-repo'))
    assert.equal(httpsRes.spec.branch, 'main')
    assert.equal(httpsRes.spec.depth, 1)

    const scpRes = validateWorkspaceCloneRequest(
      { url: 'git@github.com:org/sample-project.git', parentDir: sub, directoryName: 'custom_dir' },
      root,
    )
    assert.equal(scpRes.ok, true)
    assert.equal(scpRes.spec.directoryName, 'custom_dir')
    assert.equal(scpRes.spec.targetPath, path.join(fs.realpathSync(sub), 'custom_dir'))

    const args = buildGitCloneArgs(httpsRes.spec)
    assert.ok(args.includes('core.hooksPath=/dev/null'))
    assert.ok(args.includes('protocol.file.allow=never'))
    assert.ok(args.includes('protocol.ext.allow=never'))
    assert.equal(args[args.length - 3], '--')
    assert.equal(args[args.length - 2], 'https://github.com/deepseek-ai/demo-repo.git')
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
})

test('validateWorkspaceCloneRequest blocks traversal, disallowed protocols, option injection, and collisions', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-clone-sec-'))
  try {
    fs.mkdirSync(path.join(root, 'existing'))

    // Disallowed protocols & option injection
    for (const badUrl of [
      'file:///etc/passwd',
      'ext::sh -c id',
      '--upload-pack=evil https://github.com/a/b.git',
      '-u/tmp/x',
      'https://github.com/a/b.git\n--evil',
      'git@github.com:org/../../etc/passwd',
    ]) {
      const res = validateWorkspaceCloneRequest({ url: badUrl }, root)
      assert.equal(res.ok, false, `expected bad url to fail: ${badUrl}`)
      assert.equal(res.status, 400)
    }

    // Parent escaping workspace root
    const escapeParent = validateWorkspaceCloneRequest(
      { url: 'https://github.com/org/repo.git', parentDir: '/tmp' },
      root,
    )
    assert.equal(escapeParent.ok, false)
    assert.equal(escapeParent.status, 400)

    // Directory name traversal or option prefix
    for (const badName of ['../escape', 'a/b', '-rf', '..', '.']) {
      const res = validateWorkspaceCloneRequest(
        { url: 'https://github.com/org/repo.git', directoryName: badName },
        root,
      )
      assert.equal(res.ok, false, `expected bad directoryName to fail: ${badName}`)
      assert.equal(res.status, 400)
    }

    // Bad branch name
    const badBranch = validateWorkspaceCloneRequest(
      { url: 'https://github.com/org/repo.git', branch: '--evil' },
      root,
    )
    assert.equal(badBranch.ok, false)
    assert.equal(badBranch.status, 400)

    // Existing target collision returns 409
    const collision = validateWorkspaceCloneRequest(
      { url: 'https://github.com/org/repo.git', directoryName: 'existing' },
      root,
    )
    assert.equal(collision.ok, false)
    assert.equal(collision.status, 409)
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
})

test('redactGitUrl strips embedded credentials and runWorkspaceClone cleans up partial dir on error', async () => {
  assert.equal(
    redactGitUrl('https://alice:super-secret-token@github.com/org/repo.git'),
    'https://***@github.com/org/repo.git',
  )
  assert.equal(
    redactGitUrl('git@github.com:org/repo.git'),
    'git@github.com:org/repo.git',
  )

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-clone-run-'))
  try {
    const valid = validateWorkspaceCloneRequest(
      { url: 'https://user:s3cr3t@github.com/org/private.git', directoryName: 'priv' },
      root,
    )
    assert.equal(valid.ok, true)

    const failed = await runWorkspaceClone(valid.spec, new AbortController().signal, {
      execGit: (_cmd, _args, _opts, cb) => {
        fs.mkdirSync(valid.spec.targetPath, { recursive: true })
        cb(new Error('clone failed'), '', 'fatal: repository https://user:s3cr3t@github.com/org/private.git not found')
      },
    })
    assert.equal(failed.ok, false)
    assert.equal(failed.status, 502)
    assert.ok(!failed.error.includes('s3cr3t'), 'secret password must be redacted from error output')
    assert.equal(fs.existsSync(valid.spec.targetPath), false, 'partial target dir must be cleaned up on failure')
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
})
