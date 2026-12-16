import { describe, expect, it, vi } from 'vitest'

import { flipLayers, flipPage } from '@/lib/scene'
import { commands, type Change, type Layer } from '@koharu/ipc/protocol'

const changed = {
  revision: '2',
  created: [],
  layers: [],
  pages: { added: [], removed: [], changed: [], reordered: false },
  history: { current: 1, steps: [] },
} satisfies Change

function layer(
  id: string,
  kind: Layer['kind'],
  children: Layer[] = [],
  extra: Record<string, unknown> = {},
): Layer {
  return {
    id,
    kind,
    visible: true,
    locked: false,
    opacity: 1,
    children,
    ...extra,
  } as unknown as Layer
}

const block = layer('block', 'block', [], {
  cleanup: layer('cleanup', 'raster'),
  mask: layer('mask', 'mask'),
})
const panel = layer('panel', 'panel', [block, layer('inner', 'raster')])
const group = layer('group', 'group', [layer('nested', 'raster')])
const top = layer('top', 'raster')
const page = [top, group, panel]

describe('flipLayers', () => {
  it('flips outermost selected layers once, leaving out those inside them', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(changed)
    await flipLayers(page, ['panel', 'block', 'cleanup', 'mask', 'group', 'nested'], 'horizontal')
    expect(edit).toHaveBeenCalledWith({
      label: 'flip_horizontal',
      ops: [
        { op: 'flip_layer', layer: 'group', axis: 'horizontal' },
        { op: 'flip_layer', layer: 'panel', axis: 'horizontal' },
      ],
    })
  })

  it('flips a selected block part on its own unless its block or container carries it', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(changed)
    await flipLayers(page, ['cleanup', 'mask'], 'vertical')
    expect(edit).toHaveBeenLastCalledWith({
      label: 'flip_vertical',
      ops: [
        { op: 'flip_layer', layer: 'cleanup', axis: 'vertical' },
        { op: 'flip_layer', layer: 'mask', axis: 'vertical' },
      ],
    })
    await flipLayers(page, ['block', 'cleanup'], 'horizontal')
    expect(edit).toHaveBeenLastCalledWith({
      label: 'flip_horizontal',
      ops: [{ op: 'flip_layer', layer: 'block', axis: 'horizontal' }],
    })
  })
})

describe('flipPage', () => {
  it('flips every top-level layer in one step', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(changed)
    await flipPage(page, 'vertical')
    expect(edit).toHaveBeenCalledWith({
      label: 'flip_page',
      ops: [
        { op: 'flip_layer', layer: 'top', axis: 'vertical' },
        { op: 'flip_layer', layer: 'group', axis: 'vertical' },
        { op: 'flip_layer', layer: 'panel', axis: 'vertical' },
      ],
    })
  })
})
