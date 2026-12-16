const imageExtensions = new Set(['png', 'apng', 'jpg', 'jpeg', 'jfif', 'webp', 'avif', 'jxl'])

/** Whether `path`'s extension is an image the desktop can place as a layer. */
export function isPlaceableImage(path: string): boolean {
  const name = path.split(/[\\/]/).pop() ?? ''
  const dot = name.lastIndexOf('.')
  if (dot <= 0) return false
  return imageExtensions.has(name.slice(dot + 1).toLowerCase())
}
