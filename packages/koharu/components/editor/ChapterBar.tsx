'use client'

import { useMutation } from '@tanstack/react-query'
import {
  BookOpen,
  ChevronLeft,
  ChevronRight,
  LoaderCircle,
  Play,
  Plus,
  Square,
  Trash2,
  X,
} from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Choice } from '@/components/controls/Choice'
import { ChapterNameDialog } from '@/components/workspace/ChapterNameDialog'
import { pageKey, projectKey, refresh, useWorkspace, workspaceKey } from '@/lib/queries'
import { useQueue } from '@/lib/queue'
import { pipelineStages, useKoharuStore } from '@/lib/store'
import { suggestChapterName } from '@/lib/workspace'
import { commands } from '@koharu/ipc/protocol'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from '@koharu/ui/components/alert-dialog'
import { Button } from '@koharu/ui/components/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'

/** The workspace's chapters across the top of the editor: the chapter open, its neighbours, and
 * adding or deleting one. Hidden without a workspace or with a flat project open. */
export function ChapterBar() {
  const { t } = useTranslation()
  const workspace = useWorkspace().data
  const queue = useQueue()
  const processingStages = useKoharuStore((state) => state.processingStages)
  const pipelineRunning = useKoharuStore((state) =>
    Object.values(state.jobs).some((job) => job.state === 'running'),
  )
  const [creating, setCreating] = useState(false)
  const [chapterToDelete, setChapterToDelete] = useState<string | null>(null)
  const [confirmingQueue, setConfirmingQueue] = useState(false)

  const switching = useMutation({
    mutationFn: (name: string) => commands.openWorkspaceChapter(name),
    onSuccess: () => refresh(workspaceKey, projectKey, pageKey),
  })
  const deletion = useMutation({
    mutationFn: (name: string) => commands.deleteWorkspaceChapter(name),
    onSuccess: async () => {
      setChapterToDelete(null)
      await refresh(workspaceKey, projectKey, pageKey)
    },
  })

  if (!workspace || workspace.open === null || workspace.chapters.length === 0) return null

  const chapters = workspace.chapters
  const current = workspace.open
  const index = chapters.findIndex((chapter) => chapter.name === current)
  const previous = index > 0 ? chapters[index - 1] : undefined
  const next = index >= 0 && index < chapters.length - 1 ? chapters[index + 1] : undefined
  const orderedStages = pipelineStages.filter((stage) => processingStages.includes(stage))
  const queueRunning = queue.status === 'running'
  const busy = switching.isPending || deletion.isPending || queueRunning
  const openChapter = (name: string) => {
    if (name !== current && !busy) switching.mutate(name)
  }
  const choices = Object.fromEntries(chapters.map((chapter) => [chapter.name, chapter.name]))
  const queueBlocked = pipelineRunning
    ? t('workspace.queueBusy')
    : orderedStages.length === 0
      ? t('workspace.queueNoStages')
      : null
  const queueSummary =
    queue.status === 'cancelled'
      ? t('workspace.queueCancelled')
      : queue.failures.length > 0
        ? t('workspace.queueFailed', { failed: queue.failures.length, total: queue.names.length })
        : t('workspace.queueDone', {
            done: queue.names.length - queue.failures.length,
            total: queue.names.length,
          })

  return (
    <>
      <header className='flex h-9 shrink-0 items-center gap-1.5 border-b border-border/70 bg-[var(--surface-toolbar)] px-2.5'>
        <div className='flex min-w-0 items-center gap-1.5'>
          <BookOpen className='size-3.5 shrink-0 text-muted-foreground' />
          <span className='truncate text-[11px] font-medium' title={workspace.root}>
            {workspace.name}
          </span>
        </div>
        <span className='mx-1 h-4 w-px shrink-0 bg-border' />
        <div className='flex min-w-0 items-center gap-0.5'>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type='button'
                  variant='ghost'
                  size='icon-xs'
                  className='text-muted-foreground hover:text-foreground'
                  aria-label={t('workspace.previous')}
                  disabled={!previous || busy}
                  onClick={() => previous && openChapter(previous.name)}
                />
              }
            >
              <ChevronLeft className='size-3.5' />
            </TooltipTrigger>
            <TooltipContent side='bottom'>{t('workspace.previous')}</TooltipContent>
          </Tooltip>
          <Choice
            value={current}
            choices={choices}
            label={t('workspace.chapter')}
            size='sm'
            side='bottom'
            disabled={busy}
            className='max-w-56'
            onChange={openChapter}
          />
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type='button'
                  variant='ghost'
                  size='icon-xs'
                  className='text-muted-foreground hover:text-foreground'
                  aria-label={t('workspace.next')}
                  disabled={!next || busy}
                  onClick={() => next && openChapter(next.name)}
                />
              }
            >
              <ChevronRight className='size-3.5' />
            </TooltipTrigger>
            <TooltipContent side='bottom'>{t('workspace.next')}</TooltipContent>
          </Tooltip>
          <span className='ml-1.5 shrink-0 text-[10px] text-muted-foreground tabular-nums'>
            {index + 1} / {chapters.length}
          </span>
          {switching.isPending && (
            <LoaderCircle
              className='ml-1 size-3 shrink-0 animate-spin text-muted-foreground'
              aria-hidden='true'
            />
          )}
        </div>
        <div className='ml-auto flex min-w-0 shrink items-center justify-end gap-1'>
          {queueRunning ? (
            <>
              <span
                role='status'
                aria-live='polite'
                className='flex min-w-0 items-center gap-1.5 text-[10px] text-muted-foreground'
              >
                <LoaderCircle
                  className='size-3 shrink-0 animate-spin text-primary'
                  aria-hidden='true'
                />
                <span className='max-w-60 truncate'>
                  {t('workspace.queueProgress', {
                    index: queue.index + 1,
                    total: queue.names.length,
                    name: queue.currentName ?? '',
                  })}
                </span>
              </span>
              <Button
                type='button'
                size='sm'
                variant='outline'
                className='h-6 shrink-0 gap-1 px-2 text-[10px]'
                onClick={() => queue.cancel()}
              >
                <Square className='size-3 fill-current' />
                {t('workspace.queueCancel')}
              </Button>
            </>
          ) : queue.status === 'done' || queue.status === 'cancelled' ? (
            <>
              <span
                role='status'
                className='max-w-72 truncate text-[10px] text-muted-foreground'
                title={queue.error ?? undefined}
              >
                {queueSummary}
              </span>
              <Tooltip>
                <TooltipTrigger
                  render={
                    <Button
                      type='button'
                      variant='ghost'
                      size='icon-xs'
                      className='text-muted-foreground hover:text-foreground'
                      aria-label={t('workspace.queueDismiss')}
                      onClick={() => queue.dismiss()}
                    />
                  }
                >
                  <X className='size-3' />
                </TooltipTrigger>
                <TooltipContent side='bottom'>{t('workspace.queueDismiss')}</TooltipContent>
              </Tooltip>
            </>
          ) : (
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    type='button'
                    size='sm'
                    variant='ghost'
                    className='h-6 shrink-0 gap-1 px-2 text-[10px] text-muted-foreground hover:text-foreground'
                    disabled={busy || pipelineRunning || orderedStages.length === 0}
                    onClick={() => setConfirmingQueue(true)}
                  />
                }
              >
                <Play className='size-3' />
                {t('workspace.runAll')}
              </TooltipTrigger>
              <TooltipContent side='bottom'>{queueBlocked ?? t('workspace.runAll')}</TooltipContent>
            </Tooltip>
          )}
          <Button
            type='button'
            size='sm'
            variant='ghost'
            className='h-6 gap-1 px-2 text-[10px] text-muted-foreground hover:text-foreground'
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
                  size='icon-xs'
                  className='text-muted-foreground hover:text-destructive'
                  aria-label={t('workspace.deleteAction')}
                  disabled={busy}
                  onClick={() => setChapterToDelete(current)}
                />
              }
            >
              <Trash2 className='size-3.5' />
            </TooltipTrigger>
            <TooltipContent side='bottom'>{t('workspace.deleteAction')}</TooltipContent>
          </Tooltip>
        </div>
      </header>

      {creating && (
        <ChapterNameDialog
          suggestion={suggestChapterName(chapters.map((chapter) => chapter.name))}
          onClose={() => setCreating(false)}
          onCreate={async (name) => {
            await commands.createWorkspaceChapter(name)
            await refresh(workspaceKey, projectKey, pageKey)
          }}
        />
      )}

      <AlertDialog
        open={confirmingQueue}
        onOpenChange={(open) => {
          if (!open && queueRunning) return
          setConfirmingQueue(open)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogMedia className='bg-accent text-accent-foreground'>
              <Play className='size-5' />
            </AlertDialogMedia>
            <AlertDialogTitle>{t('workspace.queueTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('workspace.queueDescription', {
                count: chapters.length,
                stages: orderedStages.map((stage) => t(`phase.${stage}`)).join(', '),
              })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('common.cancel')}</AlertDialogCancel>
            <AlertDialogAction
              disabled={busy || pipelineRunning || orderedStages.length === 0}
              onClick={() => {
                setConfirmingQueue(false)
                queue.start(
                  chapters.map((chapter) => chapter.name),
                  orderedStages,
                )
              }}
            >
              {t('workspace.queueStart')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={chapterToDelete !== null}
        onOpenChange={(open) => {
          if (!open && !deletion.isPending) setChapterToDelete(null)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogMedia className='bg-destructive/10 text-destructive'>
              <Trash2 className='size-5' />
            </AlertDialogMedia>
            <AlertDialogTitle>{t('workspace.deleteTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('workspace.deleteDescription', { name: chapterToDelete })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deletion.isPending}>
              {t('common.cancel')}
            </AlertDialogCancel>
            <AlertDialogAction
              variant='destructive'
              disabled={deletion.isPending}
              aria-busy={deletion.isPending}
              onClick={() =>
                chapterToDelete !== null && !deletion.isPending && deletion.mutate(chapterToDelete)
              }
            >
              {deletion.isPending ? t('workspace.deleting') : t('workspace.deleteAction')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
