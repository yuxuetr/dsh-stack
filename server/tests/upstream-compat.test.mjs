import assert from 'node:assert/strict'
import test from 'node:test'

import {
  indexWorkspacePackages,
  runCompatibilityAudit,
  splitPackageSpecifier,
  validatePatchFiles,
} from '../../scripts/verify-upstream-compat.mjs'

test('splitPackageSpecifier parses scoped and subpath specifiers accurately', () => {
  assert.deepEqual(splitPackageSpecifier('@deepseek-ai/dsh-web-app/startup'), {
    pkgName: '@deepseek-ai/dsh-web-app',
    subpath: './startup',
  })
  assert.deepEqual(splitPackageSpecifier('@deepseek-ai/dsh-workspace'), {
    pkgName: '@deepseek-ai/dsh-workspace',
    subpath: null,
  })
})

test('runCompatibilityAudit passes against the live upstream workspace', () => {
  const result = runCompatibilityAudit({ checkGit: true })
  assert.equal(result.ok, true, `unexpected errors: ${result.errors.join('\n')}`)
  assert.ok(result.upstreamPackageCount > 50, 'expected indexed upstream packages')
  assert.ok(result.checkedSpecifiers >= 20, 'expected checked plugin specifiers')
})

test('validatePatchFiles rejects missing packages, bad subpath exports, and forbidden browser UIs', () => {
  const pkgIndex = indexWorkspacePackages(new URL('../../..', import.meta.url).pathname)

  const syntheticBrokenPatch = `
- insert:
    - id: bad-missing
      name: '@deepseek-ai/dsh-nonexistent-package-xyz'
    - id: bad-subpath
      name: '@deepseek-ai/dsh-web-app/nonexistent-subpath'
    - id: bad-browser-ui
      name: '@deepseek-ai/dsh-client-ui-chat'
    - id: bad-client-subpath
      name: '@deepseek-ai/dsh-client-ui-im-connector/client'
    - id: bad-forbidden
      name: '@deepseek-ai/dsh-web-runtime'
`

  const res = validatePatchFiles(
    [{ file: 'synthetic.patch.yml', content: syntheticBrokenPatch }],
    pkgIndex,
  )
  assert.equal(res.errors.length, 5, `expected 5 failures, got: ${res.errors.join('\n')}`)
  assert.ok(res.errors.some((e) => e.includes('dsh-nonexistent-package-xyz')))
  assert.ok(res.errors.some((e) => e.includes('./nonexistent-subpath')))
  assert.ok(res.errors.some((e) => e.includes('disallowed client-ui package')))
  assert.ok(res.errors.some((e) => e.includes('forbidden browser ./client entrypoint')))
  assert.ok(res.errors.some((e) => e.includes('forbidden browser-only package')))
})
