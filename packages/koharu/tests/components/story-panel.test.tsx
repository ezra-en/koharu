import { QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'

import { StoryPanel } from '@/components/editor/StoryPanel'
import { pagesKey, projectKey, queryClient, type ProjectView } from '@/lib/queries'
import { commands, type Layer, type Page, type PageSummary } from '@koharu/ipc/protocol'

function summary(id: string): PageSummary {
  return { id, size: { width: 100, height: 100 }, background: null, texts: 0, translated: 0 }
}

function project(ids: string[]): ProjectView {
  return {
    name: 'Book',
    page: ids[0] ?? null,
    pages: ids.map(summary),
    history: { steps: [], current: 0 },
    meta: {},
    revisions: {},
  }
}

function block(id: string, source: string): Layer {
  return {
    id,
    kind: 'block',
    name: id,
    visible: true,
    locked: false,
    opacity: 1,
    blend: 'normal',
    attributes: {},
    source: { content: [{ insert: source }] },
  }
}

function page(id: string, layers: Layer[], story: string[]): Page {
  return { id, size: { width: 100, height: 100 }, background: null, layers, story }
}

function show(ids: string[]) {
  queryClient.setQueryData(projectKey, project(ids))
  for (const id of ids) {
    queryClient.setQueryData([...pagesKey, id], {
      page: { id, size: { width: 100, height: 100 }, background: null, layers: [] },
      story: [],
    })
  }
}

function Panel({ ids }: { ids: string[] }) {
  show(ids)
  return <StoryPanel />
}

function story(blocks: Layer[], order: string[]) {
  queryClient.setQueryData(projectKey, project(['p1']))
  queryClient.setQueryData([...pagesKey, 'p1'], { page: page('p1', blocks, order), story: order })
  return render(
    <QueryClientProvider client={queryClient}>
      <StoryPanel />
    </QueryClientProvider>,
  )
}

describe('StoryPanel', () => {
  it('stays up when a focused page is removed', () => {
    const view = render(
      <QueryClientProvider client={queryClient}>
        <Panel ids={['p1', 'p2', 'p3']} />
      </QueryClientProvider>,
    )

    fireEvent.focus(screen.getByRole('button', { name: 'Page 3' }))
    view.rerender(
      <QueryClientProvider client={queryClient}>
        <Panel ids={['p1', 'p2']} />
      </QueryClientProvider>,
    )

    expect(screen.getByRole('button', { name: 'Page 1' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Page 2' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Page 3' })).not.toBeInTheDocument()
  })

  it('copies the page source lines in Story order', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    story([block('b1', '一'), block('b2', '二')], ['b2', 'b1'])

    fireEvent.click(await screen.findByRole('button', { name: 'Copy source' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('二\n一'))
  })

  it('reorders Story with the move buttons', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue({} as never)
    story([block('b1', '一'), block('b2', '二')], ['b1', 'b2'])

    const down = await screen.findAllByRole('button', { name: 'Move down' })
    fireEvent.click(down[0]!)
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'reorder_story',
        ops: [{ op: 'set_story_order', page: 'p1', order: ['b2', 'b1'] }],
      }),
    )
  })

  it('reorders Story by dragging a text onto another', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue({} as never)
    const { container } = story([block('b1', '一'), block('b2', '二')], ['b1', 'b2'])

    await screen.findAllByRole('button', { name: 'Move down' })
    const handles = container.querySelectorAll('[data-drag-handle]')
    const rows = container.querySelectorAll('[data-story-text]')
    expect(handles).toHaveLength(2)
    expect(rows).toHaveLength(2)

    const dataTransfer = {
      effectAllowed: 'none',
      dropEffect: 'none',
      setData: vi.fn(),
      getData: vi.fn(),
    }
    fireEvent.dragStart(handles[1]!, { dataTransfer })
    fireEvent.dragOver(rows[0]!, { dataTransfer, clientY: 0 })
    fireEvent.drop(rows[0]!, { dataTransfer, clientY: 0 })

    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'reorder_story',
        ops: [{ op: 'set_story_order', page: 'p1', order: ['b2', 'b1'] }],
      }),
    )
  })

  it('shows romaji under Japanese source and hides it with the toggle', async () => {
    const romaji = vi.spyOn(commands, 'romaji').mockResolvedValue('ichi')
    story([block('b1', '一')], ['b1'])

    expect(await screen.findByText('ichi')).toBeInTheDocument()
    expect(romaji).toHaveBeenCalledWith('一')

    fireEvent.click(screen.getByRole('button', { name: 'Romaji' }))
    await waitFor(() => expect(screen.queryByText('ichi')).not.toBeInTheDocument())
  })
})
