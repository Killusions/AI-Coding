import { execFile } from 'node:child_process'
import { lstat, realpath } from 'node:fs/promises'
import { basename, isAbsolute, join } from 'node:path'
import { promisify } from 'node:util'
import { createProjectIdFromPath } from './package/build/server/lib/projects/project-id.js'

const run = promisify(execFile)

const list = async (directory, signal) => {
  const { stdout } = await run('/usr/bin/git', [
    '--no-optional-locks', '-C', directory, 'worktree', 'list', '--porcelain', '-z',
  ], { signal, timeout: 5000, env: { PATH: '/usr/bin:/bin', GIT_TERMINAL_PROMPT: '0' } })
  return stdout.split('\0\0').flatMap(record => {
    const fields = record.split('\0')
    const value = prefix => fields.find(field => field.startsWith(prefix))?.slice(prefix.length) || ''
    const path = value('worktree ')
    if (!path || fields.includes('bare')) {
      return []
    }
    return [{
      path, name: basename(path), head: value('HEAD '),
      branch: value('branch refs/heads/'), prunable: fields.some(field => field.startsWith('prunable')),
    }]
  })
}

// Only registered OpenCode directories may trigger Git reads. Never pass a phone-supplied path to Git.
export const projectIndex = async (records, signal) => {
  const projects = new Map()
  const aliases = new Map()
  const repositories = new Set()
  const directories = new Map()
  for (const { canonical, name, id } of records) {
    signal.throwIfAborted()
    if (!canonical || !isAbsolute(canonical) || canonical === '/' || id === 'global') {
      continue
    }
    const directory = await realpath(canonical).catch(() => undefined)
    if (!directory) {
      continue
    }
    const git = await lstat(join(directory, '.git')).catch(() => undefined)
    const entries = git?.isFile() ? await list(directory, signal).catch(() => []) : []
    const path = entries[0]?.path || directory
    directories.set(canonical, directory)
    directories.set(directory, directory)
    directories.set(path, path)
    if (git) { repositories.add(path) }
    aliases.set(canonical, path)
    aliases.set(directory, path)
    if (!projects.has(path) || path === directory) {
      projects.set(path, {
        id: createProjectIdFromPath(path), path, label: path === directory && name || basename(path),
      })
    }
  }
  return {
    projects: [...projects.values()],
    stat: path => directories.has(path)
      ? { path, isDirectory: true, realPath: directories.get(path) }
      : { path, isDirectory: false, reason: 'unknown' },
    repository: directory => {
      const root = aliases.get(directory) || directory
      return repositories.has(root) ? { directory, root, isGitRepository: true } : { directory, isGitRepository: false }
    },
    worktrees: async directory => {
      const root = aliases.get(directory) || directory
      if (!projects.has(root)) {
        return []
      }
      return list(root, signal).catch(() => [])
    },
  }
}
