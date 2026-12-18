'use client'

import { Italic, Plus, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { Choice } from '@/components/controls/Choice'
import { FontPicker } from '@/components/controls/FontPicker'
import { usableFontWeights } from '@/lib/styles'
import type { CustomStyle, Face, FontFamily } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import { Input } from '@koharu/ui/components/input'
import { Toggle } from '@koharu/ui/components/toggle'

/** A fresh id for a new custom style, stable across renames. */
function newStyleId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID()
  }
  return `style-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`
}

/** The custom font styles, each a name beside its font, weight, italic, and delete button, with a
 * button beneath to add one. Used by the project's Manage Styles dialog and by Preferences, where
 * its changes seed new projects. */
export function CustomStylesEditor({
  styles,
  families,
  disabled,
  defaultFace,
  onChange,
}: {
  styles: CustomStyle[]
  families: FontFamily[]
  disabled?: boolean
  /** The face a newly added style starts with, such as the selected text's font. */
  defaultFace?: Face
  onChange: (styles: CustomStyle[]) => void
}) {
  const { t } = useTranslation()
  const update = (id: string, patch: Partial<CustomStyle>) =>
    onChange(styles.map((style) => (style.id === id ? { ...style, ...patch } : style)))
  const updateFace = (style: CustomStyle, patch: Face) =>
    update(style.id, { face: { ...style.face, ...patch } })
  const add = () => {
    const used = new Set(styles.map((style) => style.name))
    let number = styles.length + 1
    let name = t('styles.newStyleName', { number })
    while (used.has(name)) name = t('styles.newStyleName', { number: ++number })
    onChange([...styles, { id: newStyleId(), name, face: { ...defaultFace } }])
  }
  const toggle =
    'size-8 min-w-8 shrink-0 px-0 text-muted-foreground aria-pressed:bg-transparent aria-pressed:text-primary aria-pressed:hover:bg-muted'
  return (
    <div className='grid gap-2'>
      {styles.length === 0 ? (
        <p className='py-2 text-[11px] leading-4 text-muted-foreground'>
          {t('styles.noCustomStyles')}
        </p>
      ) : (
        <div className='divide-y divide-border/60'>
          {styles.map((style) => {
            const face = style.face ?? {}
            const name = style.name || t('styles.unnamed')
            const font = face.family?.toLowerCase()
            const weights = usableFontWeights(
              families.find((family) => family.name.toLowerCase() === font),
            )
            if (face.weight != null && !weights.includes(face.weight)) weights.push(face.weight)
            const choices: Record<string, string> = {
              default: t('styles.defaultWeight'),
              ...Object.fromEntries(
                weights.sort((a, b) => a - b).map((weight) => [`w${weight}`, String(weight)]),
              ),
            }
            return (
              <div
                key={style.id}
                className='grid grid-cols-[minmax(0,0.8fr)_minmax(0,1.2fr)_auto_auto_auto] items-center gap-2 py-2 [&_[aria-haspopup]>svg:last-child]:size-3'
              >
                <Input
                  value={style.name}
                  disabled={disabled}
                  aria-label={t('styles.nameLabel')}
                  placeholder={t('styles.namePlaceholder')}
                  aria-invalid={style.name.trim() === ''}
                  className='h-8 min-w-0 text-[12px]'
                  onChange={(event) => update(style.id, { name: event.currentTarget.value })}
                />
                <div className='min-w-0'>
                  <FontPicker
                    value={face.family ?? ''}
                    families={families}
                    disabled={disabled}
                    variant='ghost'
                    ariaLabel={t('styles.font', { name })}
                    onChange={(family) => updateFace(style, { family })}
                  />
                </div>
                <Choice
                  className='w-24 shrink-0 border-transparent hover:bg-muted aria-expanded:bg-muted dark:bg-transparent dark:hover:bg-muted/50'
                  label={t('styles.weight', { name })}
                  value={face.weight == null ? 'default' : `w${face.weight}`}
                  choices={choices}
                  disabled={disabled}
                  onChange={(next) =>
                    updateFace(style, {
                      weight: next === 'default' ? null : Number(next.slice(1)),
                    })
                  }
                />
                <Toggle
                  aria-label={t('styles.italic', { name })}
                  className={toggle}
                  disabled={disabled}
                  pressed={face.italic === true}
                  onPressedChange={(pressed) =>
                    updateFace(style, { italic: pressed ? true : null })
                  }
                >
                  <Italic />
                </Toggle>
                <Button
                  type='button'
                  variant='ghost'
                  size='icon-sm'
                  aria-label={t('styles.deleteStyle', { name })}
                  disabled={disabled}
                  className='size-8 text-muted-foreground hover:bg-destructive/10 hover:text-destructive'
                  onClick={() => onChange(styles.filter((item) => item.id !== style.id))}
                >
                  <Trash2 className='size-3.5' />
                </Button>
              </div>
            )
          })}
        </div>
      )}
      <div>
        <Button
          type='button'
          variant='outline'
          size='sm'
          disabled={disabled}
          className='h-7 gap-1.5 text-[11px]'
          onClick={add}
        >
          <Plus className='size-3.5' />
          {t('styles.newStyle')}
        </Button>
      </div>
    </div>
  )
}
