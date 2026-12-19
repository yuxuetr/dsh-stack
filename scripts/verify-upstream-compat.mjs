#!/usr/bin/env node
/**
 * Upstream deepseek-harness compatibility verifier for `dsh-stack/`.
 *
 * Run after pulling upstream changes (`git pull` in the parent deepseek-harness repo)
 * to catch broken package names, removed subpath exports, missing preset patches,
 * Dockerfile filter drift, unintended browser UI mounts, or wire-protocol regressions
 * before rebuilding the server image or `DSH Desktop`.
 */
import { execFileSync } from 'node:child_process'
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const scriptDir = dirname(fileURLToPath(import.meta.url))
export const DEFAULT_STACK_ROOT = resolve(scriptDir, '..')
export const DEFAULT_UPSTREAM_ROOT = resolve(DEFAULT_STACK_ROOT, '..')

/** Pure-Host packages whose upstream package names carry a historical `client-ui-*` prefix. */
export const ALLOWED_HOST_ONLY_CLIENT_UI_PACKAGES = new Set([
  '@deepseek-ai/dsh-client-ui-rewind',
  '@deepseek-ai/dsh-client-ui-sidechat',
  '@deepseek-ai/dsh-client-ui-im-connector',
  '@deepseek-ai/dsh-experimental-client-ui-forge',
  '@deepseek-ai/dsh-experimental-client-ui-cot-translation',
  '@deepseek-ai/dsh-client-ui-exec-host',
])

/** Browser-only packages forbidden in clientless API Server overlays. */
export const FORBIDDEN_BROWSER_PACKAGES = new Set([
  '@deepseek-ai/dsh-web-runtime',
  '@deepseek-ai/dsh-frontend-static',
  '@deepseek-ai/dsh-client-modules',
  '@deepseek-ai/dsh-client-hmr',
  '@deepseek-ai/dsh-web-app',
])

/**
 * Walk `packages/` and `vendor/` to build a map of npm package name -> `{ dir, pkg }`.
 * @param {string} upstreamRoot
 * @returns {Map<string, { dir: string, pkg: Record<string, any> }>}
 */
export function indexWorkspacePackages(upstreamRoot) {
  const index = new Map()
  const roots = [join(upstreamRoot, 'packages'), join(upstreamRoot, 'vendor'), join(upstreamRoot, 'apps')]

  function scan(dir, depth) {
    if (depth > 4 || !existsSync(dir)) return
    const pkgPath = join(dir, 'package.json')
    if (existsSync(pkgPath)) {
      try {
        const pkg = JSON.parse(readFileSync(pkgPath, 'utf8'))
        if (typeof pkg.name === 'string' && pkg.name.length > 0) {
          index.set(pkg.name, { dir, pkg })
        }
      } catch {
        // Ignore malformed package.json outside workspace leaf
      }
      return
    }
    for (const entry of readdirSync(dir)) {
      if (entry === 'node_modules' || entry === 'dist' || entry === 'lib' || entry.startsWith('.')) {
        continue
      }
      const child = join(dir, entry)
      try {
        if (statSync(child).isDirectory()) {
          scan(child, depth + 1)
        }
      } catch {
        // Ignore unreadable entries
      }
    }
  }

  for (const root of roots) {
    scan(root, 0)
  }
  return index
}

/**
 * Parse a scoped npm specifier (e.g. `@deepseek-ai/dsh-web-app/startup`) into `{ pkgName, subpath }`.
 * @param {string} specifier
 * @returns {{ pkgName: string, subpath: string | null }}
 */
export function splitPackageSpecifier(specifier) {
  const clean = specifier.trim()
  if (clean.startsWith('@')) {
    const parts = clean.split('/')
    const pkgName = parts.slice(0, 2).join('/')
    const rest = parts.slice(2).join('/')
    return { pkgName, subpath: rest ? `./${rest}` : null }
  }
  const [pkgName, ...rest] = clean.split('/')
  return { pkgName, subpath: rest.length > 0 ? `./${rest.join('/')}` : null }
}

/**
 * Extract all `name: '@deepseek-ai/...'` specifiers from a Cordis YAML patch file.
 * @param {string} yamlText
 * @returns {string[]}
 */
export function extractPatchPackageSpecifiers(yamlText) {
  const specs = []
  for (const rawLine of yamlText.split(/\r?\n/)) {
    const trimmed = rawLine.trim()
    if (trimmed.startsWith('#')) continue
    const match = trimmed.match(/^(?:-\s+)?name:\s*['"]?(@deepseek-ai\/[A-Za-z0-9._/-]+)['"]?/)
    if (match) {
      specs.push(match[1])
    }
  }
  return specs
}

/**
 * Check whether `pkg.exports` (or `main`) satisfies an optional subpath export.
 * @param {Record<string, any>} pkg
 * @param {string | null} subpath
 * @returns {boolean}
 */
export function packageSupportsSubpath(pkg, subpath) {
  if (!subpath) return true
  const exportsField = pkg.exports
  if (!exportsField || typeof exportsField !== 'object') return false
  if (Object.prototype.hasOwnProperty.call(exportsField, subpath)) {
    return true
  }
  for (const pattern of Object.keys(exportsField)) {
    if (!pattern.includes('*')) continue
    const [prefix, suffix] = pattern.split('*')
    if (subpath.startsWith(prefix) && subpath.endsWith(suffix)) {
      return true
    }
  }
  return false
}

/**
 * Validate a list of patch files against the indexed upstream packages and browser-UI fence.
 * @param {Array<{ file: string, content: string }>} patchFiles
 * @param {Map<string, { dir: string, pkg: Record<string, any> }>} pkgIndex
 * @returns {{ errors: string[], checkedSpecifiers: number }}
 */
export function validatePatchFiles(patchFiles, pkgIndex) {
  const errors = []
  let checkedSpecifiers = 0

  for (const { file, content } of patchFiles) {
    const specifiers = extractPatchPackageSpecifiers(content)
    for (const spec of specifiers) {
      checkedSpecifiers += 1
      const { pkgName, subpath } = splitPackageSpecifier(spec)

      if (FORBIDDEN_BROWSER_PACKAGES.has(spec)) {
        errors.push(`${file}: forbidden browser-only package mounted: ${spec}`)
        continue
      }
      if (subpath === './client' || (subpath && subpath.startsWith('./client/'))) {
        errors.push(`${file}: forbidden browser ./client entrypoint mounted in clientless server overlay: ${spec}`)
        continue
      }
      if (
        (pkgName.startsWith('@deepseek-ai/dsh-client-ui-') ||
          pkgName.startsWith('@deepseek-ai/dsh-experimental-client-ui-')) &&
        !ALLOWED_HOST_ONLY_CLIENT_UI_PACKAGES.has(pkgName)
      ) {
        errors.push(`${file}: disallowed client-ui package in clientless server overlay: ${spec}`)
        continue
      }

      const found = pkgIndex.get(pkgName)
      if (!found) {
        errors.push(`${file}: referenced upstream package not found in workspace: ${pkgName} (from ${spec})`)
        continue
      }
      if (!packageSupportsSubpath(found.pkg, subpath)) {
        errors.push(`${file}: upstream package ${pkgName} missing subpath export ${subpath}`)
      }
    }
  }

  return { errors, checkedSpecifiers }
}

/**
 * Verify all upstream paths referenced by `entrypoint.sh`, `Dockerfile`, and `init-profile.mjs`.
 * @param {string} upstreamRoot
 * @param {string} stackRoot
 * @param {Map<string, { dir: string, pkg: Record<string, any> }>} pkgIndex
 * @returns {{ errors: string[], checks: string[] }}
 */
export function verifyServerReferences(upstreamRoot, stackRoot, pkgIndex) {
  const errors = []
  const checks = []

  // 1. entrypoint.sh `--patch /app/...` references
  const entrypointPath = join(stackRoot, 'server/entrypoint.sh')
  const entrypointText = readFileSync(entrypointPath, 'utf8')
  const patchMatches = [...entrypointText.matchAll(/\/app\/(packages\/[^\s\\"'`]+)/g)]
  for (const m of patchMatches) {
    const relPath = m[1]
    const absPath = join(upstreamRoot, relPath)
    if (!existsSync(absPath)) {
      errors.push(`entrypoint.sh: referenced upstream file missing: ${relPath}`)
    }
  }
  checks.push(`entrypoint.sh upstream patch paths (${patchMatches.length})`)

  // 2. Dockerfile build scripts and `--filter` packages
  const dockerfilePath = join(stackRoot, 'server/Dockerfile')
  const dockerfileText = readFileSync(dockerfilePath, 'utf8')
  const scriptRefs = [...dockerfileText.matchAll(/tsx\s+((?:native|scripts)\/[^\s\\"'`]+\.ts)/g)]
  for (const m of scriptRefs) {
    const relPath = m[1]
    if (!existsSync(join(upstreamRoot, relPath))) {
      errors.push(`Dockerfile: referenced upstream build script missing: ${relPath}`)
    }
  }
  const filterRefs = [...dockerfileText.matchAll(/--filter\s+(@deepseek-ai\/[A-Za-z0-9._-]+)/g)]
  for (const m of filterRefs) {
    const pkgName = m[1]
    if (!pkgIndex.has(pkgName)) {
      errors.push(`Dockerfile: --filter package missing in upstream workspace: ${pkgName}`)
    }
  }
  checks.push(`Dockerfile scripts (${scriptRefs.length}) & filters (${filterRefs.length})`)

  // 3. init-profile.mjs `sourceDir: join(appRoot, '...')` entries
  const initProfilePath = join(stackRoot, 'server/profile/init-profile.mjs')
  const initProfileText = readFileSync(initProfilePath, 'utf8')
  const dirMatches = [...initProfileText.matchAll(/sourceDir:\s*join\(appRoot,\s*'([^']+)'\)/g)]
  for (const m of dirMatches) {
    const relDir = m[1]
    const pkgJsonPath = join(upstreamRoot, relDir, 'package.json')
    if (!existsSync(pkgJsonPath)) {
      errors.push(`init-profile.mjs: extra package directory missing package.json: ${relDir}`)
    }
  }
  checks.push(`init-profile.mjs linked package dirs (${dirMatches.length})`)

  // 4. Critical upstream Typert RPC namespaces expected by dsh-client-rs
  const requiredControllerPackages = [
    '@deepseek-ai/dsh-api-session-controller',
    '@deepseek-ai/dsh-api-workspace-controller',
    '@deepseek-ai/dsh-api-workspace-files',
    '@deepseek-ai/dsh-api-terminal-controller',
    '@deepseek-ai/dsh-api-job-controller',
    '@deepseek-ai/dsh-api-settings-controller',
    '@deepseek-ai/dsh-api-gateway',
    '@deepseek-ai/dsh-api-remotes',
    '@deepseek-ai/dsh-client-connection',
    '@deepseek-ai/dsh-client-file-upload',
    '@deepseek-ai/dsh-schedule',
    '@deepseek-ai/dsh-mcp-manager',
    '@deepseek-ai/dsh-plugin-market',
    '@deepseek-ai/dsh-host-plugin-inventory',
    '@deepseek-ai/dsh-workspace-changes',
    '@deepseek-ai/dsh-client-ui-rewind',
    '@deepseek-ai/dsh-client-ui-sidechat',
    '@deepseek-ai/dsh-client-ui-im-connector',
    '@deepseek-ai/dsh-experimental-forge',
    '@deepseek-ai/dsh-experimental-forge-github',
    '@deepseek-ai/dsh-forge-gitlab',
    '@deepseek-ai/dsh-experimental-forge-session',
    '@deepseek-ai/dsh-experimental-client-ui-forge',
    '@deepseek-ai/dsh-session-auto-resume',
    '@deepseek-ai/dsh-experimental-translator',
    '@deepseek-ai/dsh-experimental-client-ui-cot-translation',
    '@deepseek-ai/dsh-timeline',
    '@deepseek-ai/dsh-exec-host',
    '@deepseek-ai/dsh-exec-host-ssh',
    '@deepseek-ai/dsh-exec-host-ssh-config',
    '@deepseek-ai/dsh-tool-exec-host',
    '@deepseek-ai/dsh-client-ui-exec-host',
  ]
  for (const pkgName of requiredControllerPackages) {
    if (!pkgIndex.has(pkgName)) {
      errors.push(`wire-protocol: required upstream controller package missing: ${pkgName}`)
    }
  }
  checks.push(`wire-protocol controller packages (${requiredControllerPackages.length})`)

  return { errors, checks }
}

/**
 * Verify that upstream git status is clean and `.git/info/exclude` isolates `dsh-stack` and `TODOs.md`.
 * @param {string} upstreamRoot
 * @returns {string[]}
 */
export function verifyUpstreamGitIsolation(upstreamRoot) {
  const errors = []
  const excludePath = join(upstreamRoot, '.git/info/exclude')
  if (!existsSync(excludePath)) {
    errors.push('upstream .git/info/exclude not found')
  } else {
    const excludeText = readFileSync(excludePath, 'utf8')
    if (!excludeText.includes('/dsh-stack/')) {
      errors.push('upstream .git/info/exclude missing /dsh-stack/ entry')
    }
    if (!excludeText.includes('/TODOs.md')) {
      errors.push('upstream .git/info/exclude missing /TODOs.md entry')
    }
  }

  try {
    const status = execFileSync('git', ['-C', upstreamRoot, 'status', '--short'], {
      encoding: 'utf8',
    }).trim()
    if (status.length > 0) {
      errors.push(`upstream git working tree is dirty:\n${status}`)
    }
  } catch (err) {
    errors.push(`failed to query upstream git status: ${err.message}`)
  }

  return errors
}

/**
 * Run the full static upstream compatibility audit.
 * @param {{ upstreamRoot?: string, stackRoot?: string, checkGit?: boolean }} [options]
 */
export function runCompatibilityAudit(options = {}) {
  const upstreamRoot = options.upstreamRoot ?? DEFAULT_UPSTREAM_ROOT
  const stackRoot = options.stackRoot ?? DEFAULT_STACK_ROOT
  const checkGit = options.checkGit ?? true

  const pkgIndex = indexWorkspacePackages(upstreamRoot)
  const profileDir = join(stackRoot, 'server/profile')
  const patchFiles = readdirSync(profileDir)
    .filter((f) => f.endsWith('.patch.yml'))
    .sort()
    .map((f) => ({
      file: `server/profile/${f}`,
      content: readFileSync(join(profileDir, f), 'utf8'),
    }))

  const patchResult = validatePatchFiles(patchFiles, pkgIndex)
  const refResult = verifyServerReferences(upstreamRoot, stackRoot, pkgIndex)
  const gitErrors = checkGit ? verifyUpstreamGitIsolation(upstreamRoot) : []

  const errors = [...patchResult.errors, ...refResult.errors, ...gitErrors]
  return {
    ok: errors.length === 0,
    upstreamPackageCount: pkgIndex.size,
    patchFileCount: patchFiles.length,
    checkedSpecifiers: patchResult.checkedSpecifiers,
    checks: refResult.checks,
    errors,
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const skipGit = process.argv.includes('--skip-git')
  const result = runCompatibilityAudit({ checkGit: !skipGit })
  console.log(
    `[compat] indexed ${result.upstreamPackageCount} upstream packages, checked ${result.patchFileCount} patch files (${result.checkedSpecifiers} plugin specifiers)`,
  )
  for (const check of result.checks) {
    console.log(`[compat] ok: ${check}`)
  }
  if (!result.ok) {
    console.error(`[compat] FAILED with ${result.errors.length} issue(s):`)
    for (const err of result.errors) {
      console.error(`  - ${err}`)
    }
    process.exit(1)
  }
  console.log('[compat] PASS: upstream deepseek-harness is compatible with dsh-stack')
}
