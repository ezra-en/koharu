'use client'

import { LoaderCircle, Plus } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { workspaceError } from '@/lib/workspace'
import { Button } from '@koharu/ui/components/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@koharu/ui/components/dialog'
import { Input } from '@koharu/ui/components/input'

/** Asks for a new chapter's name, showing why when the desktop refuses it, such as a duplicate. */
export function ChapterNameDialog({
  suggestion,
  onClose,
  onCreate,
}: {
  suggestion: string
  onClose: () => void
  onCreate: (name: string) => Promise<void>
}) {
  const { t } = useTranslation()
  const [name, setName] = useState(suggestion)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    const chapter = name.trim()
    if (!chapter || pending) return
    setPending(true)
    setError(null)
    try {
      await onCreate(chapter)
      onClose()
    } catch (failure) {
      setError(workspaceError(failure))
    } finally {
      setPending(false)
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !pending) onClose()
      }}
    >
      <DialogContent className='sm:max-w-xs'>
        <form className='grid gap-4' onSubmit={submit}>
          <DialogHeader>
            <DialogTitle>{t('workspace.createTitle')}</DialogTitle>
            <DialogDescription>{t('workspace.createDescription')}</DialogDescription>
          </DialogHeader>
          <div className='grid gap-2'>
            <label htmlFor='chapter-name' className='text-[10px] font-medium text-foreground'>
              {t('workspace.nameLabel')}
            </label>
            <Input
              id='chapter-name'
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t('workspace.namePlaceholder')}
              aria-label={t('workspace.nameLabel')}
              autoComplete='off'
              autoFocus
              disabled={pending}
              aria-invalid={error !== null}
              className='h-9 bg-background text-[11px]'
            />
            {error !== null && (
              <p role='alert' className='text-[10px] leading-4 wrap-anywhere text-destructive'>
                {error}
              </p>
            )}
          </div>
          <DialogFooter>
            <Button type='button' variant='outline' disabled={pending} onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button type='submit' disabled={pending || !name.trim()} aria-busy={pending}>
              {pending ? (
                <LoaderCircle className='size-3.5 animate-spin' aria-hidden='true' />
              ) : (
                <Plus className='size-3.5' />
              )}
              {pending ? t('workspace.creating') : t('workspace.create')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
