'use client'

import { LoaderCircle } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { CustomStylesEditor } from '@/components/controls/CustomStylesEditor'
import type { CustomStyle, Face, FontFamily } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@koharu/ui/components/dialog'

/** Creates, edits, renames, and deletes the open project's custom font styles, such as each
 * character's dialogue font. Saved as one edit, so Undo restores the previous list. */
export function CustomStylesDialog({
  open,
  onClose,
  onSave,
  styles,
  families,
  defaultFace,
}: {
  open: boolean
  onClose: () => void
  onSave: (styles: CustomStyle[]) => Promise<void>
  styles: CustomStyle[]
  families: FontFamily[]
  /** The face a new style starts with, such as the selected text's font. */
  defaultFace?: Face
}) {
  const { t } = useTranslation()
  const [draft, setDraft] = useState<CustomStyle[]>(styles)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    if (!open) return
    setDraft(styles)
    setError(null)
  }, [open, styles])
  const invalid = draft.some((style) => style.name.trim() === '')
  const save = async () => {
    if (saving || invalid) return
    setSaving(true)
    setError(null)
    try {
      await onSave(
        draft.map((style) => ({
          ...style,
          name: style.name.trim(),
          face: { ...style.face },
        })),
      )
      onClose()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure))
    } finally {
      setSaving(false)
    }
  }
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !saving) onClose()
      }}
    >
      <DialogContent className='sm:max-w-2xl'>
        <div className='grid gap-4'>
          <DialogHeader>
            <DialogTitle>{t('styles.customStyles')}</DialogTitle>
            <DialogDescription>{t('styles.customStylesDescription')}</DialogDescription>
          </DialogHeader>
          <CustomStylesEditor
            styles={draft}
            families={families}
            disabled={saving}
            defaultFace={defaultFace}
            onChange={setDraft}
          />
          {invalid && (
            <p className='text-[10px] leading-4 text-destructive'>{t('styles.nameRequired')}</p>
          )}
          {error && (
            <p role='alert' className='text-[10px] leading-4 wrap-anywhere text-destructive'>
              {error}
            </p>
          )}
          <DialogFooter>
            <Button type='button' variant='outline' disabled={saving} onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button type='button' disabled={saving || invalid} aria-busy={saving} onClick={save}>
              {saving && <LoaderCircle className='size-3.5 animate-spin' aria-hidden='true' />}
              {saving ? t('common.saving') : t('common.save')}
            </Button>
          </DialogFooter>
        </div>
      </DialogContent>
    </Dialog>
  )
}
