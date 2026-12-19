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

  // Runtime CA env vars point at /var/lib/dsh/certs/combined-ca.crt, which is materialized
  // by entrypoint.sh at container boot. They must appear strictly after all build-time curl
  // downloads (rustup, gh, glab, starship) so Docker builds never fail with curl(77).
  const lastDownloadCurlIdx = dockerfile.lastIndexOf('curl ')
  const healthcheckIdx = dockerfile.indexOf('HEALTHCHECK ')
  const lastBuildCurlIdx = dockerfile.slice(0, healthcheckIdx).lastIndexOf('curl ')
  assert.ok(lastBuildCurlIdx > 0 && lastDownloadCurlIdx > lastBuildCurlIdx, 'Dockerfile should contain build-time and healthcheck curl calls')
  for (const caKey of ['SSL_CERT_FILE=/var/lib/dsh/certs/combined-ca.crt', 'GIT_SSL_CAINFO=/var/lib/dsh/certs/combined-ca.crt', 'NODE_EXTRA_CA_CERTS=/var/lib/dsh/certs/combined-ca.crt']) {
    const idx = dockerfile.indexOf(caKey)
    assert.ok(idx > lastBuildCurlIdx, `${caKey} must be declared after build-time curl layers`)
  }
  assert.equal(/curl\s+[^\n]*\n?\s*\|\s*(sh|tar)\b/.test(dockerfile), false, 'Dockerfile must download via -o instead of piping curl in /bin/sh')
})

test('docker-compose.yml, Dockerfile, and entrypoint.sh configure persistent Zsh + Starship', () => {
  const serverDir = resolve(profileDir, '..')
  const compose = readFileSync(join(serverDir, 'docker-compose.yml'), 'utf8')
  const dockerfile = readFileSync(join(serverDir, 'Dockerfile'), 'utf8')
  const entrypoint = readFileSync(join(serverDir, 'entrypoint.sh'), 'utf8')

  assert.match(dockerfile, /ARG INSTALL_ZSH_STARSHIP=1/)
  assert.match(dockerfile, /ARG EZA_VERSION=/)
  assert.match(dockerfile, /zsh-autosuggestions/)
  assert.match(dockerfile, /zsh-syntax-highlighting/)
  assert.match(dockerfile, /starship-\$\{STARSHIP_ARCH\}-unknown-linux-musl\.tar\.gz/)
  assert.match(dockerfile, /eza-community\/eza\/releases\/download/)
  assert.match(dockerfile, /ZDOTDIR=\/var\/lib\/dsh\/shell/)
  assert.match(dockerfile, /STARSHIP_CONFIG=\/var\/lib\/dsh\/shell\/starship\.toml/)

  assert.match(compose, /ZDOTDIR:\s*\/var\/lib\/dsh\/shell/)
  assert.match(compose, /STARSHIP_CONFIG:\s*\/var\/lib\/dsh\/shell\/starship\.toml/)
  assert.match(compose, /COLORTERM:\s*truecolor/)

  assert.match(entrypoint, /starship init zsh/)
  assert.match(entrypoint, /eza --color=auto/)
  assert.match(entrypoint, /ls --color=auto/)
  assert.match(entrypoint, /\.zshrc\.local/)
  assert.match(entrypoint, /command -v zsh/)
})

test('sync-shell-config.sh supports --dry-run and rejects missing files cleanly', () => {
  const serverDir = resolve(profileDir, '..')
  const scriptPath = join(serverDir, 'scripts/sync-shell-config.sh')
  const tmp = mkdtempSync(join(tmpdir(), 'dsh-sync-shell-'))
  try {
    const starshipFile = join(tmp, 'starship.toml')
    const extraFile = join(tmp, 'zshrc.local')
    execFileSync('bash', ['-c', 'printf "add_newline = false\\n" > "$1" && printf "alias ll=\\"ls -la\\"\\n" > "$2"', '--', starshipFile, extraFile])
    const out = execFileSync('bash', [
      scriptPath,
      '--remote-host', 'example-host',
      '--remote-dir', '/data/dsh-server',
      '--starship', starshipFile,
      '--zshrc-local', extraFile,
      '--dry-run',
    ], { encoding: 'utf8' })
    assert.match(out, /dry-run target=example-host:\/data\/dsh-server\/data\/shell/)
    assert.match(out, /starship\.toml/)
    assert.match(out, /\.zshrc\.local/)

    assert.throws(
      () => execFileSync('bash', [scriptPath, '--starship', join(tmp, 'does-not-exist.toml'), '--dry-run'], { stdio: 'pipe' }),
      'missing starship config should fail non-zero',
    )
  } finally {
    rmSync(tmp, { recursive: true, force: true })
  }
})

test('local-agent.sh binds strictly to 127.0.0.1 and reports redacted JSON status', () => {
  const serverDir = resolve(profileDir, '..')
  const scriptPath = join(serverDir, 'scripts/local-agent.sh')
  const content = readFileSync(scriptPath, 'utf8')
  assert.match(content, /BIND_HOST="127\.0\.0\.1"/)
  assert.doesNotMatch(content, /0\.0\.0\.0/)
  assert.doesNotMatch(content, /\/Users\//)

  const helpOut = execFileSync('bash', [scriptPath, '--help'], { encoding: 'utf8' })
  assert.match(helpOut, /Usage: local-agent\.sh/)

  const tmp = mkdtempSync(join(tmpdir(), 'dsh-local-agent-test-'))
  try {
    const statusOut = execFileSync('bash', [scriptPath, 'status', '--port', '29981'], {
      encoding: 'utf8',
      env: {
        ...process.env,
        DSH_LOCAL_AGENT_DIR: tmp,
        DEEPSEEK_API_KEY: '',
      },
    })
    const parsed = JSON.parse(statusOut.trim())
    assert.equal(parsed.running, false)
    assert.equal(parsed.ready, false)
    assert.equal(parsed.port, 29981)
    assert.equal(parsed.url, 'http://127.0.0.1:29981')
    assert.equal('token' in parsed, false)
  } finally {
    rmSync(tmp, { recursive: true, force: true })
  }
})

test('experimental.patch.yml mounts pure-Host experimental capabilities and gates hook configs safely', () => {
  const yaml = readFileSync(join(profileDir, 'experimental.patch.yml'), 'utf8')
  const expectedPkgs = [
    '@deepseek-ai/dsh-session-auto-resume',
    '@deepseek-ai/dsh-session-query-sqlite',
    '@deepseek-ai/dsh-tool-session-query',
    '@deepseek-ai/dsh-hooks-claude-code',
    '@deepseek-ai/dsh-hooks-codex',
    '@deepseek-ai/dsh-workflow-ptc',
    '@deepseek-ai/dsh-tool-ralph',
    '@deepseek-ai/dsh-experimental-auto-review',
    '@deepseek-ai/dsh-experimental-translator',
    '@deepseek-ai/dsh-experimental-client-ui-cot-translation',
    '@deepseek-ai/dsh-timeline',
  ]
  for (const pkg of expectedPkgs) {
    assert.ok(yaml.includes(pkg), `experimental.patch.yml must mount ${pkg}`)
  }
  assert.match(yaml, /disabled:\s*!!js\s+"!process\.env\.DSH_CLAUDE_HOOKS_CONFIG"/)
  assert.match(yaml, /disabled:\s*!!js\s+"!process\.env\.DSH_CODEX_HOOKS_CONFIG"/)
  const nonCommentYaml = yaml
    .split(/\r?\n/)
    .filter((line) => !line.trim().startsWith('#'))
    .join('\n')
  assert.equal(nonCommentYaml.includes('/client'), false, 'experimental overlay must mount only Node Host entrypoints')
})

test('init-profile.mjs conditionally links experimental Host packages when DSH_ENABLE_EXPERIMENTAL=1', () => {
  const homeOff = mkdtempSync(join(tmpdir(), 'dsh-exp-off-'))
  const homeOn = mkdtempSync(join(tmpdir(), 'dsh-exp-on-'))
  try {
    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOff, DSH_ENABLE_EXPERIMENTAL: '0', DSH_EXTRA_PATCHES: '' },
    })
    const offMods = join(homeOff, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(offMods, 'dsh-session-auto-resume')), false)
    assert.equal(existsSync(join(offMods, 'dsh-experimental-translator')), false)
    assert.equal(existsSync(join(offMods, 'dsh-timeline')), false)

    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOn, DSH_ENABLE_EXPERIMENTAL: '1', DSH_EXTRA_PATCHES: '' },
    })
    const onMods = join(homeOn, 'profiles/api-server/node_modules/@deepseek-ai')
    for (const dir of [
      'dsh-session-auto-resume',
      'dsh-session-query-sqlite',
      'dsh-tool-session-query',
      'dsh-hooks-claude-code',
      'dsh-hooks-codex',
      'dsh-workflow-ptc',
      'dsh-tool-ralph',
      'dsh-experimental-auto-review',
      'dsh-experimental-translator',
      'dsh-experimental-client-ui-cot-translation',
      'dsh-timeline',
    ]) {
      assert.equal(existsSync(join(onMods, dir)), true, `expected ${dir} linked when DSH_ENABLE_EXPERIMENTAL=1`)
    }
  } finally {
    rmSync(homeOff, { recursive: true, force: true })
    rmSync(homeOn, { recursive: true, force: true })
  }
})

test('exec-host.patch.yml mounts pure-Host SSH exec-host stack without browser ./client entrypoints', () => {
  const yaml = readFileSync(join(profileDir, 'exec-host.patch.yml'), 'utf8')
  for (const pkg of [
    '@deepseek-ai/dsh-exec-host',
    '@deepseek-ai/dsh-exec-host-ssh-config',
    '@deepseek-ai/dsh-tool-exec-host',
    '@deepseek-ai/dsh-client-ui-exec-host',
  ]) {
    assert.ok(yaml.includes(pkg), `exec-host.patch.yml must mount ${pkg}`)
  }
  assert.match(yaml, /!!js\s+\(process\.env\.DSH_EXEC_HOST_ALLOWLIST/)
  const nonCommentYaml = yaml
    .split(/\r?\n/)
    .filter((line) => !line.trim().startsWith('#'))
    .join('\n')
  assert.equal(nonCommentYaml.includes('/client'), false, 'exec-host overlay must mount only Node Host entrypoints')
})

test('init-profile.mjs conditionally links SSH exec-host packages when DSH_ENABLE_EXEC_HOST=1', () => {
  const homeOff = mkdtempSync(join(tmpdir(), 'dsh-exechost-off-'))
  const homeOn = mkdtempSync(join(tmpdir(), 'dsh-exechost-on-'))
  try {
    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOff, DSH_ENABLE_EXEC_HOST: '0', DSH_EXTRA_PATCHES: '' },
    })
    const offMods = join(homeOff, 'profiles/api-server/node_modules/@deepseek-ai')
    assert.equal(existsSync(join(offMods, 'dsh-exec-host')), false)
    assert.equal(existsSync(join(offMods, 'dsh-client-ui-exec-host')), false)

    execFileSync(process.execPath, [initProfilePath, 'api-server'], {
      env: { ...process.env, DSH_HOME: homeOn, DSH_ENABLE_EXEC_HOST: '1', DSH_EXTRA_PATCHES: '' },
    })
    const onMods = join(homeOn, 'profiles/api-server/node_modules/@deepseek-ai')
    for (const dir of [
      'dsh-exec-host',
      'dsh-exec-host-ssh',
      'dsh-exec-host-ssh-config',
      'dsh-tool-exec-host',
      'dsh-fs-exec-host',
      'dsh-client-ui-exec-host',
    ]) {
      assert.equal(existsSync(join(onMods, dir)), true, `expected ${dir} linked when DSH_ENABLE_EXEC_HOST=1`)
    }
  } finally {
    rmSync(homeOff, { recursive: true, force: true })
    rmSync(homeOn, { recursive: true, force: true })
  }
})
