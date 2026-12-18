/**
 * Controlled read-only Git repository inspection endpoints for DSH API Server:
 *   - GET /api/git/status
 *   - GET /api/git/branches
 *   - GET /api/git/graph
 *   - GET /api/git/commit
 *   - GET /api/git/diff
 *
 * Security invariants:
 *   1. Every requested directory AND its `git rev-parse --show-toplevel` root must stay
 *      strictly inside `DSH_WORKSPACE_ROOT` after `realpathSync`.
 *   2. Every `git` process executes through `execFile('git', argv)` (zero shell interpolation)
 *      with `-c core.hooksPath=/dev/null`, `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`,
 *      and `--` separators before any pathspec or revision.
 *   3. Output bytes, commit pages, file lists, and execution timeouts are strictly bounded.
 */
import { execFile } from 'node:child_process'
import { realpathSync, statSync } from 'node:fs'
import { resolve, sep } from 'node:path'

export const GIT_STATUS_PATH = '/api/git/status'
export const GIT_BRANCHES_PATH = '/api/git/branches'
export const GIT_GRAPH_PATH = '/api/git/graph'
export const GIT_COMMIT_PATH = '/api/git/commit'
export const GIT_DIFF_PATH = '/api/git/diff'

const DEFAULT_GIT_TIMEOUT_MS = 15_000
const MAX_GIT_STDOUT_BYTES = 4 * 1024 * 1024
const MAX_DIFF_PARSE_BYTES = 1_500_000
const MAX_GRAPH_LIMIT = 200
const DEFAULT_GRAPH_LIMIT = 80
const MAX_GRAPH_SKIP = 10_000
const MAX_STATUS_ENTRIES = 500
const MAX_COMMIT_FILES = 500
const MAX_BRANCH_ENTRIES = 200
const MAX_TAG_ENTRIES = 100

const SAFE_SHA_RE = /^[0-9a-fA-F]{4,64}$/
const SAFE_REF_RE = /^[A-Za-z0-9._/@^~-]+$/

const HARDENED_GIT_PREFIX = [
  '-c', 'core.hooksPath=/dev/null',
  '-c', 'protocol.ext.allow=never',
  '-c', 'protocol.file.allow=never',
]

function isWithinRoot(rootReal, candidateReal) {
  return candidateReal === rootReal || candidateReal.startsWith(rootReal + sep)
}

/**
 * Validate a Git object id (4..64 hex characters).
 * @param {string | null | undefined} raw
 * @returns {string | null}
 */
export function validateGitSha(raw) {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  return SAFE_SHA_RE.test(trimmed) ? trimmed : null
}

/**
 * Validate a Git branch/tag ref filter without option injection or traversal sequences.
 * @param {string | null | undefined} raw
 * @returns {string | null}
 */
export function validateGitRef(raw) {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  if (
    trimmed.length === 0
    || trimmed.length > 256
    || trimmed.startsWith('-')
    || trimmed.startsWith('/')
    || trimmed.endsWith('/')
    || trimmed.endsWith('.lock')
    || trimmed.includes('..')
    || trimmed.includes('@{')
    || !SAFE_REF_RE.test(trimmed)
  ) {
    return null
  }
  return trimmed
}

/**
 * Validate a repo-relative file pathspec for diff filtering.
 * @param {string | null | undefined} raw
 * @returns {string | null}
 */
export function validateGitRelFile(raw) {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  if (
    trimmed.length === 0
    || trimmed.length > 512
    || trimmed.startsWith('-')
    || trimmed.startsWith('/')
    || trimmed.includes('\0')
    || trimmed.includes('\r')
    || trimmed.includes('\n')
    || trimmed.includes('\\')
  ) {
    return null
  }
  const parts = trimmed.split('/')
  if (parts.some(seg => seg === '' || seg === '..')) {
    return null
  }
  return trimmed
}

/**
 * Execute one hardened read-only `git` command in `cwd`.
 * @param {string} cwd
 * @param {readonly string[]} args
 * @param {AbortSignal} signal
 * @param {{ timeoutMs?: number, maxBuffer?: number }} [options]
 * @returns {Promise<{ exitCode: number, stdout: string, stderr: string, truncated?: boolean }>}
 */
function runGit(cwd, args, signal, options = {}) {
  const timeoutMs = options.timeoutMs ?? DEFAULT_GIT_TIMEOUT_MS
  const maxBuffer = options.maxBuffer ?? MAX_GIT_STDOUT_BYTES
  const combinedSignal = AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)])

  return new Promise((resolvePromise, rejectPromise) => {
    execFile(
      'git',
      [...HARDENED_GIT_PREFIX, ...args],
      {
        cwd,
        signal: combinedSignal,
        maxBuffer,
        encoding: 'utf8',
        env: {
          ...process.env,
          GIT_TERMINAL_PROMPT: '0',
          GIT_OPTIONAL_LOCKS: '0',
          LC_ALL: 'C',
        },
      },
      (err, stdout = '', stderr = '') => {
        if (!err) {
          resolvePromise({ exitCode: 0, stdout, stderr })
          return
        }
        if (err.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER') {
          resolvePromise({ exitCode: 0, stdout, stderr, truncated: true })
          return
        }
        if (typeof err.code === 'number') {
          resolvePromise({ exitCode: err.code, stdout, stderr })
          return
        }
        rejectPromise(err)
      },
    )
  })
}

/**
 * Resolve `rawPath` inside `workspaceRoot` and locate its containing Git toplevel strictly within `workspaceRoot`.
 * @param {string | null} rawPath
 * @param {string} workspaceRoot
 * @param {AbortSignal} signal
 * @returns {Promise<{ ok: true, isGitRepo: true, repoRoot: string, requestedDir: string } | { ok: true, isGitRepo: false, requestedDir: string } | { ok: false, status: number, error: string }>}
 */
export async function resolveSafeGitRepo(rawPath, workspaceRoot, signal) {
  let rootReal
  try {
    rootReal = realpathSync(resolve(workspaceRoot))
    if (!statSync(rootReal).isDirectory()) {
      return { ok: false, status: 500, error: 'Configured workspace root is not a directory.' }
    }
  } catch {
    return { ok: false, status: 500, error: 'Configured workspace root is unavailable.' }
  }

  const candidateRaw = typeof rawPath === 'string' && rawPath.trim().length > 0 ? rawPath.trim() : rootReal
  if (candidateRaw.includes('\0') || candidateRaw.includes('\r') || candidateRaw.includes('\n')) {
    return { ok: false, status: 400, error: 'Invalid repository path.' }
  }

  let dirReal
  try {
    const resolved = resolve(rootReal, candidateRaw)
    dirReal = realpathSync(resolved)
    const st = statSync(dirReal)
    if (!st.isDirectory()) {
      return { ok: false, status: 400, error: 'Target path must be an existing directory.' }
    }
  } catch {
    return { ok: false, status: 404, error: 'Target directory does not exist.' }
  }

  if (!isWithinRoot(rootReal, dirReal)) {
    return { ok: false, status: 400, error: 'Target directory must stay inside workspace root.' }
  }

  const probe = await runGit(dirReal, ['rev-parse', '--show-toplevel'], signal)
  if (probe.exitCode !== 0) {
    return { ok: true, isGitRepo: false, requestedDir: dirReal }
  }

  const toplevelRaw = probe.stdout.trim()
  if (!toplevelRaw) {
    return { ok: true, isGitRepo: false, requestedDir: dirReal }
  }

  let toplevelReal
  try {
    toplevelReal = realpathSync(toplevelRaw)
  } catch {
    return { ok: true, isGitRepo: false, requestedDir: dirReal }
  }

  // Never allow querying a parent repository that lives above DSH_WORKSPACE_ROOT.
  if (!isWithinRoot(rootReal, toplevelReal)) {
    return { ok: true, isGitRepo: false, requestedDir: dirReal }
  }

  return { ok: true, isGitRepo: true, repoRoot: toplevelReal, requestedDir: dirReal }
}

/**
 * Parse `git status --porcelain=v2 --branch -z` output into structured status fields.
 * @param {string} raw
 * @param {string} repoRoot
 */
export function parsePorcelainV2Status(raw, repoRoot) {
  let branch = null
  let oid = null
  let upstream = null
  let ahead = 0
  let behind = 0
  let detached = false
  const staged = []
  const unstaged = []
  const untracked = []
  let truncated = false

  const tokens = raw.split('\0')
  let idx = 0
  while (idx < tokens.length) {
    const entry = tokens[idx]
    idx += 1
    if (!entry) continue

    if (entry.startsWith('# branch.oid ')) {
      const val = entry.slice('# branch.oid '.length).trim()
      oid = val === '(initial)' ? null : val
    } else if (entry.startsWith('# branch.head ')) {
      const val = entry.slice('# branch.head '.length).trim()
      if (val === '(detached)') {
        detached = true
        branch = null
      } else {
        branch = val
      }
    } else if (entry.startsWith('# branch.upstream ')) {
      upstream = entry.slice('# branch.upstream '.length).trim() || null
    } else if (entry.startsWith('# branch.ab ')) {
      const m = /\+(\d+)\s+-(\d+)/.exec(entry)
      if (m) {
        ahead = Number(m[1])
        behind = Number(m[2])
      }
    } else if (entry.startsWith('1 ')) {
      // `1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>`
      const xy = entry.slice(2, 4)
      const pathMatch = /^1 .{2} .{4} \S+ \S+ \S+ \S+ \S+ (.+)$/.exec(entry)
      const filePath = pathMatch?.[1] ?? ''
      if (!filePath) continue
      const x = xy[0]
      const y = xy[1]
      if (x && x !== '.') {
        if (staged.length < MAX_STATUS_ENTRIES) {
          staged.push({ path: filePath, origPath: null, status: x })
        } else {
          truncated = true
        }
      }
      if (y && y !== '.') {
        if (unstaged.length < MAX_STATUS_ENTRIES) {
          unstaged.push({ path: filePath, origPath: null, status: y })
        } else {
          truncated = true
        }
      }
    } else if (entry.startsWith('2 ')) {
      // `2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>`
      const xy = entry.slice(2, 4)
      const pathMatch = /^2 .{2} .{4} \S+ \S+ \S+ \S+ \S+ \S+ (.+)$/.exec(entry)
      const filePath = pathMatch?.[1] ?? ''
      const origPath = tokens[idx] ?? null
      idx += 1
      if (!filePath) continue
      const x = xy[0]
      const y = xy[1]
      if (x && x !== '.') {
        if (staged.length < MAX_STATUS_ENTRIES) {
          staged.push({ path: filePath, origPath, status: x })
        } else {
          truncated = true
        }
      }
      if (y && y !== '.') {
        if (unstaged.length < MAX_STATUS_ENTRIES) {
          unstaged.push({ path: filePath, origPath, status: y })
        } else {
          truncated = true
        }
      }
    } else if (entry.startsWith('u ')) {
      const pathMatch = /^u .{2} .{4} \S+ \S+ \S+ \S+ \S+ \S+ \S+ (.+)$/.exec(entry)
      const filePath = pathMatch?.[1] ?? ''
      if (filePath) {
        if (unstaged.length < MAX_STATUS_ENTRIES) {
          unstaged.push({ path: filePath, origPath: null, status: 'U' })
        } else {
          truncated = true
        }
      }
    } else if (entry.startsWith('? ')) {
      const filePath = entry.slice(2)
      if (filePath) {
        if (untracked.length < MAX_STATUS_ENTRIES) {
          untracked.push(filePath)
        } else {
          truncated = true
        }
      }
    }
  }

  return {
    isGitRepo: true,
    repoRoot,
    branch,
    oid,
    upstream,
    ahead,
    behind,
    detached,
    clean: staged.length === 0 && unstaged.length === 0 && untracked.length === 0,
    staged,
    unstaged,
    untracked,
    truncated,
  }
}

/**
 * Parse `%D` decoration list from `git log --decorate=full` into typed ref badges.
 * @param {string} raw
 * @returns {Array<{ kind: 'head' | 'local' | 'remote' | 'tag', name: string, isHead: boolean }>}
 */
export function parseDecorations(raw) {
  if (!raw || !raw.trim()) return []
  const refs = []
  for (const part of raw.split(',')) {
    const item = part.trim()
    if (!item) continue
    if (item === 'HEAD') {
      refs.push({ kind: 'head', name: 'HEAD', isHead: true })
    } else if (item.startsWith('HEAD -> ')) {
      const target = item.slice('HEAD -> '.length).trim()
      const name = target.startsWith('refs/heads/') ? target.slice('refs/heads/'.length) : target
      refs.push({ kind: 'local', name, isHead: true })
    } else if (item.startsWith('tag: ')) {
      const target = item.slice('tag: '.length).trim()
      const name = target.startsWith('refs/tags/') ? target.slice('refs/tags/'.length) : target
      refs.push({ kind: 'tag', name, isHead: false })
    } else if (item.startsWith('refs/heads/')) {
      refs.push({ kind: 'local', name: item.slice('refs/heads/'.length), isHead: false })
    } else if (item.startsWith('refs/remotes/')) {
      const name = item.slice('refs/remotes/'.length)
      if (!name.endsWith('/HEAD')) {
        refs.push({ kind: 'remote', name, isHead: false })
      }
    }
  }
  return refs
}

/**
 * Parse unified patch text emitted by `git show` or `git diff` into structured per-file hunks.
 * @param {string} patchText
 */
export function parseUnifiedPatch(patchText) {
  const files = []
  if (!patchText) return files

  const lines = patchText.split(/\r?\n/)
  let current = null
  let currentHunk = null

  const flushHunk = () => {
    if (current && currentHunk) {
      current.hunks.push(currentHunk)
      currentHunk = null
    }
  }

  const flushFile = () => {
    flushHunk()
    if (current) {
      files.push(current)
      current = null
    }
  }

  for (const line of lines) {
    if (line.startsWith('diff --git ')) {
      flushFile()
      const m = /^diff --git a\/(.+?) b\/(.+)$/.exec(line)
      const oldPath = m?.[1] ?? ''
      const newPath = m?.[2] ?? ''
      current = {
        path: newPath || oldPath,
        oldPath: oldPath !== newPath ? oldPath : null,
        status: 'M',
        binary: false,
        additions: 0,
        deletions: 0,
        hunks: [],
      }
      continue
    }

    if (!current) continue

    if (line.startsWith('new file mode ')) {
      current.status = 'A'
    } else if (line.startsWith('deleted file mode ')) {
      current.status = 'D'
    } else if (line.startsWith('rename from ')) {
      current.status = 'R'
      current.oldPath = line.slice('rename from '.length)
    } else if (line.startsWith('rename to ')) {
      current.status = 'R'
      current.path = line.slice('rename to '.length)
    } else if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      current.binary = true
    } else if (line.startsWith('@@ ')) {
      flushHunk()
      const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/.exec(line)
      currentHunk = {
        header: line,
        oldStart: m ? Number(m[1]) : 1,
        oldLines: m ? (m[2] !== undefined ? Number(m[2]) : 1) : 0,
        newStart: m ? Number(m[3]) : 1,
        newLines: m ? (m[4] !== undefined ? Number(m[4]) : 1) : 0,
        lines: [],
      }
    } else if (currentHunk) {
      if (line.startsWith('+') && !line.startsWith('+++')) {
        current.additions += 1
        currentHunk.lines.push(line)
      } else if (line.startsWith('-') && !line.startsWith('---')) {
        current.deletions += 1
        currentHunk.lines.push(line)
      } else if (line.startsWith(' ') || line.startsWith('\\')) {
        currentHunk.lines.push(line)
      }
    }
  }

  flushFile()
  return files
}

/**
 * Read working-tree & branch status for a repository inside `workspaceRoot`.
 */
export async function getGitStatus(rawPath, workspaceRoot, signal) {
  const repo = await resolveSafeGitRepo(rawPath, workspaceRoot, signal)
  if (!repo.ok) return repo
  if (!repo.isGitRepo) {
    return {
      ok: true,
      value: {
        isGitRepo: false,
        repoRoot: null,
        branch: null,
        oid: null,
        upstream: null,
        ahead: 0,
        behind: 0,
        detached: false,
        clean: true,
        staged: [],
        unstaged: [],
        untracked: [],
        truncated: false,
      },
    }
  }

  const out = await runGit(repo.repoRoot, ['status', '--porcelain=v2', '--branch', '-z'], signal)
  if (out.exitCode !== 0) {
    return { ok: false, status: 500, error: out.stderr.trim() || 'git status failed.' }
  }
  return { ok: true, value: parsePorcelainV2Status(out.stdout, repo.repoRoot) }
}

/**
 * List local branches, remote branches, and tags sorted by recency.
 */
export async function getGitBranches(rawPath, workspaceRoot, signal) {
  const repo = await resolveSafeGitRepo(rawPath, workspaceRoot, signal)
  if (!repo.ok) return repo
  if (!repo.isGitRepo) {
    return {
      ok: true,
      value: { isGitRepo: false, repoRoot: null, current: null, locals: [], remotes: [], tags: [] },
    }
  }

  const fmt = '%(refname)\x1f%(refname:short)\x1f%(objectname)\x1f%(upstream:short)\x1f%(HEAD)\x1f%(committerdate:unix)\x1f%(subject)\x1e'
  const out = await runGit(
    repo.repoRoot,
    ['for-each-ref', '--sort=-committerdate', `--format=${fmt}`, 'refs/heads', 'refs/remotes', 'refs/tags'],
    signal,
  )
  if (out.exitCode !== 0) {
    return { ok: false, status: 500, error: out.stderr.trim() || 'git for-each-ref failed.' }
  }

  const locals = []
  const remotes = []
  const tags = []
  let current = null

  for (const record of out.stdout.split('\x1e')) {
    const trimmed = record.replace(/^\r?\n/, '')
    if (!trimmed) continue
    const [fullRef = '', shortName = '', oid = '', upstream = '', headFlag = '', dateStr = '0', subject = ''] = trimmed.split('\x1f')
    const date = Number.isFinite(Number(dateStr)) ? Number(dateStr) : 0
    if (fullRef.startsWith('refs/heads/')) {
      const isCurrent = headFlag.trim() === '*'
      if (isCurrent) current = shortName
      if (locals.length < MAX_BRANCH_ENTRIES) {
        locals.push({
          name: shortName,
          oid,
          upstream: upstream || null,
          subject,
          date,
          isCurrent,
        })
      }
    } else if (fullRef.startsWith('refs/remotes/')) {
      if (!shortName.endsWith('/HEAD') && remotes.length < MAX_BRANCH_ENTRIES) {
        remotes.push({ name: shortName, oid, subject, date })
      }
    } else if (fullRef.startsWith('refs/tags/')) {
      if (tags.length < MAX_TAG_ENTRIES) {
        tags.push({ name: shortName, oid, subject, date })
      }
    }
  }

  return {
    ok: true,
    value: {
      isGitRepo: true,
      repoRoot: repo.repoRoot,
      current,
      locals,
      remotes,
      tags,
    },
  }
}

/**
 * Read topological commit graph page with parent OIDs and ref decorations.
 */
export async function getGitGraph(params, workspaceRoot, signal) {
  const limitRaw = params.limit !== undefined && params.limit !== null && params.limit !== ''
    ? Number(params.limit)
    : DEFAULT_GRAPH_LIMIT
  const skipRaw = params.skip !== undefined && params.skip !== null && params.skip !== ''
    ? Number(params.skip)
    : 0
  if (!Number.isInteger(limitRaw) || limitRaw < 1 || limitRaw > MAX_GRAPH_LIMIT) {
    return { ok: false, status: 400, error: `limit must be an integer between 1 and ${MAX_GRAPH_LIMIT}.` }
  }
  if (!Number.isInteger(skipRaw) || skipRaw < 0 || skipRaw > MAX_GRAPH_SKIP) {
    return { ok: false, status: 400, error: `skip must be an integer between 0 and ${MAX_GRAPH_SKIP}.` }
  }

  let branchRef = null
  if (params.branch && String(params.branch).trim().length > 0) {
    branchRef = validateGitRef(String(params.branch))
    if (!branchRef) {
      return { ok: false, status: 400, error: 'Invalid Git branch or ref name.' }
    }
  }

  const repo = await resolveSafeGitRepo(params.path ?? null, workspaceRoot, signal)
  if (!repo.ok) return repo
  if (!repo.isGitRepo) {
    return { ok: true, value: { isGitRepo: false, repoRoot: null, headOid: null, commits: [], hasMore: false } }
  }

  const search = typeof params.search === 'string' ? params.search.trim().slice(0, 200) : ''

  const headRes = await runGit(repo.repoRoot, ['rev-parse', '--verify', 'HEAD'], signal)
  const headOid = headRes.exitCode === 0 ? headRes.stdout.trim() || null : null
  if (!headOid && !branchRef) {
    return { ok: true, value: { isGitRepo: true, repoRoot: repo.repoRoot, headOid: null, commits: [], hasMore: false } }
  }

  const args = [
    'log',
    '--topo-order',
    '--decorate=full',
    `--max-count=${limitRaw + 1}`,
    `--skip=${skipRaw}`,
    '--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e',
  ]
  if (search.length > 0) {
    args.push('--fixed-strings', '--regexp-ignore-case', `--grep=${search}`)
  }
  if (branchRef) {
    args.push(branchRef, '--')
  } else {
    args.push('--all', '--')
  }

  const out = await runGit(repo.repoRoot, args, signal)
  if (out.exitCode !== 0) {
    return { ok: false, status: 400, error: out.stderr.trim() || 'git log failed.' }
  }

  const parsed = []
  for (const record of out.stdout.split('\x1e')) {
    const trimmed = record.replace(/^\r?\n/, '')
    if (!trimmed) continue
    const [
      oid = '',
      shortOid = '',
      parentsStr = '',
      authorName = '',
      authorEmail = '',
      tsStr = '0',
      decorations = '',
      subject = '',
    ] = trimmed.split('\x1f')
    if (!oid) continue
    parsed.push({
      oid,
      shortOid,
      parents: parentsStr.trim() ? parentsStr.trim().split(/\s+/) : [],
      authorName,
      authorEmail,
      timestamp: Number.isFinite(Number(tsStr)) ? Number(tsStr) : 0,
      subject,
      refs: parseDecorations(decorations),
    })
  }

  const hasMore = parsed.length > limitRaw
  const commits = hasMore ? parsed.slice(0, limitRaw) : parsed

  return {
    ok: true,
    value: {
      isGitRepo: true,
      repoRoot: repo.repoRoot,
      headOid,
      commits,
      hasMore,
    },
  }
}

/**
 * Read full commit metadata and changed file list for one commit SHA.
 */
export async function getGitCommitDetail(rawPath, rawSha, workspaceRoot, signal) {
  const sha = validateGitSha(rawSha)
  if (!sha) {
    return { ok: false, status: 400, error: 'Invalid commit SHA.' }
  }
  const repo = await resolveSafeGitRepo(rawPath, workspaceRoot, signal)
  if (!repo.ok) return repo
  if (!repo.isGitRepo) {
    return { ok: false, status: 404, error: 'Target directory is not a Git repository.' }
  }

  const metaOut = await runGit(
    repo.repoRoot,
    [
      'show',
      '--no-patch',
      '--decorate=full',
      '--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ct%x1f%D%x1f%s%x1f%b',
      sha,
      '--',
    ],
    signal,
  )
  if (metaOut.exitCode !== 0) {
    return { ok: false, status: 404, error: metaOut.stderr.trim() || 'Commit not found.' }
  }

  const [
    oid = '',
    shortOid = '',
    parentsStr = '',
    authorName = '',
    authorEmail = '',
    authorTs = '0',
    committerName = '',
    committerTs = '0',
    decorations = '',
    subject = '',
    body = '',
  ] = metaOut.stdout.split('\x1f')

  const [nameStatusOut, numstatOut] = await Promise.all([
    runGit(
      repo.repoRoot,
      ['show', '--name-status', '--format=', '-m', '--first-parent', '--find-renames', '-z', sha, '--'],
      signal,
    ),
    runGit(
      repo.repoRoot,
      ['show', '--numstat', '--format=', '-m', '--first-parent', '--find-renames', '-z', sha, '--'],
      signal,
    ),
  ])

  const statusMap = new Map()
  if (nameStatusOut.exitCode === 0) {
    const parts = nameStatusOut.stdout.split('\0')
    let i = 0
    while (i < parts.length) {
      const code = parts[i]?.trim() ?? ''
      i += 1
      if (!code) continue
      const tag = code[0]
      if (tag === 'R' || tag === 'C') {
        const oldPath = parts[i] ?? ''
        const newPath = parts[i + 1] ?? ''
        i += 2
        if (newPath) {
          statusMap.set(newPath, { status: tag, oldPath })
        }
      } else {
        const filePath = parts[i] ?? ''
        i += 1
        if (filePath) {
          statusMap.set(filePath, { status: tag, oldPath: null })
        }
      }
    }
  }

  const allFiles = []
  if (numstatOut.exitCode === 0) {
    const parts = numstatOut.stdout.split('\0')
    let i = 0
    while (i < parts.length) {
      const token = parts[i]
      i += 1
      if (!token) continue
      const m = /^(\d+|-)\t(\d+|-)\t(.*)$/.exec(token)
      if (!m) continue
      const binary = m[1] === '-' || m[2] === '-'
      const additions = binary ? 0 : Number(m[1])
      const deletions = binary ? 0 : Number(m[2])
      let filePath = m[3]
      let oldPath = null
      if (filePath === '') {
        // Rename/copy entry in `numstat -z`: empty path followed by `oldPath\0newPath`.
        oldPath = parts[i] ?? null
        filePath = parts[i + 1] ?? ''
        i += 2
      }
      if (!filePath) continue
      const st = statusMap.get(filePath)
      allFiles.push({
        path: filePath,
        oldPath: st?.oldPath ?? oldPath,
        status: st?.status ?? 'M',
        additions,
        deletions,
        binary,
      })
    }
  }

  const truncated = allFiles.length > MAX_COMMIT_FILES
  const files = truncated ? allFiles.slice(0, MAX_COMMIT_FILES) : allFiles

  return {
    ok: true,
    value: {
      repoRoot: repo.repoRoot,
      commit: {
        oid: oid.trim(),
        shortOid: shortOid.trim(),
        parents: parentsStr.trim() ? parentsStr.trim().split(/\s+/) : [],
        authorName,
        authorEmail,
        timestamp: Number.isFinite(Number(authorTs)) ? Number(authorTs) : 0,
        committerName,
        committerTimestamp: Number.isFinite(Number(committerTs)) ? Number(committerTs) : 0,
        subject,
        body: body.trimEnd(),
        refs: parseDecorations(decorations),
      },
      files,
      totalFiles: allFiles.length,
      truncated,
    },
  }
}

/**
 * Read structured unified diff for a commit, staged changes, or unstaged working-tree changes.
 */
export async function getGitDiff(params, workspaceRoot, signal) {
  const scope = String(params.scope ?? 'commit').trim()
  if (scope !== 'commit' && scope !== 'staged' && scope !== 'unstaged') {
    return { ok: false, status: 400, error: 'scope must be one of: commit, staged, unstaged.' }
  }

  let sha = null
  if (scope === 'commit') {
    sha = validateGitSha(params.sha)
    if (!sha) {
      return { ok: false, status: 400, error: 'Valid commit sha is required when scope=commit.' }
    }
  }

  let file = null
  if (params.file !== undefined && params.file !== null && String(params.file).trim().length > 0) {
    file = validateGitRelFile(String(params.file))
    if (!file) {
      return { ok: false, status: 400, error: 'Invalid relative file pathspec.' }
    }
  }

  const contextRaw = params.context !== undefined && params.context !== null && params.context !== ''
    ? Number(params.context)
    : 3
  if (!Number.isInteger(contextRaw) || contextRaw < 0 || contextRaw > 20) {
    return { ok: false, status: 400, error: 'context must be an integer between 0 and 20.' }
  }

  const repo = await resolveSafeGitRepo(params.path ?? null, workspaceRoot, signal)
  if (!repo.ok) return repo
  if (!repo.isGitRepo) {
    return { ok: false, status: 404, error: 'Target directory is not a Git repository.' }
  }

  const args = scope === 'commit'
    ? ['show', '--patch', '--format=', `-U${contextRaw}`, '-m', '--first-parent', '--find-renames', sha, '--']
    : scope === 'staged'
      ? ['diff', '--cached', `-U${contextRaw}`, '--find-renames', '--']
      : ['diff', `-U${contextRaw}`, '--find-renames', '--']
  if (file) {
    args.push(file)
  }

  const out = await runGit(repo.repoRoot, args, signal, { maxBuffer: MAX_GIT_STDOUT_BYTES })
  if (out.exitCode !== 0) {
    return { ok: false, status: 400, error: out.stderr.trim() || 'git diff failed.' }
  }

  let patchText = out.stdout
  let truncated = Boolean(out.truncated)
  if (Buffer.byteLength(patchText, 'utf8') > MAX_DIFF_PARSE_BYTES) {
    patchText = Buffer.from(patchText, 'utf8').subarray(0, MAX_DIFF_PARSE_BYTES).toString('utf8')
    const lastNl = patchText.lastIndexOf('\n')
    if (lastNl > 0) patchText = patchText.slice(0, lastNl)
    truncated = true
  }

  const files = parseUnifiedPatch(patchText)

  return {
    ok: true,
    value: {
      repoRoot: repo.repoRoot,
      scope,
      sha,
      truncated,
      files,
    },
  }
}

function toJsonResponse(result) {
  if (!result.ok) {
    return Response.json(
      { error: result.error },
      { status: result.status, headers: { 'cache-control': 'no-store' } },
    )
  }
  return Response.json(result.value, { status: 200, headers: { 'cache-control': 'no-store' } })
}

export async function handleGitStatusRequest(request, workspaceRoot) {
  const q = new URL(request.url).searchParams
  return toJsonResponse(await getGitStatus(q.get('path'), workspaceRoot, request.signal))
}

export async function handleGitBranchesRequest(request, workspaceRoot) {
  const q = new URL(request.url).searchParams
  return toJsonResponse(await getGitBranches(q.get('path'), workspaceRoot, request.signal))
}

export async function handleGitGraphRequest(request, workspaceRoot) {
  const q = new URL(request.url).searchParams
  return toJsonResponse(await getGitGraph({
    path: q.get('path'),
    branch: q.get('branch'),
    limit: q.get('limit'),
    skip: q.get('skip'),
    search: q.get('search'),
  }, workspaceRoot, request.signal))
}

export async function handleGitCommitRequest(request, workspaceRoot) {
  const q = new URL(request.url).searchParams
  return toJsonResponse(await getGitCommitDetail(q.get('path'), q.get('sha'), workspaceRoot, request.signal))
}

export async function handleGitDiffRequest(request, workspaceRoot) {
  const q = new URL(request.url).searchParams
  return toJsonResponse(await getGitDiff({
    path: q.get('path'),
    scope: q.get('scope') ?? 'commit',
    sha: q.get('sha'),
    file: q.get('file'),
    context: q.get('context'),
  }, workspaceRoot, request.signal))
}
