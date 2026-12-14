import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { createRequire } from 'node:module'

const here = dirname(fileURLToPath(import.meta.url))
const serverRoot = resolve(here, '..')
const repoRoot = resolve(serverRoot, '../..')
const requireFromCli = createRequire(join(repoRoot, 'apps/cli/package.json'))
const yaml = requireFromCli('js-yaml')

const JS_TAG_SCHEMA = yaml.DEFAULT_SCHEMA.extend([
  new yaml.Type('tag:yaml.org,2002:js', {
    kind: 'scalar',
    construct: (data) => ({ __jsExpr: String(data) }),
  }),
])

function loadPatchYaml(relPath) {
  const raw = readFileSync(join(serverRoot, relPath), 'utf8')
  return yaml.load(raw, { schema: JS_TAG_SCHEMA })
}

test('im-connector.patch.yml is valid YAML, pure Host-only, and strictly excludes im-connector-ui', () => {
  const doc = loadPatchYaml('profile/im-connector.patch.yml')
  assert.ok(Array.isArray(doc) && doc.length === 1, 'expected single top-level insert block')
  const rows = doc[0].insert
  assert.ok(Array.isArray(rows) && rows.length >= 7, 'expected pure-Host IM rows')

  const byId = new Map(rows.map((r) => [r.id, r]))
  for (const required of [
    'im-http',
    'im-core',
    'im-markdown',
    'im',
    'im-session-commands',
    'im-connector',
    'im-connector-lark',
  ]) {
    assert.ok(byId.has(required), `missing required Host IM row: ${required}`)
  }

  for (const isolatedId of ['im-http', 'im-core', 'im', 'im-connector', 'im-connector-lark']) {
    assert.equal(
      byId.get(isolatedId)?.isolate?.http,
      'im',
      `${isolatedId} must isolate http under realm "im"`,
    )
  }

  for (const row of rows) {
    assert.notEqual(row.id, 'im-connector-ui', 'im-connector-ui MUST NOT be mounted')
    assert.ok(
      !String(row.name ?? '').includes('client-ui-'),
      `browser UI plugin MUST NOT be present in pure-Host IM overlay: ${row.name}`,
    )
  }
})

test('im-connector overlay is strictly opt-in and absent from default api-server.patch.yml', () => {
  const baseRaw = readFileSync(join(serverRoot, 'profile/api-server.patch.yml'), 'utf8')
  assert.ok(
    !baseRaw.includes('dsh-im-connector') && !baseRaw.includes('im-connector.patch.yml'),
    'api-server.patch.yml must not enable IM connector by default',
  )

  const entrypointRaw = readFileSync(join(serverRoot, 'entrypoint.sh'), 'utf8')
  assert.ok(
    entrypointRaw.includes('DSH_EXTRA_PATCHES'),
    'entrypoint.sh must wire opt-in DSH_EXTRA_PATCHES flags',
  )
})

test('init-profile.mjs links optional IM packages only when DSH_EXTRA_PATCHES enables im-connector.patch.yml', () => {
  const initScript = join(serverRoot, 'profile/init-profile.mjs')
  const tmpHomeOff = mkdtempSync(join(tmpdir(), 'dsh-init-im-off-'))
  const tmpHomeOn = mkdtempSync(join(tmpdir(), 'dsh-init-im-on-'))

  try {
    execFileSync(process.execPath, [initScript, 'api-server'], {
      env: { ...process.env, DSH_HOME: tmpHomeOff, DSH_EXTRA_PATCHES: '' },
    })
    assert.equal(
      existsSync(join(tmpHomeOff, 'profiles/api-server/node_modules/@deepseek-ai/dsh-im-connector')),
      false,
      'default profile init must not symlink optional IM packages',
    )
    assert.equal(
      existsSync(
        join(tmpHomeOff, 'profiles/api-server/node_modules/@deepseek-ai/dsh-experimental-worktree'),
      ),
      true,
      'default profile init must symlink worktree Host package',
    )

    execFileSync(process.execPath, [initScript, 'api-server'], {
      env: {
        ...process.env,
        DSH_HOME: tmpHomeOn,
        DSH_EXTRA_PATCHES: '/app/dsh-stack/server/profile/im-connector.patch.yml',
      },
    })
    assert.equal(
      existsSync(join(tmpHomeOn, 'profiles/api-server/node_modules/@deepseek-ai/dsh-im-connector')),
      true,
      'opt-in IM overlay must symlink @deepseek-ai/dsh-im-connector',
    )
    assert.equal(
      existsSync(join(tmpHomeOn, 'profiles/api-server/node_modules/@deepseek-ai/dsh-im-connector-lark')),
      true,
      'opt-in IM overlay must symlink @deepseek-ai/dsh-im-connector-lark',
    )
    assert.equal(
      existsSync(join(tmpHomeOn, 'profiles/api-server/node_modules/@deepseek-ai/cordis-plugin-im-core')),
      true,
      'opt-in IM overlay must symlink @deepseek-ai/cordis-plugin-im-core',
    )
  } finally {
    rmSync(tmpHomeOff, { recursive: true, force: true })
    rmSync(tmpHomeOn, { recursive: true, force: true })
  }
})
