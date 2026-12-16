'use client'

import { useMutation } from '@tanstack/react-query'
import { BookOpen, Check, Folder, FolderOpen, LoaderCircle, Plus, X } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { ChapterNameDialog } from '@/components/workspace/ChapterNameDialog'
import { pageKey, projectKey, refresh, useWorkspace, workspaceKey } from '@/lib/queries'
import { useQueue } from '@/lib/queue'
import { useKoharuStore } from '@/lib/store'
import {
  folderName,
  forgetWorkspace,
  recentWorkspaces,
  rememberWorkspace,
  suggestChapterName,
  workspaceError,
} from '@/lib/workspace'
import { commands } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import { Input } from '@koharu/ui/components/input'
import { ScrollArea } from '@koharu/ui/components/scroll-area'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'

/** The workspaces view of the start screen: the active workspace's chapters, opening a folder as
 * one, and the workspace folders opened recently. */
export function Workspaces() {
  const { t } = useTranslation()
  const setReading = useKoharuStore((state) => state.setReading)
  const queueRunning = useQueue((state) => state.status === 'running')
  const query = useWorkspace()
  const workspace = query.data ?? null
  const [path, setPath] = useState('')
  const [recent, setRecent] = useState<string[]>(() => recentWorkspaces())
  const [creating, setCreating] = useState(false)
  const [browseError, setBrowseError] = useState<string | null>(null)

  const openWorkspace = useMutation({
    mutationFn: (folder: string) => commands.openWorkspace(folder),
    onMutate: () => setReading(false),
    onSuccess: async (info, folder) => {
      setRecent(rememberWorkspace(info.root))
      if (folder !== info.root) setRecent(forgetWorkspace(folder))
      setPath('')
      await refresh(workspaceKey, projectKey, pageKey)
    },
    onError: (_, folder) => {
      setRecent((entries) => (entries.includes(folder) ? forgetWorkspace(folder) : entries))
    },
  })
  const openPath = (folder: string) => {
    setBrowseError(null)
    openWorkspace.mutate(folder)
  }
  const pickFolder = useMutation({
    mutationFn: () => commands.pickWorkspaceFolder(),
    onMutate: () => {
      setBrowseError(null)
      if (openWorkspace.isError) openWorkspace.reset()
    },
    onSuccess: (folder) => {
      if (folder !== null) openPath(folder)
    },
    onError: (error) => setBrowseError(workspaceError(error)),
  })
  const opening = useMutation({
    mutationFn: (name: string) => commands.openWorkspaceChapter(name),
    onMutate: () => setReading(false),
    onSuccess: () => refresh(workspaceKey, projectKey, pageKey),
  })
  const closing = useMutation({
    mutationFn: () => commands.closeWorkspace(),
    onSuccess: () => refresh(workspaceKey, projectKey, pageKey),
  })
  const busy =
    openWorkspace.isPending ||
    pickFolder.isPending ||
    opening.isPending ||
    closing.isPending ||
    queueRunning
  const openError = openWorkspace.isError ? workspaceError(openWorkspace.error) : browseError

  const openFolder = (event: FormEvent) => {
    event.preventDefault()
    const folder = path.trim()
    if (folder && !busy) openPath(folder)
  }

  return (
    <div className='mt-7 grid min-h-[390px] grow basis-0 grid-rows-[auto_minmax(0,1fr)] overflow-hidden rounded-2xl border border-border/80 bg-[var(--surface-panel)] md:grid-cols-[300px_minmax(0,1fr)] md:grid-rows-[minmax(0,1fr)]'>
      <aside className='flex flex-col border-b border-border/80 bg-[var(--surface-titlebar)]/55 p-6 md:border-r md:border-b-0'>
        <span className='grid size-10 place-items-center rounded-xl bg-accent text-accent-foreground'>
          <FolderOpen className='size-[18px]' />
        </span>
        <h2 className='mt-5 text-[15px] font-semibold tracking-[-0.02em]'>{t('workspace.open')}</h2>
        <p className='mt-1 max-w-[30ch] text-[11px] leading-[1.6] text-muted-foreground'>
          {t('workspace.openDescription')}
        </p>

        <form className='mt-6 grid gap-2.5' onSubmit={openFolder}>
          <label htmlFor='workspace-folder' className='text-[10px] font-medium text-foreground'>
            {t('workspace.openFolder')}
          </label>
          <div className='flex items-center gap-2'>
            <Input
              id='workspace-folder'
              value={path}
              onChange={(event) => {
                setPath(event.target.value)
                setBrowseError(null)
                if (openWorkspace.isError) openWorkspace.reset()
              }}
              placeholder={t('workspace.openFolderPlaceholder')}
              aria-label={t('workspace.openFolder')}
              autoComplete='off'
              spellCheck={false}
              disabled={busy}
              className='h-9 min-w-0 flex-1 bg-background text-[11px]'
            />
            <Button
              type='button'
              variant='outline'
              size='sm'
              className='h-9 shrink-0 gap-1.5 px-2.5 text-[11px]'
              disabled={busy}
              aria-busy={pickFolder.isPending}
              onClick={() => pickFolder.mutate()}
            >
              {pickFolder.isPending && (
                <LoaderCircle className='size-3.5 animate-spin' aria-hidden='true' />
              )}
              {t('workspace.browse')}
            </Button>
          </div>
          <Button
            type='submit'
            size='sm'
            className='h-9 justify-center gap-1.5 text-[11px]'
            disabled={!path.trim() || busy}
            aria-busy={openWorkspace.isPending}
          >
            {openWorkspace.isPending ? (
              <LoaderCircle className='size-3.5 animate-spin' aria-hidden='true' />
            ) : (
              <FolderOpen className='size-3.5' />
            )}
            {t('workspace.open')}
          </Button>
          {openError !== null && (
            <p role='alert' className='text-[10px] leading-4 wrap-anywhere text-destructive'>
              {t('workspace.openError')}: {openError}
            </p>
          )}
        </form>

        {recent.length > 0 && (
          <div className='mt-6 min-h-0'>
            <h3 className='text-[10px] font-semibold tracking-[0.08em] text-muted-foreground uppercase'>
              {t('workspace.recent')}
            </h3>
            <ul aria-label={t('workspace.recent')} className='mt-2 grid gap-1'>
              {recent.map((folder) => (
                <li
                  key={folder}
                  className='group flex min-w-0 items-center gap-1 rounded-lg hover:bg-foreground/[0.045]'
                >
                  <button
                    type='button'
                    className='flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset disabled:opacity-50'
                    title={folder}
                    disabled={busy}
                    onClick={() => openPath(folder)}
                  >
                    <Folder className='size-3.5 shrink-0 text-muted-foreground' />
                    <span className='min-w-0'>
                      <span className='block truncate text-[11px] font-medium'>
                        {folderName(folder)}
                      </span>
                      <span className='block truncate text-[9px] text-muted-foreground'>
                        {folder}
                      </span>
                    </span>
                  </button>
                  <Button
                    type='button'
                    size='icon-xs'
                    variant='ghost'
                    className='mr-1 shrink-0 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-foreground focus-visible:opacity-100'
                    aria-label={t('workspace.removeRecent', { path: folder })}
                    onClick={() => setRecent(forgetWorkspace(folder))}
                  >
                    <X className='size-3' />
                  </Button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </aside>

      <section className='flex min-h-[320px] min-w-0 flex-col' aria-labelledby='workspace-title'>
        <header className='flex h-14 shrink-0 items-center gap-2 border-b border-border/70 px-5'>
          {workspace ? (
            <>
              <div className='min-w-0'>
                <h2 id='workspace-title' className='truncate text-[12px] font-semibold'>
                  {workspace.name}
                </h2>
                <p className='truncate text-[9px] text-muted-foreground' title={workspace.root}>
                  {workspace.root}
                </p>
              </div>
              <span className='ml-1 shrink-0 rounded-full bg-muted px-2 py-0.5 text-[9px] text-muted-foreground tabular-nums'>
                {workspace.chapters.length}
              </span>
              {opening.isPending && (
                <LoaderCircle
                  className='size-3.5 shrink-0 animate-spin text-muted-foreground'
                  aria-hidden='true'
                />
              )}
              <div className='ml-auto flex shrink-0 items-center gap-1'>
                <Button
                  type='button'
                  size='sm'
                  variant='outline'
                  className='h-7 gap-1.5 px-2 text-[10px]'
                  disabled={busy}
                  onClick={() => setCreating(true)}
                >
                  <Plus className='size-3' />
                  {t('workspace.new')}
                </Button>
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <Button
                        type='button'
                        variant='ghost'
                        size='icon-sm'
                        className='text-muted-foreground hover:text-foreground'
                        aria-label={t('workspace.close')}
                        disabled={busy}
                        onClick={() => closing.mutate()}
                      />
                    }
                  >
                    <X className='size-3.5' />
                  </TooltipTrigger>
                  <TooltipContent side='bottom'>{t('workspace.close')}</TooltipContent>
                </Tooltip>
              </div>
            </>
          ) : (
            <h2 id='workspace-title' className='text-[12px] font-semibold'>
              {t('workspace.chapters')}
            </h2>
          )}
        </header>

        {query.isPending ? (
          <p
            className='grid flex-1 place-items-center pb-14 text-[11px] text-muted-foreground'
            aria-busy
          >
            {t('common.loading')}
          </p>
        ) : !workspace ? (
          <div className='grid flex-1 place-items-center px-6 pb-14 text-center' role='status'>
            <div>
              <span className='mx-auto grid size-11 place-items-center rounded-xl bg-muted text-muted-foreground'>
                <FolderOpen className='size-[18px]' />
              </span>
              <p className='mt-3 text-[12px] font-medium'>{t('workspace.noWorkspace')}</p>
              <p className='mt-1 max-w-[44ch] text-[10px] leading-4 text-muted-foreground'>
                {t('workspace.noWorkspaceDescription')}
              </p>
            </div>
          </div>
        ) : workspace.chapters.length === 0 ? (
          <div className='grid flex-1 place-items-center px-6 pb-14 text-center' role='status'>
            <div>
              <span className='mx-auto grid size-11 place-items-center rounded-xl bg-muted text-muted-foreground'>
                <BookOpen className='size-[18px]' />
              </span>
              <p className='mt-3 text-[12px] font-medium'>{t('workspace.empty')}</p>
              <p className='mt-1 text-[10px] leading-4 text-muted-foreground'>
                {t('workspace.emptyDescription')}
              </p>
            </div>
          </div>
        ) : (
          <ScrollArea className='min-h-0 flex-1' viewportClassName='px-2 py-2'>
            <ul aria-label={t('workspace.chapters')}>
              {workspace.chapters.map((chapter) => {
                const open = workspace.open === chapter.name
                return (
                  <li
                    key={chapter.name}
                    className='flex min-w-0 items-center rounded-lg hover:bg-foreground/[0.045]'
                  >
                    <button
                      type='button'
                      aria-current={open ? 'true' : undefined}
                      className='flex h-13 min-w-0 flex-1 items-center gap-3 rounded-lg px-3 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset disabled:opacity-50'
                      disabled={busy}
                      onClick={() => opening.mutate(chapter.name)}
                    >
                      <span className='grid size-8 shrink-0 place-items-center rounded-lg bg-accent text-accent-foreground'>
                        {open ? (
                          <Check className='size-4' aria-hidden='true' />
                        ) : (
                          <BookOpen className='size-4' aria-hidden='true' />
                        )}
                      </span>
                      <span className='min-w-0 flex-1'>
                        <span className='block truncate text-[11px] font-medium'>
                          {chapter.name}
                        </span>
                      </span>
                      {chapter.modified !== null && (
                        <span className='shrink-0 text-[9px] text-muted-foreground'>
                          {new Date(chapter.modified * 1000).toLocaleDateString()}
                        </span>
                      )}
                    </button>
                  </li>
                )
              })}
            </ul>
          </ScrollArea>
        )}
      </section>

      {creating && workspace && (
        <ChapterNameDialog
          suggestion={suggestChapterName(workspace.chapters.map((chapter) => chapter.name))}
          onClose={() => setCreating(false)}
          onCreate={async (name) => {
            setReading(false)
            await commands.createWorkspaceChapter(name)
            await refresh(workspaceKey, projectKey, pageKey)
          }}
        />
      )}
    </div>
  )
}
