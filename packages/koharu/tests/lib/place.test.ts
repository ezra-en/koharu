import { describe, expect, it } from 'vitest'

import { isPlaceableImage } from '@/lib/place'

describe('isPlaceableImage', () => {
  it('accepts the desktop image extensions in any case, not folders or other files', () => {
    for (const path of [
      'C:\\art\\page.PNG',
      '/art/pic.jpeg',
      'a.apng',
      'x.JFIF',
      'b.webp',
      'c.avif',
      'd.jxl',
    ]) {
      expect(isPlaceableImage(path), path).toBe(true)
    }
    for (const path of [
      '/art',
      '/art/chapter.cbz',
      '/art/book.pdf',
      '/art/archive.zip',
      '/art/.png',
      '/art/noext',
    ]) {
      expect(isPlaceableImage(path), path).toBe(false)
    }
  })
})
