/**
 * API Server runtime glue replacing `@deepseek-ai/dsh-web-app`.
 *
 * 1. Exposes an anonymous `/healthz` readiness endpoint (respecting Host/Origin trust).
 * 2. Logs the bound origin once `appReady` commits.
 * 3. Optionally mounts a static same-origin SPA fallback when `DSH_WEB_DIST_DIR`
 *    points to a directory containing `index.html` (for hosting Dioxus `dsh-app` WASM
 *    on the same origin as `/api/*` and `/api/remote.mux`).
 * 4. Exposes authenticated `/api/changes.summary` and `/api/changes.diff` routes over
 *    `ctx.workspaceChanges` inside Connection's authentication fence (without importing
 *    desktop-only `ui-deliverables`).
 */
import { execFile } from 'node:child_process'
import {
  createReadStream,
  existsSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statfsSync,
  statSync,
} from 'node:fs'
import { basename, extname, join, resolve, sep } from 'node:path'
import {
  GIT_BRANCHES_PATH,
  GIT_COMMIT_PATH,
  GIT_DIFF_PATH,
  GIT_GRAPH_PATH,
  GIT_STATUS_PATH,
  handleGitBranchesRequest,
  handleGitCommitRequest,
  handleGitDiffRequest,
  handleGitGraphRequest,
  handleGitStatusRequest,
} from './git.mjs'

export const name = 'api-server-runtime'
export const inject = ['webServer']

export const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.wasm': 'application/wasm',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.ico': 'image/x-icon',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.txt': 'text/plain; charset=utf-8',
}

/**
 * Resolve a safe regular file inside `distRoot` for a request pathname.
 * @param {string} distRoot
 * @param {string} rawUrl
 * @returns {{ kind: 'file', filePath: string, cacheControl: string, isServiceWorker?: boolean } | { kind: 'not-found' }}
 */
export function resolveStaticTarget(distRoot, rawUrl) {
  let pathname
  try {
    pathname = decodeURIComponent(new URL(rawUrl, 'http://localhost').pathname)
  } catch {
    return { kind: 'not-found' }
  }

  if (pathname.includes('\0')) return { kind: 'not-found' }
  // Never mask unknown API or auth endpoints with SPA index.html.
  if (pathname === '/api' || pathname.startsWith('/api/') || pathname === '/auth' || pathname.startsWith('/auth/')) {
    return { kind: 'not-found' }
  }

  const trimmed = pathname.replace(/^\/+/, '')
  const candidate = trimmed === '' ? resolve(distRoot, 'index.html') : resolve(distRoot, trimmed)
  if (candidate !== distRoot && !candidate.startsWith(distRoot + sep)) {
    return { kind: 'not-found' }
  }

  try {
    const st = statSync(candidate)
    if (st.isFile()) {
      const ext = extname(candidate).toLowerCase()
      const fileBase = basename(candidate).toLowerCase()
      const isHtml = ext === '.html'
      const isServiceWorker = pathname === '/sw.js' || fileBase === 'sw.js'
      const isManifest = ext === '.webmanifest' || fileBase === 'manifest.webmanifest'
      const isHashedAsset = pathname.startsWith('/assets/')
      const cacheControl = isHtml || isServiceWorker || isManifest
        ? 'no-cache'
        : isHashedAsset
          ? 'public, max-age=31536000, immutable'
          : 'public, max-age=300'
      return { kind: 'file', filePath: candidate, cacheControl, isServiceWorker }
    }
  } catch {
    // Fall through to extension check / SPA index fallback below.
  }

  // Missing static asset with an explicit file extension returns 404.
  if (extname(trimmed) !== '') {
    return { kind: 'not-found' }
  }

  const indexPath = resolve(distRoot, 'index.html')
  if (existsSync(indexPath)) {
    return { kind: 'file', filePath: indexPath, cacheControl: 'no-cache' }
  }
  return { kind: 'not-found' }
}

const CHANGED_FILES_PATH = '/api/changes.summary'
const CHANGES_DIFF_PATH = '/api/changes.diff'
const WORKSPACE_CLONE_PATH = '/api/workspace.clone'
const OPS_STATUS_PATH = '/api/ops/status'
const NUMERIC_COORD = /^\d+$/
const MAX_CLONE_URL_LEN = 1024
const MAX_CLONE_OUTPUT_BYTES = 16 * 1024
const DEFAULT_CLONE_TIMEOUT_MS = 120_000
const SAFE_DIR_NAME_RE = /^[A-Za-z0-9._-]+$/
const SCP_GIT_URL_RE = /^[A-Za-z0-9._-]+@[A-Za-z0-9.-]+:[A-Za-z0-9._/@~-]+$/
const SAFE_BRANCH_RE = /^[A-Za-z0-9._/-]+$/

/**
 * Redact embedded HTTP(S)/SSH userinfo credentials before returning or logging a Git URL.
 * @param {string} rawUrl
 * @returns {string}
 */
export function redactGitUrl(rawUrl) {
  if (/^(?:https?|ssh):\/\//i.test(rawUrl)) {
    try {
      const parsed = new URL(rawUrl)
      if (parsed.username || parsed.password) {
        parsed.username = parsed.username ? '***' : ''
        parsed.password = ''
      }
      return parsed.toString()
    } catch {
      return rawUrl.replace(/:\/\/[^/@\s]+@/g, '://***@')
    }
  }
  return rawUrl
}

function inferRepoDirectoryName(url) {
  let tail = url.trim().replace(/\/+$/, '')
  if (tail.endsWith('.git')) {
    tail = tail.slice(0, -4)
  }
  const slashIdx = tail.lastIndexOf('/')
  const colonIdx = tail.lastIndexOf(':')
  const cut = Math.max(slashIdx, colonIdx)
  return cut >= 0 ? tail.slice(cut + 1) : tail
}

function isWithinRoot(rootReal, candidateReal) {
  return candidateReal === rootReal || candidateReal.startsWith(rootReal + sep)
}

/**
 * Validate and normalize a `/api/workspace.clone` JSON payload strictly inside `workspaceRoot`.
 * @param {unknown} rawBody
 * @param {string} workspaceRoot
 * @returns {{ ok: true, spec: { url: string, redactedUrl: string, parentDir: string, directoryName: string, targetPath: string, branch?: string, depth?: number } } | { ok: false, status: number, error: string }}
 */
export function validateWorkspaceCloneRequest(rawBody, workspaceRoot) {
  if (!rawBody || typeof rawBody !== 'object' || Array.isArray(rawBody)) {
    return { ok: false, status: 400, error: 'Request body must be a JSON object.' }
  }
  const body = /** @type {Record<string, unknown>} */ (rawBody)
  const rawUrl = typeof body.url === 'string' ? body.url.trim() : ''
  if (!rawUrl || rawUrl.length > MAX_CLONE_URL_LEN) {
    return { ok: false, status: 400, error: 'Repository URL is required (max 1024 characters).' }
  }
  if (rawUrl.startsWith('-') || /[\s\0\r\n]/.test(rawUrl)) {
    return { ok: false, status: 400, error: 'Repository URL contains disallowed prefix or control characters.' }
  }

  let validUrl = false
  if (/^https?:\/\//i.test(rawUrl) || /^ssh:\/\//i.test(rawUrl)) {
    try {
      const parsed = new URL(rawUrl)
      validUrl = (parsed.protocol === 'https:' || parsed.protocol === 'http:' || parsed.protocol === 'ssh:')
        && parsed.hostname.length > 0
    } catch {
      validUrl = false
    }
  } else if (SCP_GIT_URL_RE.test(rawUrl) && !rawUrl.includes('..')) {
    validUrl = true
  }

  if (!validUrl) {
    return {
      ok: false,
      status: 400,
      error: 'Only https://, http://, ssh://, or SCP-style user@host:repo Git URLs are permitted.',
    }
  }

  let rootReal
  try {
    rootReal = realpathSync(resolve(workspaceRoot))
    if (!statSync(rootReal).isDirectory()) {
      return { ok: false, status: 500, error: 'Configured workspace root is not a directory.' }
    }
  } catch {
    return { ok: false, status: 500, error: 'Configured workspace root is unavailable.' }
  }

  const rawParent = typeof body.parentDir === 'string' && body.parentDir.trim().length > 0
    ? body.parentDir.trim()
    : rootReal
  if (rawParent.includes('\0')) {
    return { ok: false, status: 400, error: 'Invalid parent directory.' }
  }

  let parentReal
  try {
    parentReal = realpathSync(resolve(rootReal, rawParent))
  } catch {
    return { ok: false, status: 400, error: 'Target parent directory does not exist.' }
  }
  if (!isWithinRoot(rootReal, parentReal) || !statSync(parentReal).isDirectory()) {
    return { ok: false, status: 400, error: 'Target parent directory must stay inside workspace root.' }
  }

  const rawDirName = typeof body.directoryName === 'string' && body.directoryName.trim().length > 0
    ? body.directoryName.trim()
    : inferRepoDirectoryName(rawUrl)

  if (
    !rawDirName
    || rawDirName.length > 128
    || rawDirName === '.'
    || rawDirName === '..'
    || rawDirName.startsWith('-')
    || !SAFE_DIR_NAME_RE.test(rawDirName)
  ) {
    return {
      ok: false,
      status: 400,
      error: 'Directory name must be a single safe path segment (letters, digits, ., _, -; cannot start with -).',
    }
  }

  const targetPath = resolve(parentReal, rawDirName)
  if (!targetPath.startsWith(parentReal + sep) || !isWithinRoot(rootReal, targetPath)) {
    return { ok: false, status: 400, error: 'Resolved clone target escapes workspace root.' }
  }
  if (existsSync(targetPath)) {
    return { ok: false, status: 409, error: `Target directory already exists: ${targetPath}` }
  }

  /** @type {string | undefined} */
  let branch
  if (body.branch !== undefined && body.branch !== null && body.branch !== '') {
    if (typeof body.branch !== 'string') {
      return { ok: false, status: 400, error: 'Branch must be a string.' }
    }
    const trimmedBranch = body.branch.trim()
    if (
      trimmedBranch.length > 128
      || trimmedBranch.startsWith('-')
      || trimmedBranch.startsWith('/')
      || trimmedBranch.endsWith('/')
      || trimmedBranch.includes('..')
      || !SAFE_BRANCH_RE.test(trimmedBranch)
    ) {
      return { ok: false, status: 400, error: 'Invalid Git branch name.' }
    }
    branch = trimmedBranch
  }

  /** @type {number | undefined} */
  let depth
  if (body.depth !== undefined && body.depth !== null) {
    if (typeof body.depth !== 'number' || !Number.isInteger(body.depth) || body.depth < 1 || body.depth > 1000) {
      return { ok: false, status: 400, error: 'Depth must be an integer between 1 and 1000.' }
    }
    depth = body.depth
  }

  return {
    ok: true,
    spec: {
      url: rawUrl,
      redactedUrl: redactGitUrl(rawUrl),
      parentDir: parentReal,
      directoryName: rawDirName,
      targetPath,
      branch,
      depth,
    },
  }
}

/**
 * Build hardened git argv for cloning a validated repository target.
 * @param {{ url: string, targetPath: string, branch?: string, depth?: number }} spec
 * @returns {string[]}
 */
export function buildGitCloneArgs(spec) {
  const args = [
    '-c', 'core.hooksPath=/dev/null',
    '-c', 'protocol.ext.allow=never',
    '-c', 'protocol.file.allow=never',
    'clone',
    '--no-recurse-submodules',
  ]
  if (spec.branch) {
    args.push('--single-branch', '--branch', spec.branch)
  }
  if (spec.depth !== undefined) {
    args.push('--depth', String(spec.depth))
  }
  args.push('--', spec.url, spec.targetPath)
  return args
}

function truncateUtf8(text, maxBytes) {
  const buf = Buffer.from(text, 'utf8')
  if (buf.length <= maxBytes) return text
  return `${buf.subarray(0, maxBytes).toString('utf8')}\n...[truncated]`
}

/**
 * Execute hardened `git clone` with timeout, non-interactive prompt suppression, and cleanup on failure.
 * @param {{ url: string, redactedUrl: string, parentDir: string, directoryName: string, targetPath: string, branch?: string, depth?: number }} spec
 * @param {AbortSignal} signal
 * @param {{ timeoutMs?: number, execGit?: typeof execFile }} [options]
 * @returns {Promise<{ ok: true, value: { path: string, directoryName: string, url: string, branch: string | null, output: string } } | { ok: false, status: number, error: string }>}
 */
export async function runWorkspaceClone(spec, signal, options = {}) {
  const timeoutMs = options.timeoutMs ?? DEFAULT_CLONE_TIMEOUT_MS
  const runner = options.execGit ?? execFile
  const args = buildGitCloneArgs(spec)
  const combinedSignal = AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)])

  const sanitizeOutput = (raw) => {
    const cleaned = spec.url !== spec.redactedUrl
      ? raw.split(spec.url).join(spec.redactedUrl)
      : raw
    return truncateUtf8(cleaned.trim(), MAX_CLONE_OUTPUT_BYTES)
  }

  return new Promise((resolvePromise) => {
    runner(
      'git',
      args,
      {
        cwd: spec.parentDir,
        signal: combinedSignal,
        maxBuffer: 2 * 1024 * 1024,
        env: {
          ...process.env,
          GIT_TERMINAL_PROMPT: '0',
          GCM_INTERACTIVE: 'never',
        },
      },
      (err, stdout, stderr) => {
        const combined = [stdout, stderr].filter(Boolean).join('\n')
        const output = sanitizeOutput(combined)
        if (!err) {
          resolvePromise({
            ok: true,
            value: {
              path: spec.targetPath,
              directoryName: spec.directoryName,
              url: spec.redactedUrl,
              branch: spec.branch ?? null,
              output,
            },
          })
          return
        }

        // Remove partial clone directory on failure so retry is clean.
        try {
          if (existsSync(spec.targetPath)) {
            rmSync(spec.targetPath, { recursive: true, force: true })
          }
        } catch {
          // Best-effort cleanup of partial target directory.
        }

        const isTimeout = err.name === 'TimeoutError'
          || (err.name === 'AbortError' && !signal.aborted)
          || err.code === 'ABORT_ERR'
        const status = isTimeout ? 504 : 502
        const reason = output || sanitizeOutput(err.message || 'git clone failed')
        resolvePromise({
          ok: false,
          status,
          error: isTimeout ? `git clone timed out after ${Math.round(timeoutMs / 1000)}s` : reason,
        })
      },
    )
  })
}

function readDiskStats(dirPath) {
  try {
    const resolved = resolve(dirPath)
    const fsStats = statfsSync(resolved)
    const blockSize = Number(fsStats.bsize)
    const totalBytes = Number(fsStats.blocks) * blockSize
    const freeBytes = Number(fsStats.bfree) * blockSize
    const availableBytes = Number(fsStats.bavail) * blockSize
    const usedBytes = Math.max(0, totalBytes - freeBytes)
    return { path: resolved, totalBytes, freeBytes, availableBytes, usedBytes }
  } catch {
    return null
  }
}

function readBackupStatus(backupDir) {
  if (!backupDir) return { count: 0, latest: null }
  try {
    const resolved = resolve(backupDir)
    const entries = readdirSync(resolved)
      .filter((name) => name.startsWith('dsh-backup-') && name.endsWith('.tar.gz'))
      .map((name) => {
        const full = join(resolved, name)
        const st = statSync(full)
        return {
          filename: name,
          sizeBytes: st.size,
          mtimeMs: Math.round(st.mtimeMs),
          hasSha256: existsSync(`${full}.sha256`),
        }
      })
      .sort((a, b) => b.mtimeMs - a.mtimeMs || b.filename.localeCompare(a.filename))
    return {
      count: entries.length,
      latest: entries[0] ?? null,
    }
  } catch {
    return { count: 0, latest: null }
  }
}

function readRedactedTokens(tokensFile) {
  const items = [
    {
      id: 'primary',
      label: 'Built-in DSH_API_TOKEN',
      status: 'active',
      builtIn: true,
      createdAt: null,
      revokedAt: null,
    },
  ]
  if (tokensFile && existsSync(tokensFile)) {
    try {
      const parsed = JSON.parse(readFileSync(tokensFile, 'utf8'))
      const rawList = Array.isArray(parsed?.tokens) ? parsed.tokens : []
      for (const entry of rawList) {
        if (!entry || typeof entry !== 'object') continue
        const id = typeof entry.id === 'string' ? entry.id : ''
        if (!id) continue
        const revokedAt = typeof entry.revokedAt === 'string' && entry.revokedAt.length > 0
          ? entry.revokedAt
          : null
        const status = revokedAt || entry.revoked === true ? 'revoked' : 'active'
        items.push({
          id,
          label: typeof entry.label === 'string' && entry.label.trim().length > 0 ? entry.label.trim() : id,
          status,
          builtIn: false,
          createdAt: typeof entry.createdAt === 'string' ? entry.createdAt : null,
          revokedAt,
        })
      }
    } catch {
      // Malformed or unreadable store falls back safely to built-in primary indicator.
    }
  }
  const active = items.filter((item) => item.status === 'active').length
  const revoked = items.length - active
  return { total: items.length, active, revoked, items }
}

function readRedactedAuditSummary(auditLogPath, limit = 12) {
  if (!auditLogPath || !existsSync(auditLogPath)) {
    return { recentCount: 0, recent: [] }
  }
  try {
    const raw = readFileSync(auditLogPath, 'utf8')
    const lines = raw.split('\n').filter((line) => line.trim().length > 0)
    const tail = lines.slice(-limit).reverse()
    const recent = []
    for (const line of tail) {
      try {
        const obj = JSON.parse(line)
        if (!obj || typeof obj !== 'object') continue
        recent.push({
          ts: typeof obj.ts === 'string' ? obj.ts : '',
          event: typeof obj.event === 'string' ? obj.event : 'auth',
          outcome: typeof obj.outcome === 'string' ? obj.outcome : 'unknown',
          tokenId: typeof obj.tokenId === 'string' ? obj.tokenId : null,
          method: typeof obj.method === 'string' ? obj.method : null,
          path: typeof obj.path === 'string' ? obj.path : null,
        })
      } catch {
        // Ignore truncated JSONL line.
      }
    }
    return { recentCount: lines.length, recent }
  } catch {
    return { recentCount: 0, recent: [] }
  }
}

import { accessSync, constants as fsConstants } from 'node:fs'
import { delimiter } from 'node:path'

function isExecutableOnPath(cmd) {
  if (!cmd) return false
  if (cmd.includes('/')) {
    try {
      accessSync(cmd, fsConstants.X_OK)
      return true
    } catch {
      return false
    }
  }
  const pathEnv = process.env.PATH ?? ''
  for (const dir of pathEnv.split(delimiter)) {
    if (!dir) continue
    try {
      accessSync(join(dir, cmd), fsConstants.X_OK)
      return true
    } catch {
      // Keep scanning PATH
    }
  }
  return false
}

/**
 * Detect installed workstation toolchains and opt-in overlay states (booleans only, never secrets).
 */
export function readWorkstationCapabilities(env = process.env) {
  const extraPatches = (env.DSH_EXTRA_PATCHES ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
  const chromiumPath = env.DSH_CHROMIUM_PATH?.trim() || '/usr/local/bin/chromium-headless'
  const rustAnalyzer = isExecutableOnPath('rust-analyzer')
  const typescriptLsp = isExecutableOnPath('typescript-language-server')
  const pyrightLsp = isExecutableOnPath('pyright-langserver')
  const chromiumAvailable = isExecutableOnPath(chromiumPath)
  const lspRequested =
    env.DSH_ENABLE_LSP === '1' || extraPatches.some((p) => p.endsWith('lsp.patch.yml'))
  const browserRequested =
    env.DSH_ENABLE_BROWSER === '1' || extraPatches.some((p) => p.endsWith('browser-use.patch.yml'))
  const imOverlayEnabled = extraPatches.some((p) => p.endsWith('im-connector.patch.yml'))

  return {
    lsp: {
      enabled: lspRequested && rustAnalyzer && typescriptLsp && pyrightLsp,
      rustAnalyzer,
      typescript: typescriptLsp,
      pyright: pyrightLsp,
    },
    browserUse: {
      enabled: browserRequested && chromiumAvailable,
      chromiumAvailable,
    },
    imConnector: {
      overlayEnabled: imOverlayEnabled,
      telegramConfigured: Boolean(env.DSH_TELEGRAM_BOT_TOKEN?.trim()),
      qqEnabled: env.DSH_IM_ENABLE_QQ === '1',
    },
    toolchains: {
      rustc: isExecutableOnPath('rustc'),
      cargo: isExecutableOnPath('cargo'),
      python3: isExecutableOnPath('python3'),
      ruff: isExecutableOnPath('ruff'),
      typescript: isExecutableOnPath('tsc'),
    },
  }
}

/**
 * Collect strictly read-only, secret-free ops and security status for `GET /api/ops/status`.
 * Never reads `.env`, token hashes, cookies, or private keys.
 * @param {{ dshHome: string, workspaceRoot: string, backupDir?: string, tokensFile?: string, auditLogPath?: string, env?: NodeJS.ProcessEnv }} opts
 */
export function collectOpsStatus(opts) {
  const dshHome = resolve(opts.dshHome)
  const workspaceRoot = resolve(opts.workspaceRoot)
  const tokensFile = opts.tokensFile ?? join(dshHome, 'auth-tokens.json')
  const auditLogPath = opts.auditLogPath ?? join(dshHome, 'auth-audit.jsonl')
  return {
    generatedAt: new Date().toISOString(),
    readOnly: true,
    server: {
      uptimeSeconds: Math.floor(process.uptime()),
      nodeVersion: process.version,
      platform: process.platform,
      arch: process.arch,
      memoryRssBytes: process.memoryUsage().rss,
    },
    dataDisk: readDiskStats(dshHome),
    workspacesDisk: readDiskStats(workspaceRoot),
    backups: readBackupStatus(opts.backupDir),
    tokens: readRedactedTokens(tokensFile),
    audit: readRedactedAuditSummary(auditLogPath),
    capabilities: readWorkstationCapabilities(opts.env ?? process.env),
  }
}

async function handleWorkspaceClone(request, workspaceRoot) {
  let rawBody
  try {
    rawBody = await request.json()
  } catch {
    return Response.json({ error: 'Invalid JSON request body.' }, { status: 400, headers: { 'cache-control': 'no-store' } })
  }
  const validated = validateWorkspaceCloneRequest(rawBody, workspaceRoot)
  if (!validated.ok) {
    return Response.json({ error: validated.error }, { status: validated.status, headers: { 'cache-control': 'no-store' } })
  }
  const result = await runWorkspaceClone(validated.spec, request.signal)
  if (!result.ok) {
    return Response.json({ error: result.error }, { status: result.status, headers: { 'cache-control': 'no-store' } })
  }
  return Response.json(result.value, { status: 200, headers: { 'cache-control': 'no-store' } })
}

function parseCoordinate(value) {
  if (value === null || !NUMERIC_COORD.test(value)) return undefined
  const num = Number(value)
  return Number.isSafeInteger(num) ? num : undefined
}

function handleChangesSummary(workspaceChanges, request) {
  const query = new URL(request.url).searchParams
  const id = query.get('sessionId')
  const seq = parseCoordinate(query.get('seq'))
  if (!id || seq === undefined) {
    return new Response('Invalid change summary coordinates.', { status: 400 })
  }
  const summary = workspaceChanges.summary(id, seq)
  if (summary === undefined) {
    return new Response('Change summary unavailable.', { status: 404 })
  }
  const { turn, cwd, files, total, added, deleted } = summary
  return Response.json(
    { turn, cwd, files, total, added, deleted },
    { headers: { 'cache-control': 'no-store' } },
  )
}

async function handleChangesDiff(workspaceChanges, request) {
  const query = new URL(request.url).searchParams
  const id = query.get('sessionId')
  const seq = parseCoordinate(query.get('seq'))
  const index = parseCoordinate(query.get('index'))
  if (!id || seq === undefined || index === undefined) {
    return new Response('Invalid changed file coordinates.', { status: 400 })
  }
  try {
    const diff = await workspaceChanges.diff(id, seq, index, request.signal)
    if (diff === undefined) {
      return new Response('Change comparison unavailable.', { status: 404 })
    }
    return Response.json(diff, { headers: { 'cache-control': 'no-store' } })
  } catch {
    request.signal.throwIfAborted()
    return new Response('Change comparison unavailable.', { status: 500 })
  }
}

/**
 * Mount `/healthz`, optional static SPA fallback, workspace-changes routes, and readiness log.
 * @param {import('@deepseek-ai/cordis').Context} ctx
 */
export function apply(ctx) {
  const dshHome = resolve(process.env.DSH_HOME?.trim() || '/var/lib/dsh')
  const workspaceRoot = resolve(process.env.DSH_WORKSPACE_ROOT?.trim() || '/workspaces')
  const backupDir = process.env.DSH_BACKUP_DIR?.trim() || ''
  const tokensFile = process.env.DSH_TOKENS_FILE?.trim() || join(dshHome, 'auth-tokens.json')
  const auditLogPath = process.env.DSH_AUTH_AUDIT_LOG ?? join(dshHome, 'auth-audit.jsonl')

  ctx.inject(['connection'], (child) => {
    const lifetime = new AbortController()
    const pending = new Set()
    child.effect(() => async () => {
      lifetime.abort()
      await Promise.allSettled(pending)
    }, 'api-server-runtime: workspace-clone lifetime')

    child.effect(() => child.connection.fetch.register({
      path: OPS_STATUS_PATH,
      methods: ['GET'],
      requestBody: 'buffered',
      fetch: () => Promise.resolve(Response.json(
        collectOpsStatus({ dshHome, workspaceRoot, backupDir, tokensFile, auditLogPath }),
        { status: 200, headers: { 'cache-control': 'no-store' } },
      )),
    }), 'api-server-runtime: /api/ops/status')

    child.effect(() => child.connection.fetch.register({
      path: WORKSPACE_CLONE_PATH,
      methods: ['POST'],
      requestBody: 'buffered',
      fetch: (request) => {
        const scoped = new Request(request, {
          signal: AbortSignal.any([request.signal, lifetime.signal]),
        })
        const task = handleWorkspaceClone(scoped, workspaceRoot)
        pending.add(task)
        void task.then(() => { pending.delete(task) }, () => { pending.delete(task) })
        return task
      },
    }), 'api-server-runtime: /api/workspace.clone')

    const registerScopedGitRoute = (routePath, handler) => {
      child.effect(() => child.connection.fetch.register({
        path: routePath,
        methods: ['GET'],
        requestBody: 'buffered',
        fetch: (request) => {
          const scoped = new Request(request, {
            signal: AbortSignal.any([request.signal, lifetime.signal]),
          })
          const task = handler(scoped, workspaceRoot)
          pending.add(task)
          void task.then(() => { pending.delete(task) }, () => { pending.delete(task) })
          return task
        },
      }), `api-server-runtime: ${routePath}`)
    }

    registerScopedGitRoute(GIT_STATUS_PATH, handleGitStatusRequest)
    registerScopedGitRoute(GIT_BRANCHES_PATH, handleGitBranchesRequest)
    registerScopedGitRoute(GIT_GRAPH_PATH, handleGitGraphRequest)
    registerScopedGitRoute(GIT_COMMIT_PATH, handleGitCommitRequest)
    registerScopedGitRoute(GIT_DIFF_PATH, handleGitDiffRequest)
  })

  ctx.inject(['connection', 'workspaceChanges'], (child) => {
    const lifetime = new AbortController()
    const pending = new Set()
    child.effect(() => async () => {
      lifetime.abort()
      await Promise.allSettled(pending)
    }, 'api-server-runtime: changes-diff lifetime')

    child.effect(() => child.connection.fetch.register({
      path: CHANGED_FILES_PATH,
      methods: ['GET'],
      requestBody: 'buffered',
      fetch: request => Promise.resolve(handleChangesSummary(child.workspaceChanges, request)),
    }), 'api-server-runtime: /api/changes.summary')

    child.effect(() => child.connection.fetch.register({
      path: CHANGES_DIFF_PATH,
      methods: ['GET'],
      requestBody: 'buffered',
      fetch: (request) => {
        const scoped = new Request(request, {
          signal: AbortSignal.any([request.signal, lifetime.signal]),
        })
        const task = handleChangesDiff(child.workspaceChanges, scoped)
        pending.add(task)
        void task.then(() => { pending.delete(task) }, () => { pending.delete(task) })
        return task
      },
    }), 'api-server-runtime: /api/changes.diff')
  })

  let ready = false

  const rawWebDir = process.env.DSH_WEB_DIST_DIR?.trim() ?? ''
  const distRoot = rawWebDir.length > 0 ? resolve(rawWebDir) : ''
  const webEnabled = distRoot.length > 0 && existsSync(resolve(distRoot, 'index.html'))

  const markReady = () => {
    ready = true
    const origin = ctx.webServer.getOrigin()
    const webNote = webEnabled ? `, web: ${distRoot}` : ', mode: clientless'
    process.stdout.write(`[dsh-api-server] ready at ${origin} (healthz: ${origin}/healthz${webNote})\n`)
  }

  const appReady = ctx.get('appReady')
  if (appReady === undefined) {
    markReady()
  } else {
    ctx.effect(() => {
      let active = true
      const cancel = appReady.onReady(() => {
        if (active) markReady()
      })
      return () => {
        active = false
        cancel()
      }
    }, 'api-server-runtime: appReady')
  }

  ctx.effect(() => ctx.webServer.register({
    kind: 'exact',
    path: '/healthz',
    auth: 'anonymous',
    handler(req, res) {
      if (req.method !== 'GET' && req.method !== 'HEAD') {
        res.writeHead(405, { Allow: 'GET, HEAD', 'Cache-Control': 'no-store' })
        res.end()
        return
      }
      const status = ready ? 200 : 503
      const payload = JSON.stringify({ ok: ready, ready, mode: 'api-server', web: webEnabled })
      res.writeHead(status, {
        'Content-Type': 'application/json; charset=utf-8',
        'Cache-Control': 'no-store',
        'Content-Length': String(Buffer.byteLength(payload)),
      })
      if (req.method === 'HEAD') res.end()
      else res.end(payload)
    },
  }), 'api-server-runtime: /healthz')

  if (webEnabled) {
    ctx.effect(() => ctx.webServer.registerFallback({
      auth: 'anonymous',
      handler(req, res) {
        if (req.method !== 'GET' && req.method !== 'HEAD') {
          res.writeHead(405, { Allow: 'GET, HEAD', 'Cache-Control': 'no-store' })
          res.end()
          return
        }
        const resolved = resolveStaticTarget(distRoot, req.url ?? '/')
        if (resolved.kind === 'not-found') {
          res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8', 'Cache-Control': 'no-store' })
          res.end('not found')
          return
        }
        const ext = extname(resolved.filePath).toLowerCase()
        const contentType = MIME_TYPES[ext] ?? 'application/octet-stream'
        const headers = {
          'Content-Type': contentType,
          'Cache-Control': resolved.cacheControl,
          'X-Content-Type-Options': 'nosniff',
          'Referrer-Policy': 'no-referrer',
          'X-Frame-Options': 'DENY',
        }
        if (resolved.isServiceWorker) {
          headers['Service-Worker-Allowed'] = '/'
        }
        try {
          const st = statSync(resolved.filePath)
          headers['Content-Length'] = String(st.size)
        } catch {
          res.writeHead(404, { 'Cache-Control': 'no-store' })
          res.end('not found')
          return
        }
        res.writeHead(200, headers)
        if (req.method === 'HEAD') {
          res.end()
          return
        }
        const stream = createReadStream(resolved.filePath)
        stream.on('error', () => {
          if (!res.headersSent) res.writeHead(500)
          res.end()
        })
        stream.pipe(res)
      },
    }), 'api-server-runtime: static web fallback')
  }
}
