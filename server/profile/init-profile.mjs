#!/usr/bin/env node
/**
 * Idempotently initialize `$DSH_HOME/profiles/<name>` with `@deepseek-ai/dsh-base`
 * and the local `dsh-api-server-bundle` layer so every API Server row (such as
 * `mcp-manager` and `plugin-market`) lives inside the profile bundle prefix and
 * remains editable through `settings/mutate` -> `cordis.patch.yml`.
 * Existing profile manifests, user patches, and installed plugins are preserved.
 */
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const BUNDLE_NAME = 'dsh-api-server-bundle'
const BASE_BUNDLE = '@deepseek-ai/dsh-base'
const bundleDir = dirname(fileURLToPath(import.meta.url))
const appRoot = resolve(bundleDir, '../../..')

// Pre-built in-tree experimental Host packages not listed directly in apps/cli dependencies.
// Linked into the profile's node_modules and declared in profile package.json so
// `pluginPackages` and `typert-loader` register their `./typert` Host manifests cleanly.
const EXTRA_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-client-ui-rewind',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-rewind'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-client-ui-sidechat',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-sidechat'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-worktree',
    sourceDir: join(appRoot, 'packages/experimental/worktree'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-tool-worktree',
    sourceDir: join(appRoot, 'packages/experimental/tool-worktree'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host LSP packages linked when `DSH_ENABLE_LSP=1` or `lsp.patch.yml` is listed.
const OPTIONAL_LSP_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-lsp',
    sourceDir: join(appRoot, 'packages/lsp/lsp'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-lsp-stdio',
    sourceDir: join(appRoot, 'packages/lsp/lsp-stdio'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-tool-lsp',
    sourceDir: join(appRoot, 'packages/lsp/tool-lsp'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host Browser-use packages linked when `DSH_ENABLE_BROWSER=1` or `browser-use.patch.yml` is listed.
const OPTIONAL_BROWSER_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-browser-use',
    sourceDir: join(appRoot, 'packages/browser-use/browser-use'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-browser-use-runtime',
    sourceDir: join(appRoot, 'packages/experimental/browser-use-runtime'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-browser-use-playwright-mcp',
    sourceDir: join(appRoot, 'packages/experimental/browser-use-playwright-mcp'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host Forge packages linked when `DSH_ENABLE_FORGE=1` or `forge.patch.yml` is listed.
const OPTIONAL_FORGE_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-experimental-forge',
    sourceDir: join(appRoot, 'packages/experimental/forge'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-forge-github',
    sourceDir: join(appRoot, 'packages/experimental/forge-github'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-forge-gitlab',
    sourceDir: join(appRoot, 'packages/experimental/forge-gitlab'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-forge-session',
    sourceDir: join(appRoot, 'packages/experimental/forge-session'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-client-ui-forge',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-forge'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host IM packages linked when `DSH_ENABLE_IM=1` or `im-connector.patch.yml` is listed.
const OPTIONAL_IM_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/cordis-plugin-http',
    sourceDir: join(appRoot, 'vendor/http'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/cordis-plugin-im-core',
    sourceDir: join(appRoot, 'vendor/im/core'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/cordis-plugin-im-markdown',
    sourceDir: join(appRoot, 'vendor/im/markdown'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/cordis-plugin-im-adapter-lark',
    sourceDir: join(appRoot, 'vendor/im/adapter-lark'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/cordis-plugin-im-adapter-qq',
    sourceDir: join(appRoot, 'vendor/im/adapter-qq'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/cordis-plugin-im-adapter-telegram',
    sourceDir: join(appRoot, 'vendor/im/adapter-telegram'),
    version: '4.0.1-alpha.4',
  },
  {
    name: '@deepseek-ai/dsh-im',
    sourceDir: join(appRoot, 'packages/experimental/im'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-im-session-commands',
    sourceDir: join(appRoot, 'packages/experimental/im-session-commands'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-im-connector',
    sourceDir: join(appRoot, 'packages/experimental/im-connector'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-im-connector-lark',
    sourceDir: join(appRoot, 'packages/experimental/im-connector-lark'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-im-connector-qq',
    sourceDir: join(appRoot, 'packages/experimental/im-connector-qq'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-im-telegram-store',
    sourceDir: join(appRoot, 'packages/experimental/im-telegram-store'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-client-ui-im-connector',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-im-connector'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host experimental capability packages linked when `DSH_ENABLE_EXPERIMENTAL=1`
// or `experimental.patch.yml` is listed.
const OPTIONAL_EXPERIMENTAL_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-session-auto-resume',
    sourceDir: join(appRoot, 'packages/experimental/session-auto-resume'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-session-query-sqlite',
    sourceDir: join(appRoot, 'packages/session-query/session-query-sqlite'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-tool-session-query',
    sourceDir: join(appRoot, 'packages/experimental/tool-session-query'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-hooks-claude-code',
    sourceDir: join(appRoot, 'packages/experimental/hooks-claude-code'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-hooks-codex',
    sourceDir: join(appRoot, 'packages/experimental/hooks-codex'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-workflow-ptc',
    sourceDir: join(appRoot, 'packages/workflow/workflow-ptc'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-tool-ralph',
    sourceDir: join(appRoot, 'packages/experimental/tool-ralph'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-auto-review',
    sourceDir: join(appRoot, 'packages/experimental/auto-review'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-translator',
    sourceDir: join(appRoot, 'packages/experimental/translator'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-experimental-client-ui-cot-translation',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-cot-translation'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-timeline',
    sourceDir: join(appRoot, 'packages/experimental/timeline'),
    version: '0.3.0-alpha.1',
  },
]

// Opt-in pure-Host SSH Execution Host packages linked when `DSH_ENABLE_EXEC_HOST=1`
// or `exec-host.patch.yml` is listed.
const OPTIONAL_EXEC_HOST_PACKAGES = [
  {
    name: '@deepseek-ai/dsh-exec-host',
    sourceDir: join(appRoot, 'packages/experimental/exec-host'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-exec-host-ssh',
    sourceDir: join(appRoot, 'packages/experimental/exec-host-ssh'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-exec-host-ssh-config',
    sourceDir: join(appRoot, 'packages/experimental/exec-host-ssh-config'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-tool-exec-host',
    sourceDir: join(appRoot, 'packages/experimental/tool-exec-host'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-fs-exec-host',
    sourceDir: join(appRoot, 'packages/fs/fs-exec-host'),
    version: '0.3.0-alpha.1',
  },
  {
    name: '@deepseek-ai/dsh-client-ui-exec-host',
    sourceDir: join(appRoot, 'packages/experimental/client-ui-exec-host'),
    version: '0.3.0-alpha.1',
  },
]

const profileName = process.argv[2] ?? 'api-server'
const dshHome = process.env.DSH_HOME
  ? resolve(process.env.DSH_HOME)
  : join(homedir(), '.dsh')
const profileDir = join(dshHome, 'profiles', profileName)

mkdirSync(profileDir, { recursive: true })

function ensureSymlink(linkPath, targetDir) {
  mkdirSync(dirname(linkPath), { recursive: true })
  let needLink = true
  try {
    const st = lstatSync(linkPath)
    if (st.isSymbolicLink() && resolve(dirname(linkPath), readlinkSync(linkPath)) === targetDir) {
      needLink = false
    } else {
      rmSync(linkPath, { recursive: true, force: true })
    }
  } catch {
    // Missing link; create below.
  }
  if (needLink) {
    symlinkSync(targetDir, linkPath, 'dir')
  }
}

// Ensure profile node_modules/<BUNDLE_NAME> points to this bundle directory.
const nodeModulesDir = join(profileDir, 'node_modules')
mkdirSync(nodeModulesDir, { recursive: true })
ensureSymlink(join(nodeModulesDir, BUNDLE_NAME), bundleDir)

const extraPatchesEnv = process.env.DSH_EXTRA_PATCHES ?? ''
const extraPatchList = extraPatchesEnv
  .split(',')
  .map((item) => item.trim())
  .filter(Boolean)

const imOverlayEnabled =
  process.env.DSH_ENABLE_IM === '1' ||
  extraPatchList.some((item) => item.endsWith('im-connector.patch.yml'))
const lspOverlayEnabled =
  process.env.DSH_ENABLE_LSP === '1' ||
  extraPatchList.some((item) => item.endsWith('lsp.patch.yml'))
const browserOverlayEnabled =
  process.env.DSH_ENABLE_BROWSER === '1' ||
  extraPatchList.some((item) => item.endsWith('browser-use.patch.yml'))
const forgeOverlayEnabled =
  process.env.DSH_ENABLE_FORGE === '1' ||
  extraPatchList.some((item) => item.endsWith('forge.patch.yml'))
const experimentalOverlayEnabled =
  process.env.DSH_ENABLE_EXPERIMENTAL === '1' ||
  extraPatchList.some((item) => item.endsWith('experimental.patch.yml'))
const execHostOverlayEnabled =
  process.env.DSH_ENABLE_EXEC_HOST === '1' ||
  extraPatchList.some((item) => item.endsWith('exec-host.patch.yml'))

const packagesToLink = [
  ...EXTRA_HOST_PACKAGES,
  ...(lspOverlayEnabled ? OPTIONAL_LSP_HOST_PACKAGES : []),
  ...(browserOverlayEnabled ? OPTIONAL_BROWSER_HOST_PACKAGES : []),
  ...(forgeOverlayEnabled ? OPTIONAL_FORGE_HOST_PACKAGES : []),
  ...(imOverlayEnabled ? OPTIONAL_IM_HOST_PACKAGES : []),
  ...(experimentalOverlayEnabled ? OPTIONAL_EXPERIMENTAL_HOST_PACKAGES : []),
  ...(execHostOverlayEnabled ? OPTIONAL_EXEC_HOST_PACKAGES : []),
]

const linkedExtraDeps = {}
for (const pkg of packagesToLink) {
  if (existsSync(join(pkg.sourceDir, 'package.json'))) {
    ensureSymlink(join(nodeModulesDir, pkg.name), pkg.sourceDir)
    linkedExtraDeps[pkg.name] = pkg.version
  }
}

const manifestPath = join(profileDir, 'package.json')
if (!existsSync(manifestPath)) {
  const manifest = {
    name: `dsh-profile-${profileName}`,
    private: true,
    dependencies: { ...linkedExtraDeps },
    dsh: {
      profile: {
        bundles: [BASE_BUNDLE, BUNDLE_NAME],
      },
    },
  }
  writeFileSync(manifestPath, `${JSON.stringify(manifest, undefined, 2)}\n`, 'utf8')
} else {
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'))
  const currentBundles = Array.isArray(manifest?.dsh?.profile?.bundles)
    ? [...manifest.dsh.profile.bundles]
    : [BASE_BUNDLE]
  let changed = false
  if (!currentBundles.includes(BASE_BUNDLE)) {
    currentBundles.unshift(BASE_BUNDLE)
    changed = true
  }
  if (!currentBundles.includes(BUNDLE_NAME)) {
    const baseIdx = currentBundles.indexOf(BASE_BUNDLE)
    currentBundles.splice(baseIdx + 1, 0, BUNDLE_NAME)
    changed = true
  }
  manifest.dependencies = manifest.dependencies ?? {}
  for (const [depName, depVer] of Object.entries(linkedExtraDeps)) {
    if (manifest.dependencies[depName] !== depVer) {
      manifest.dependencies[depName] = depVer
      changed = true
    }
  }
  if (changed) {
    manifest.dsh = manifest.dsh ?? {}
    manifest.dsh.profile = manifest.dsh.profile ?? {}
    manifest.dsh.profile.bundles = currentBundles
    writeFileSync(manifestPath, `${JSON.stringify(manifest, undefined, 2)}\n`, 'utf8')
  }
}

const patchPath = join(profileDir, 'cordis.patch.yml')
if (!existsSync(patchPath)) {
  writeFileSync(
    patchPath,
    '# Profile-local user patch layer for dsh api-server.\n[]\n',
    'utf8',
  )
}

const workspacePath = join(profileDir, 'pnpm-workspace.yaml')
if (!existsSync(workspacePath)) {
  writeFileSync(
    workspacePath,
    'packages:\n  - .\n\nnodeLinker: hoisted\nautoInstallPeers: false\n',
    'utf8',
  )
}
