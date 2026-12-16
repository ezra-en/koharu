import { beforeEach, describe, expect, it } from 'vitest'

import {
  folderName,
  forgetWorkspace,
  recentWorkspaces,
  rememberWorkspace,
  suggestChapterName,
} from '@/lib/workspace'

describe('workspace helpers', () => {
  beforeEach(() => window.localStorage.clear())

  it('keeps recent workspace folders newest first, unique, and capped', () => {
    for (let index = 0; index < 10; index++) rememberWorkspace(`C:/series/${index}`)
    expect(recentWorkspaces()).toEqual(
      Array.from({ length: 8 }, (_, index) => `C:/series/${9 - index}`),
    )
    expect(rememberWorkspace('C:/series/5')[0]).toBe('C:/series/5')
    expect(recentWorkspaces().filter((path) => path === 'C:/series/5')).toHaveLength(1)
    expect(forgetWorkspace('C:/series/5')).not.toContain('C:/series/5')
    expect(recentWorkspaces()).not.toContain('C:/series/5')
  })

  it('suggests the next chapter name from the highest leading number', () => {
    expect(suggestChapterName([])).toBe('01')
    expect(suggestChapterName(['01 Start', '02 Next', '10 Later'])).toBe('11')
    expect(suggestChapterName(['1 Start', '09 Next'])).toBe('10')
    expect(suggestChapterName(['009 Start'])).toBe('010')
    expect(suggestChapterName(['Cover'])).toBe('01')
  })

  it('names a folder by its last path segment', () => {
    expect(folderName('C:\\Series\\Artist\\')).toBe('Artist')
    expect(folderName('/home/user/series')).toBe('series')
  })
})
