const recentKey = 'koharu.workspaces.recent'
const recentLimit = 8

/** The workspace folders opened last, newest first, kept in the webview's storage. */
export function recentWorkspaces(): string[] {
  if (typeof window === 'undefined') return []
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(recentKey) ?? '[]')
    return Array.isArray(parsed)
      ? parsed.filter((path): path is string => typeof path === 'string').slice(0, recentLimit)
      : []
  } catch {
    return []
  }
}

function storeRecent(paths: string[]): string[] {
  try {
    window.localStorage.setItem(recentKey, JSON.stringify(paths))
  } catch {
    // A window without storage keeps them for now only.
  }
  return paths
}

/** Puts `path` first among the recent workspaces, dropping the oldest past the limit. */
export function rememberWorkspace(path: string): string[] {
  return storeRecent(
    [path, ...recentWorkspaces().filter((kept) => kept !== path)].slice(0, recentLimit),
  )
}

/** Drops `path` from the recent workspaces, as one that no longer opens. */
export function forgetWorkspace(path: string): string[] {
  return storeRecent(recentWorkspaces().filter((kept) => kept !== path))
}

/** A folder's name, as the last segment of its path. */
export function folderName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '')
  return trimmed.split(/[\\/]/).pop() || path
}

/** The next chapter's suggested name: after the highest leading number, padded as it was, or `01`. */
export function suggestChapterName(names: string[]): string {
  let highest = 0
  let width = 2
  for (const name of names) {
    const match = /^(\d+)/.exec(name)
    if (!match) continue
    const value = Number(match[1])
    if (Number.isFinite(value) && value > highest) {
      highest = value
      width = Math.max(width, match[1].length)
    }
  }
  return String(highest + 1).padStart(width, '0')
}

/** A failed command's message, as the desktop rejects with it. */
export function workspaceError(error: unknown): string {
  return error instanceof Error ? error.message : typeof error === 'string' ? error : String(error)
}
