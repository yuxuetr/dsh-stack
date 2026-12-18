import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'

const profileDir = resolve(new URL('../profile', import.meta.url).pathname)
const initProfilePath = join(profileDir, 'init-profile.mjs')

test('lsp.patch.yml configures rust, typescript, and python servers without browser UI packages', () => {
  const yaml = readFileSync(join(profileDir, 'lsp.patch.yml'), 'utf8')
  assert.match(yaml, /@deepseek-ai\/dsh-lsp/)
  assert.match(yaml, /@deepseek-ai\/dsh-lsp-stdio/)
  assert.match(yaml, /@deepseek-ai\/dsh-tool-lsp/)
  assert.match(yaml, /rust-analyzer/)
  assert.match(yaml, /typescript-language-server/)
  assert.match(yaml, /pyright-langserver/)
  assert.equal(yaml.includes('client-ui-'), false, 'lsp overlay must remain pure Host-only')
})

test('browser-use.patch.yml configures headless chromium Playwright MCP with !!js executablePath', () => {
  const yaml = readFileSync(join(profileDir, 'browser-use.patch.yml'), 'utf8')
  assert.match(yaml, /@deepseek-ai\/dsh-browser-use/)
  assert.match(yaml, /@deepseek-ai\/dsh-experimental-browser-use-playwright-mcp/)
  assert.match(yaml, /mode:\s*launch/)
  assert.match(yaml, /headless:\s*true/)
  assert.match(yaml, /!!js\s+process\.env\.DSH_CHROMIUM_PATH/)
  assert.equal(yaml.includes('client-ui-'), false, 'browser overlay must remain pure Host-only')
})

test('init-profile.mjs conditionally links LSP and Browser packages based on env flags', () => {
  const homeOff = mkdtempSync(join(tmpdir(), 'dsh-workstation-off-'))
  const homeOn = mkdtempSync(join(tmpdir(), 'dsh-workstation-on-'))
  try {
    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOff, DSH_ENABLE_LSP: '0', DSH_ENABLE_BROWSER: '0', DSH_EXTRA_PATCHES: '' },
    })
    const offMods = join(homeOff, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(offMods, 'dsh-lsp')), false)
    assert.equal(existsSync(join(offMods, 'dsh-browser-use')), false)

    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOn, DSH_ENABLE_LSP: '1', DSH_ENABLE_BROWSER: '1', DSH_EXTRA_PATCHES: '' },
    })
    const onMods = join(homeOn, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(onMods, 'dsh-lsp')), true)
    assert.equal(existsSync(join(onMods, 'dsh-lsp-stdio')), true)
    assert.equal(existsSync(join(onMods, 'dsh-tool-lsp')), true)
    assert.equal(existsSync(join(onMods, 'dsh-browser-use')), true)
    assert.equal(existsSync(join(onMods, 'dsh-experimental-browser-use-runtime')), true)
    assert.equal(existsSync(join(onMods, 'dsh-experimental-browser-use-playwright-mcp')), true)
  } finally {
    rmSync(homeOff, { recursive: true, force: true })
    rmSync(homeOn, { recursive: true, force: true })
  }
})

test('forge.patch.yml mounts GitHub, self-managed GitLab, forge-session, and Host-only forge-panel', () => {
  const yaml = readFileSync(join(profileDir, 'forge.patch.yml'), 'utf8')
  assert.match(yaml, /@deepseek-ai\/dsh-experimental-forge\b/)
  assert.match(yaml, /@deepseek-ai\/dsh-experimental-forge-github\b/)
  assert.match(yaml, /@deepseek-ai\/dsh-forge-gitlab\b/)
  assert.match(yaml, /@deepseek-ai\/dsh-experimental-forge-session\b/)
  assert.match(yaml, /@deepseek-ai\/dsh-experimental-client-ui-forge\b/)
  assert.match(yaml, /!!js\s+\(process\.env\.DSH_FORGE_GITHUB_HOSTS/)
  assert.match(yaml, /!!js\s+\(process\.env\.DSH_FORGE_GITLAB_HOSTS/)
  assert.equal(yaml.includes('/client'), false, 'forge overlay must mount only the Host Remote entrypoint')
})

test('init-profile.mjs conditionally links Forge Host packages when DSH_ENABLE_FORGE=1', () => {
  const homeOff = mkdtempSync(join(tmpdir(), 'dsh-forge-off-'))
  const homeOn = mkdtempSync(join(tmpdir(), 'dsh-forge-on-'))
  try {
    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOff, DSH_ENABLE_FORGE: '0', DSH_EXTRA_PATCHES: '' },
    })
    const offMods = join(homeOff, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(offMods, 'dsh-experimental-forge')), false)
    assert.equal(existsSync(join(offMods, 'dsh-forge-gitlab')), false)

    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOn, DSH_ENABLE_FORGE: '1', DSH_EXTRA_PATCHES: '' },
    })
    const onMods = join(homeOn, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(onMods, 'dsh-experimental-forge')), true)
    assert.equal(existsSync(join(onMods, 'dsh-experimental-forge-github')), true)
    assert.equal(existsSync(join(onMods, 'dsh-forge-gitlab')), true)
    assert.equal(existsSync(join(onMods, 'dsh-experimental-forge-session')), true)
    assert.equal(existsSync(join(onMods, 'dsh-experimental-client-ui-forge')), true)
  } finally {
    rmSync(homeOff, { recursive: true, force: true })
    rmSync(homeOn, { recursive: true, force: true })
  }
})

test('docker-compose.yml and Dockerfile expose persistent Forge CLI & CA env vars for docker exec', () => {
  const serverDir = resolve(profileDir, '..')
  const compose = readFileSync(join(serverDir, 'docker-compose.yml'), 'utf8')
  const dockerfile = readFileSync(join(serverDir, 'Dockerfile'), 'utf8')
  for (const key of ['GH_CONFIG_DIR', 'GLAB_CONFIG_DIR', 'SSL_CERT_FILE', 'GIT_SSL_CAINFO', 'NODE_EXTRA_CA_CERTS']) {
    assert.match(compose, new RegExp(`\\b${key}:\\s*/var/lib/dsh/`), `docker-compose.yml must export ${key}`)
    assert.match(dockerfile, new RegExp(`\\b${key}=/var/lib/dsh/`), `Dockerfile must export ${key}`)
  }
})
