'use client'

import { useMutation } from '@tanstack/react-query'
import { defaultRangeExtractor, observeElementRect, useVirtualizer } from '@tanstack/react-virtual'
import {
  ArrowDown,
  ArrowUp,
  Check,
  Copy,
  GripVertical,
  Languages,
  MoreHorizontal,
} from 'lucide-react'
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'

import { CommitTextarea } from '@/components/controls/CommitTextarea'
import {
  findLayer,
  isBlockLayer,
  isLockedLayer,
  isTextLayer,
  plainText,
  type BlockLayer,
  type TextLayer,
} from '@/lib/document'
import { send, usePageStory, usePreferences, useProject, useRomaji } from '@/lib/queries'
import { deleteLayers, setSourceText, setStoryOrder, setText } from '@/lib/scene'
import { useKoharuStore } from '@/lib/store'
import { commands, type LayerId, type PageId } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@koharu/ui/components/dropdown-menu'
import { ScrollArea } from '@koharu/ui/components/scroll-area'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'
import { cn } from '@koharu/ui/lib/utils'

/** Every page's texts in page order, each page's in the scene's reading order, as Clip Studio
 * Paint EX's Story Editor shows a work's text: a block's source and translation, and a text
 * layer's text, the hidden ones left out, each numbered as the canvas numbers it while Story shows.
 * A page's texts load as the list reaches them. Editing a field edits its layer; focusing it
 * selects the layer, showing its page first when the canvas shows another, as the page rail does.
 * Scrolling only browses: the list scrolls to the page the canvas shows when that changes, unless
 * the change came from the list itself, and to a text the canvas or Layers selects. */
export function StoryPanel() {
  const { t } = useTranslation()
  const project = useProject().data
  const pages = project?.pages ?? []
  const shown = project?.page ?? null
  const list = useRef<HTMLDivElement>(null)
  // The page holding the focused field, kept mounted while it scrolls away, so an edit in
  // progress, or a composition, isn't lost with its field.
  const [focused, setFocused] = useState<PageId | null>(null)
  const focusedIndex = pages.findIndex((page) => page.id === focused)
  const virtualizer = useVirtualizer({
    count: pages.length,
    getScrollElement: () => list.current,
    getItemKey: (index) => pages[index]?.id ?? index,
    estimateSize: () => 160,
    overscan: 2,
    rangeExtractor: (range) => {
      const indexes = defaultRangeExtractor(range)
      return focusedIndex < 0 || indexes.includes(focusedIndex)
        ? indexes
        : [...indexes, focusedIndex].sort((a, b) => a - b)
    },
    initialRect: { width: 280, height: 600 },
    observeElementRect: (instance, callback) =>
      observeElementRect(instance, (rect) =>
        callback({ width: rect.width || 280, height: rect.height || 600 }),
      ),
  })

  const shownIndex = pages.findIndex((page) => page.id === shown)
  useEffect(() => {
    if (shownIndex < 0 || list.current?.contains(document.activeElement)) return
    virtualizer.scrollToIndex(shownIndex, { align: 'start' })
  }, [shownIndex, virtualizer])

  // The selected text moves as its page and those before it load and are measured, each a render
  // of this list, so it's kept in view until the user scrolls.
  const selected = useKoharuStore((state) => state.selectedLayers)
  const storyRomaji = useKoharuStore((state) => state.storyRomaji)
  const setStoryRomaji = useKoharuStore((state) => state.setStoryRomaji)
  const following = useRef(true)
  useLayoutEffect(() => {
    following.current = true
  }, [selected])
  useLayoutEffect(() => {
    if (!following.current) return
    const text = list.current?.querySelector('[data-selected=true]')
    if (text && !text.contains(document.activeElement)) text.scrollIntoView({ block: 'nearest' })
  })

  if (pages.length === 0) {
    return (
      <p className='px-4 py-8 text-center text-[10px] leading-4 text-muted-foreground'>
        {t('inspector.selectPage')}
      </p>
    )
  }
  return (
    <>
      <div className='flex h-7 shrink-0 items-center justify-end border-b border-border/60 px-2'>
        <Button
          type='button'
          variant='ghost'
          size='xs'
          aria-pressed={storyRomaji}
          className={cn(
            'h-5 px-1.5 text-[10px] font-normal text-muted-foreground hover:bg-primary/10 hover:text-foreground',
            storyRomaji && 'text-primary',
          )}
          onClick={() => setStoryRomaji(!storyRomaji)}
        >
          {t('story.romaji')}
        </Button>
      </div>
      <ScrollArea
        className='min-h-0 flex-1'
        viewportClassName='p-1'
        viewportRef={list}
        onWheel={() => {
          following.current = false
        }}
        onPointerDown={() => {
          following.current = false
        }}
      >
        <div className='relative w-full' style={{ height: virtualizer.getTotalSize() }}>
          {virtualizer.getVirtualItems().map((item) => {
            const page = pages[item.index]
            if (!page) return null
            return (
              <div
                key={item.key}
                className='absolute top-0 left-0 w-full'
                style={{ transform: `translateY(${item.start}px)` }}
                onFocus={() => setFocused(page.id)}
                onBlur={(event) => {
                  if (!event.currentTarget.contains(event.relatedTarget)) setFocused(null)
                }}
              >
                <StoryPage
                  page={page.id}
                  number={item.index + 1}
                  shown={page.id === shown}
                  measure={virtualizer.measureElement}
                />
              </div>
            )
          })}
        </div>
      </ScrollArea>
    </>
  )
}

/** Shows a page on the canvas as clicking it in the page rail does: it alone selected among the
 * pages, and no layer. */
function useShowPage() {
  return useMutation({
    mutationFn: (page: PageId) => {
      const { selectPages, selectLayers } = useKoharuStore.getState()
      selectPages([page])
      selectLayers([])
      return commands.show(page, null)
    },
  })
}

/** A page's heading, which shows the page, and its texts, read when the list first reaches it. */
function StoryPage({
  page,
  number,
  shown,
  measure,
}: {
  page: PageId
  number: number
  shown: boolean
  measure: (node: Element | null) => void
}) {
  const { t } = useTranslation()
  const data = usePageStory(page).data
  const show = useShowPage()
  const [copied, setCopied] = useState(false)
  // Drag-and-drop reorder within this page's Story, driven by pointer events so it works in
  // the desktop's CEF view where native HTML drags don't start. `dragging` is the text being
  // dragged; `drop` is the row and edge the pointer is over, which draws the insertion line.
  const rowsRef = useRef<HTMLDivElement>(null)
  const drag = useRef<{ from: number; cleanup: () => void } | null>(null)
  const dropRef = useRef<{ index: number; after: boolean } | null>(null)
  const [dragging, setDragging] = useState<number | null>(null)
  const [drop, setDropState] = useState<{ index: number; after: boolean } | null>(null)
  const setDrop = (next: { index: number; after: boolean } | null) => {
    const current = dropRef.current
    if (
      current === next ||
      (current && next && current.index === next.index && current.after === next.after)
    ) {
      return
    }
    dropRef.current = next
    setDropState(next)
  }
  // The scene's order, each text found in the page as it shows; one the page doesn't have yet,
  // between the two reads of a change, waits for the next.
  const texts = useMemo(
    () =>
      data
        ? data.story.flatMap((id) => {
            const placed = findLayer(data.page.layers, id)
            return placed && (isBlockLayer(placed.layer) || isTextLayer(placed.layer))
              ? [{ layer: placed.layer, locked: isLockedLayer(placed) }]
              : []
          })
        : [],
    [data],
  )

  const copySource = () => {
    const lines = texts
      .map(({ layer }) => (isBlockLayer(layer) ? plainText(layer.source) : plainText(layer)).trim())
      .filter((line) => line.length > 0)
    if (lines.length === 0) return
    void navigator.clipboard
      ?.writeText(lines.join('\n'))
      .then(() => {
        setCopied(true)
        window.setTimeout(() => setCopied(false), 1400)
      })
      .catch(() => undefined)
  }
  const reorder = (from: number, to: number) => {
    if (to < 0 || to >= texts.length || to === from) return
    const order = texts.map(({ layer }) => layer.id)
    const [moved] = order.splice(from, 1)
    if (moved === undefined) return
    order.splice(to, 0, moved)
    send(setStoryOrder, page, order)
  }
  // Where dropping `from` just before or after `over` lands once `from` is lifted out.
  const dropAt = (from: number, over: number, after: boolean) => {
    const insert = over + (after ? 1 : 0)
    return from < insert ? insert - 1 : insert
  }
  // The row the pointer at `y` would drop at: the one under it, or the nearer one in a gap,
  // with whether `y` is below its midpoint. None outside this page's rows.
  const dropTarget = (y: number) => {
    const root = rowsRef.current
    if (!root) return null
    const bounds = root.getBoundingClientRect()
    if (y < bounds.top || y > bounds.bottom) return null
    const rows = Array.from(root.querySelectorAll<HTMLElement>('[data-story-text]'))
    let target: { index: number; after: boolean; distance: number } | null = null
    for (let index = 0; index < rows.length; index++) {
      const rect = rows[index]!.getBoundingClientRect()
      const distance = y < rect.top ? rect.top - y : y > rect.bottom ? y - rect.bottom : 0
      if (!target || distance < target.distance) {
        target = { index, after: y > rect.top + rect.height / 2, distance }
      }
    }
    return target ? { index: target.index, after: target.after } : null
  }
  const finishDrag = (commit: boolean) => {
    const active = drag.current
    if (!active) return
    active.cleanup()
    drag.current = null
    const target = dropRef.current
    if (commit && target && target.index !== active.from) {
      reorder(active.from, dropAt(active.from, target.index, target.after))
    }
    setDrop(null)
    setDragging(null)
  }
  const startDrag = (index: number, event: ReactPointerEvent<HTMLElement>) => {
    if (event.button !== 0 || drag.current) return
    event.preventDefault()
    try {
      event.currentTarget.setPointerCapture(event.pointerId)
    } catch {
      // The window listeners still follow the pointer when capture isn't available.
    }
    // The window hears the pointer wherever it goes, even past this row or the window's edge.
    const move = (moveEvent: PointerEvent) => {
      const active = drag.current
      if (!active) return
      const target = dropTarget(moveEvent.clientY)
      setDrop(target && target.index !== active.from ? target : null)
    }
    const up = () => finishDrag(true)
    const cancel = () => finishDrag(false)
    const cleanup = () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
      window.removeEventListener('pointercancel', cancel)
      window.removeEventListener('blur', cancel)
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
    window.addEventListener('pointercancel', cancel)
    window.addEventListener('blur', cancel)
    drag.current = { from: index, cleanup }
    setDrop(null)
    setDragging(index)
  }

  // Measured once its texts are in, so their height is the page's first measurement, which the
  // list makes up for above the fold whichever way it scrolls; a page measured again as it grows
  // isn't while scrolling up, and would push the list down.
  return (
    <section ref={data ? measure : undefined} data-index={number - 1} className='grid gap-1 pb-3'>
      <div className='flex items-center gap-0.5 pt-1'>
        <h3 data-shown={shown}>
          <Button
            type='button'
            variant='ghost'
            size='xs'
            className='h-5 px-1 text-[10px] font-semibold text-muted-foreground hover:bg-primary/10 hover:text-foreground in-data-[shown=true]:text-primary'
            onClick={() => {
              if (!shown) show.mutate(page)
            }}
          >
            {t('navigator.pageNumber', { number })}
          </Button>
        </h3>
        {texts.length > 0 && (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type='button'
                  variant='ghost'
                  size='icon-xs'
                  aria-label={t('story.copySource')}
                  className='size-5 text-muted-foreground hover:bg-primary/10 hover:text-foreground'
                  onClick={copySource}
                />
              }
            >
              {copied ? <Check className='size-3 text-primary' /> : <Copy className='size-3' />}
            </TooltipTrigger>
            <TooltipContent side='left'>
              {copied ? t('story.copied') : t('story.copySource')}
            </TooltipContent>
          </Tooltip>
        )}
      </div>
      <div ref={rowsRef} className='grid gap-1'>
        {texts.map(({ layer, locked }, index) => (
          <StoryText
            key={layer.id}
            page={page}
            shown={shown}
            number={index + 1}
            layer={layer}
            locked={locked}
            canMoveUp={index > 0}
            canMoveDown={index < texts.length - 1}
            onMoveUp={() => reorder(index, index - 1)}
            onMoveDown={() => reorder(index, index + 1)}
            dragging={dragging === index}
            drop={
              dragging !== null && dragging !== index && drop?.index === index
                ? drop.after
                  ? 'after'
                  : 'before'
                : null
            }
            onDragStart={(event) => startDrag(index, event)}
          />
        ))}
        {data && texts.length === 0 && (
          <p className='px-1 text-[10px] leading-4 text-muted-foreground'>{t('story.noText')}</p>
        )}
      </div>
    </section>
  )
}

/** A text's place in reading order, as a badge: filled for dialogue, outlined for a sound
 * effect, as the canvas draws it while Story shows. */
function ReadingNumber({ number, sfx }: { number: number; sfx: boolean }) {
  return (
    <span
      className={cn(
        'inline-grid h-4 min-w-4 place-items-center rounded-full border border-primary px-1 text-[9px] leading-none font-semibold tabular-nums',
        sfx ? 'bg-background text-primary' : 'bg-primary text-primary-foreground',
      )}
    >
      {number}
    </span>
  )
}

/** A text's number and fields, highlighted while its layer, or one of a block's parts, is
 * selected. Under its number, while the pointer is on it or it's selected, a block shows a button
 * that translates it alone, and every text a menu that deletes it, and reads or cleans up a block
 * alone. */
function StoryText({
  page,
  shown,
  number,
  layer,
  locked,
  canMoveUp,
  canMoveDown,
  onMoveUp,
  onMoveDown,
  dragging,
  drop,
  onDragStart,
}: {
  page: PageId
  /** Its page is the one the canvas shows. */
  shown: boolean
  number: number
  layer: BlockLayer | TextLayer
  locked: boolean
  canMoveUp: boolean
  canMoveDown: boolean
  onMoveUp: () => void
  onMoveDown: () => void
  /** Whether this row is the one being dragged. */
  dragging: boolean
  /** Which edge of this row a drag over it would insert at, drawn as a line. */
  drop: 'before' | 'after' | null
  onDragStart: (event: ReactPointerEvent<HTMLElement>) => void
}) {
  const { t } = useTranslation()
  const ids = isBlockLayer(layer)
    ? [layer.id, layer.cleanup?.id, layer.mask?.id].filter((id): id is LayerId => id !== undefined)
    : [layer.id]
  const selected = useKoharuStore((state) =>
    state.selectedLayers.some((selected) => ids.includes(selected)),
  )
  const setStoryHover = useKoharuStore((state) => state.setStoryHover)
  const show = useShowPage()

  const focus = () => {
    const { selectedLayers, selectLayers } = useKoharuStore.getState()
    if (shown) {
      if (!selectedLayers.includes(layer.id)) selectLayers([layer.id])
      return
    }
    // Then the text, once the canvas shows its page.
    show.mutate(page, { onSuccess: () => selectLayers([layer.id]) })
  }

  // As Layers deletes a layer: Undo brings it back, so nothing asks first.
  const removal = useMutation({
    mutationFn: () => deleteLayers([layer.id]),
    onSuccess: () => {
      const { selectedLayers, selectLayers } = useKoharuStore.getState()
      selectLayers(selectedLayers.filter((selected) => !ids.includes(selected)))
    },
  })

  const name = plainText(isBlockLayer(layer) ? (layer.translation ?? layer.source) : layer)
  // That a block is a sound effect, and its style when it isn't antique's, the common case, so a
  // wrong guess stands out; a custom style shows its name instead of the kernel it replaces.
  // Custom styles are shared through Preferences; a project's own old copy isn't consulted here.
  const customStyles = usePreferences().data?.renderer.custom_styles
  const customStyle = isBlockLayer(layer)
    ? customStyles?.find((style) => style.id === layer.translation?.style?.custom_style)
    : undefined
  const kernel = isBlockLayer(layer) ? layer.translation?.style?.kernel : undefined
  const kind =
    [
      isBlockLayer(layer) && layer.role === 'sfx' ? t('story.sfx') : null,
      customStyle
        ? customStyle.name || t('styles.unnamed')
        : kernel && kernel !== 'antique'
          ? t(`styles.kernels.${kernel}`)
          : null,
    ]
      .filter(Boolean)
      .join(' · ') || null
  const field =
    'min-h-8 w-full max-w-full min-w-0 resize-none overflow-hidden rounded-md bg-background px-1.5 py-1 text-[12px] leading-4 md:text-[12px]'
  return (
    <div
      data-selected={selected}
      data-story-text=''
      className={cn(
        'group relative grid grid-cols-[auto_minmax(0,1fr)] gap-1 rounded-md p-1 data-[selected=true]:bg-accent',
        dragging && 'opacity-40',
      )}
      onFocus={focus}
      // The canvas outlines only the texts of the page it shows.
      onPointerEnter={() => shown && setStoryHover(layer.id)}
      onPointerLeave={() => setStoryHover(null)}
    >
      {drop && (
        <div
          aria-hidden='true'
          data-drop-edge={drop}
          className={cn(
            'pointer-events-none absolute inset-x-1 z-10 h-0.5 rounded-full bg-primary',
            drop === 'before' ? '-top-px' : '-bottom-px',
          )}
        />
      )}
      <div className='flex flex-col items-center gap-1'>
        <span
          data-drag-handle=''
          aria-hidden='true'
          title={t('story.dragToReorder')}
          onPointerDown={(event) => onDragStart(event)}
          className='flex h-4 w-5 cursor-grab touch-none items-center justify-center rounded-md text-muted-foreground/70 select-none hover:bg-primary/10 hover:text-foreground active:cursor-grabbing'
        >
          <GripVertical className='size-3' />
        </span>
        <ReadingNumber number={number} sfx={isBlockLayer(layer) && layer.role === 'sfx'} />
        {isBlockLayer(layer) && (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type='button'
                  variant='outline'
                  size='icon-xs'
                  aria-label={t('story.translate', { name: plainText(layer.source) })}
                  disabled={locked}
                  className='size-5 rounded-md border-primary/20 bg-primary/15 text-accent-foreground opacity-0 group-hover:opacity-100 group-data-[selected=true]:opacity-100 hover:bg-primary/25 hover:text-accent-foreground focus-visible:opacity-100 dark:border-primary/30 dark:bg-primary/25 dark:hover:bg-primary/35'
                  onClick={() => send(commands.runPipeline, { blocks: [layer.id] }, ['translate'])}
                />
              }
            >
              <Languages className='size-3' />
            </TooltipTrigger>
            <TooltipContent side='left'>
              {t('story.translate', { name: plainText(layer.source) })}
            </TooltipContent>
          </Tooltip>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type='button'
                variant='outline'
                size='icon-xs'
                aria-label={t('navigator.actionsFor', { page: name })}
                className='size-5 rounded-md text-muted-foreground opacity-0 group-hover:opacity-100 group-data-[selected=true]:opacity-100 focus-visible:opacity-100 aria-expanded:opacity-100'
              />
            }
          >
            <MoreHorizontal className='size-3' />
          </DropdownMenuTrigger>
          <DropdownMenuContent align='start' className='w-auto min-w-20'>
            {isBlockLayer(layer) &&
              (['recognize', 'inpaint'] as const).map((stage) => (
                <DropdownMenuItem
                  key={stage}
                  disabled={locked}
                  onClick={() => send(commands.runPipeline, { blocks: [layer.id] }, [stage])}
                >
                  {t(`phase.${stage}`)}
                </DropdownMenuItem>
              ))}
            <DropdownMenuItem
              variant='destructive'
              disabled={locked}
              onClick={() => removal.mutate()}
            >
              {t('navigator.delete')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type='button'
                variant='ghost'
                size='icon-xs'
                aria-label={t('story.moveUp')}
                disabled={!canMoveUp}
                className='size-5 text-muted-foreground opacity-0 group-hover:opacity-100 group-data-[selected=true]:opacity-100 hover:bg-primary/10 hover:text-foreground focus-visible:opacity-100 disabled:pointer-events-none disabled:opacity-0'
                onClick={onMoveUp}
              />
            }
          >
            <ArrowUp className='size-3' />
          </TooltipTrigger>
          <TooltipContent side='left'>{t('story.moveUp')}</TooltipContent>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type='button'
                variant='ghost'
                size='icon-xs'
                aria-label={t('story.moveDown')}
                disabled={!canMoveDown}
                className='size-5 text-muted-foreground opacity-0 group-hover:opacity-100 group-data-[selected=true]:opacity-100 hover:bg-primary/10 hover:text-foreground focus-visible:opacity-100 disabled:pointer-events-none disabled:opacity-0'
                onClick={onMoveDown}
              />
            }
          >
            <ArrowDown className='size-3' />
          </TooltipTrigger>
          <TooltipContent side='left'>{t('story.moveDown')}</TooltipContent>
        </Tooltip>
      </div>
      <div className='grid min-w-0 gap-1'>
        {isBlockLayer(layer) ? (
          <>
            {kind && (
              <span className='px-0.5 text-[8px] font-medium tracking-[0.06em] text-muted-foreground uppercase'>
                {kind}
              </span>
            )}
            <CommitTextarea
              aria-label={t('layers.sourceLabel', { name })}
              placeholder={t('inspector.source')}
              wrap='soft'
              disabled={locked}
              className={`${field} text-muted-foreground`}
              value={plainText(layer.source)}
              onCommit={(text) => send(setSourceText, layer.id, text)}
            />
            <RomajiLine text={plainText(layer.source)} />
            <CommitTextarea
              aria-label={t('layers.translationLabel', { name })}
              placeholder={t('inspector.translation')}
              wrap='soft'
              disabled={locked}
              className={`${field} border-primary/25`}
              value={plainText(layer.translation)}
              onCommit={(text) => send(setText, layer.id, text)}
            />
          </>
        ) : (
          <CommitTextarea
            aria-label={t('layers.textLabel', { name })}
            placeholder={t('inspector.text')}
            wrap='soft'
            disabled={locked}
            className={field}
            value={plainText(layer)}
            onCommit={(text) => send(setText, layer.id, text)}
          />
        )}
      </div>
    </div>
  )
}

/** Approximate Hepburn romaji under a source line, shown while the Romaji toggle is on. */
function RomajiLine({ text }: { text: string }) {
  const { t } = useTranslation()
  const enabled = useKoharuStore((state) => state.storyRomaji)
  const romaji = useRomaji(text, enabled)
  if (!enabled || !romaji.data) return null
  return (
    <p
      aria-label={t('story.romaji')}
      className='px-1.5 text-[10px] leading-4 wrap-anywhere text-muted-foreground italic'
    >
      {romaji.data}
    </p>
  )
}
