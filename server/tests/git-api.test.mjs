import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import {
  getGitBranches,
  getGitCommitDetail,
  getGitDiff,
  getGitGraph,
  getGitStatus,
  parseDecorations,
  parseUnifiedPatch,
  validateGitRef,
  validateGitRelFile,
  validateGitSha,
} from '../profile/plugins/api-server-runtime/git.mjs'

function git(cwd, args) {
  return execFileSync('git', ['-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: 'Test Author',
      GIT_AUTHOR_EMAIL: 'author@example.com',
      GIT_COMMITTER_NAME: 'Test Author',
      GIT_COMMITTER_EMAIL: 'author@example.com',
      GIT_TERMINAL_PROMPT: '0',
    },
  }).trim()
}

function createSampleRepo(workspaceRoot, name = 'sample-repo') {
  const repoDir = path.join(workspaceRoot, name)
  fs.mkdirSync(repoDir, { recursive: true })
  git(repoDir, ['init', '-b', 'main'])

  fs.writeFileSync(path.join(repoDir, 'README.md'), '# Sample\n\nInitial version.\n')
  fs.writeFileSync(path.join(repoDir, 'app.txt'), 'line1\nline2\n')
  git(repoDir, ['add', '.'])
  git(repoDir, ['commit', '-m', 'chore: initial commit'])
  const c1 = git(repoDir, ['rev-parse', 'HEAD'])

  // Feature branch with 2 commits
  git(repoDir, ['checkout', '-b', 'feat/graph'])
  fs.writeFileSync(path.join(repoDir, 'feature.rs'), 'pub fn graph() -> usize { 1 }\n')
  git(repoDir, ['add', 'feature.rs'])
  git(repoDir, ['commit', '-m', 'feat: add graph engine'])
  const cFeat = git(repoDir, ['rev-parse', 'HEAD'])

  // Advance main concurrently and merge with --no-ff to create a multi-parent DAG
  git(repoDir, ['checkout', 'main'])
  fs.writeFileSync(path.join(repoDir, 'README.md'), '# Sample\n\nUpdated on main.\n')
  git(repoDir, ['add', 'README.md'])
  git(repoDir, ['commit', '-m', 'docs: update readme on main'])
  const cMain = git(repoDir, ['rev-parse', 'HEAD'])

  git(repoDir, ['merge', '--no-ff', 'feat/graph', '-m', 'Merge branch feat/graph into main'])
  const cMerge = git(repoDir, ['rev-parse', 'HEAD'])
  git(repoDir, ['tag', 'v0.1.0', cMerge])

  return { repoDir, c1, cFeat, cMain, cMerge }
}

test('git read APIs inspect multi-branch DAG, status, commit details, and unified diffs', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-git-api-'))
  const signal = new AbortController().signal
  try {
    const { repoDir, cFeat, cMerge } = createSampleRepo(root)
    const plainDir = path.join(root, 'not-a-repo')
    fs.mkdirSync(plainDir)

    // Working-tree modifications: one staged, one unstaged, one untracked
    fs.writeFileSync(path.join(repoDir, 'staged.txt'), 'staged content\n')
    git(repoDir, ['add', 'staged.txt'])
    fs.writeFileSync(path.join(repoDir, 'app.txt'), 'line1\nline2-edited\nline3\n')
    fs.writeFileSync(path.join(repoDir, 'untracked.log'), 'hello\n')

    // 1. Status
    const statusRes = await getGitStatus(repoDir, root, signal)
    assert.equal(statusRes.ok, true)
    assert.equal(statusRes.value.isGitRepo, true)
    assert.equal(statusRes.value.branch, 'main')
    assert.equal(statusRes.value.oid, cMerge)
    assert.equal(statusRes.value.clean, false)
    assert.deepEqual(statusRes.value.staged.map(f => f.path), ['staged.txt'])
    assert.deepEqual(statusRes.value.unstaged.map(f => f.path), ['app.txt'])
    assert.deepEqual(statusRes.value.untracked, ['untracked.log'])

    // Non-repo inside workspace root degrades gracefully with isGitRepo: false
    const nonRepo = await getGitStatus(plainDir, root, signal)
    assert.equal(nonRepo.ok, true)
    assert.equal(nonRepo.value.isGitRepo, false)

    // 2. Branches & Tags
    const branchesRes = await getGitBranches(repoDir, root, signal)
    assert.equal(branchesRes.ok, true)
    assert.equal(branchesRes.value.current, 'main')
    assert.ok(branchesRes.value.locals.some(b => b.name === 'main' && b.isCurrent))
    assert.ok(branchesRes.value.locals.some(b => b.name === 'feat/graph' && !b.isCurrent))
    assert.ok(branchesRes.value.tags.some(t => t.name === 'v0.1.0'))

    // 3. Topological Commit Graph + Pagination + Search
    const graphRes = await getGitGraph({ path: repoDir, limit: 2, skip: 0 }, root, signal)
    assert.equal(graphRes.ok, true)
    assert.equal(graphRes.value.headOid, cMerge)
    assert.equal(graphRes.value.commits.length, 2)
    assert.equal(graphRes.value.hasMore, true)
    assert.equal(graphRes.value.commits[0].oid, cMerge)
    assert.equal(graphRes.value.commits[0].parents.length, 2, 'merge commit must carry 2 parent OIDs')
    assert.ok(graphRes.value.commits[0].refs.some(r => r.kind === 'local' && r.name === 'main' && r.isHead))
    assert.ok(graphRes.value.commits[0].refs.some(r => r.kind === 'tag' && r.name === 'v0.1.0'))

    const searchRes = await getGitGraph({ path: repoDir, search: 'graph engine' }, root, signal)
    assert.equal(searchRes.ok, true)
    assert.equal(searchRes.value.commits.length, 1)
    assert.equal(searchRes.value.commits[0].oid, cFeat)

    // 4. Commit Detail
    const detailRes = await getGitCommitDetail(repoDir, cFeat, root, signal)
    assert.equal(detailRes.ok, true)
    assert.equal(detailRes.value.commit.oid, cFeat)
    assert.equal(detailRes.value.files.length, 1)
    assert.equal(detailRes.value.files[0].path, 'feature.rs')
    assert.equal(detailRes.value.files[0].status, 'A')
    assert.equal(detailRes.value.files[0].additions, 1)

    // 5. Commit, Staged, and Unstaged Diffs
    const commitDiff = await getGitDiff({ path: repoDir, scope: 'commit', sha: cFeat }, root, signal)
    assert.equal(commitDiff.ok, true)
    assert.equal(commitDiff.value.files.length, 1)
    assert.equal(commitDiff.value.files[0].path, 'feature.rs')
    assert.ok(commitDiff.value.files[0].hunks[0].lines.some(l => l.includes('pub fn graph()')))

    const unstagedDiff = await getGitDiff({ path: repoDir, scope: 'unstaged', file: 'app.txt' }, root, signal)
    assert.equal(unstagedDiff.ok, true)
    assert.equal(unstagedDiff.value.files.length, 1)
    assert.equal(unstagedDiff.value.files[0].additions, 2)
    assert.equal(unstagedDiff.value.files[0].deletions, 1)

    const stagedDiff = await getGitDiff({ path: repoDir, scope: 'staged' }, root, signal)
    assert.equal(stagedDiff.ok, true)
    assert.equal(stagedDiff.value.files.length, 1)
    assert.equal(stagedDiff.value.files[0].path, 'staged.txt')
    assert.equal(stagedDiff.value.files[0].status, 'A')
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
})

test('git read APIs enforce workspace root sandbox and reject option injection', async () => {
  const outer = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-git-sandbox-'))
  const signal = new AbortController().signal
  try {
    // Put a git repo OUTSIDE workspaceRoot, and create workspaceRoot inside it to verify ancestor-escape defense.
    git(outer, ['init', '-b', 'main'])
    const workspaceRoot = path.join(outer, 'workspaces')
    fs.mkdirSync(workspaceRoot)
    const nestedDir = path.join(workspaceRoot, 'nested')
    fs.mkdirSync(nestedDir)

    const ancestorAttempt = await getGitStatus(nestedDir, workspaceRoot, signal)
    assert.equal(ancestorAttempt.ok, true)
    assert.equal(ancestorAttempt.value.isGitRepo, false, 'must NOT expose parent git repo above workspaceRoot')

    // Explicit path escape outside workspaceRoot
    const escapeAttempt = await getGitStatus('/tmp', workspaceRoot, signal)
    assert.equal(escapeAttempt.ok, false)
    assert.equal(escapeAttempt.status, 400)

    // Validators reject option injection and traversal
    assert.equal(validateGitSha('--all'), null)
    assert.equal(validateGitSha('abc'), null)
    assert.equal(validateGitSha('deadbeef'), 'deadbeef')

    for (const badRef of ['--exec=id', '../main', 'main@{0}', 'foo bar', '/main', 'bad.lock']) {
      assert.equal(validateGitRef(badRef), null, `expected invalid ref rejected: ${badRef}`)
    }
    assert.equal(validateGitRef('feat/git-graph_1.0'), 'feat/git-graph_1.0')

    for (const badFile of ['--output=/tmp/x', '../secret', '/etc/passwd', 'a/../../b', 'a\\b']) {
      assert.equal(validateGitRelFile(badFile), null, `expected invalid rel file rejected: ${badFile}`)
    }
    assert.equal(validateGitRelFile('src/views/git.rs'), 'src/views/git.rs')

    const badGraph = await getGitGraph({ path: nestedDir, limit: 9999 }, workspaceRoot, signal)
    assert.equal(badGraph.ok, false)
    assert.equal(badGraph.status, 400)

    const badScope = await getGitDiff({ path: nestedDir, scope: 'invalid' }, workspaceRoot, signal)
    assert.equal(badScope.ok, false)
    assert.equal(badScope.status, 400)

    // Decoration & patch unit helpers
    const decos = parseDecorations('HEAD -> refs/heads/main, tag: refs/tags/v1.0.0, refs/remotes/origin/main, refs/remotes/origin/HEAD')
    assert.deepEqual(decos, [
      { kind: 'local', name: 'main', isHead: true },
      { kind: 'tag', name: 'v1.0.0', isHead: false },
      { kind: 'remote', name: 'origin/main', isHead: false },
    ])

    const patch = parseUnifiedPatch(
      'diff --git a/old.txt b/new.txt\nrename from old.txt\nrename to new.txt\n@@ -1,1 +1,2 @@\n same\n+added\n',
    )
    assert.equal(patch.length, 1)
    assert.equal(patch[0].status, 'R')
    assert.equal(patch[0].oldPath, 'old.txt')
    assert.equal(patch[0].path, 'new.txt')
    assert.equal(patch[0].additions, 1)
  } finally {
    fs.rmSync(outer, { recursive: true, force: true })
  }
})
