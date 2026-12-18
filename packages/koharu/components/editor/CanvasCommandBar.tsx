'use client'

import { InferenceControl } from '@/components/editor/InferenceControl'
import { send, usePage, useWorkspace } from '@/lib/queries'
import { useQueue } from '@/lib/queue'
import { pipelineStages, useKoharuStore, type PipelineScope } from '@/lib/store'
import { commands, type Stage, type Target } from '@koharu/ipc/protocol'

export function CanvasCommandBar() {
  const page = usePage().data
  const selectedPages = useKoharuStore((state) => state.selectedPages)
  const jobs = useKoharuStore((state) => state.jobs)
  const running = Object.values(jobs).find((job) => job.state === 'running')
  const workspace = useWorkspace().data

  const run = (selection: PipelineScope, stages: Stage[]) => {
    // A run takes its stages in the pipeline's order, whichever order they were picked in.
    const ordered = pipelineStages.filter((stage) => stages.includes(stage))
    if (selection === 'project' && workspace && workspace.chapters.length > 0) {
      useQueue.getState().start(
        workspace.chapters.map((chapter) => chapter.name),
        ordered,
      )
      return
    }
    const target: Target = selection === 'selected-pages' ? { pages: selectedPages } : 'project'
    send(commands.runPipeline, target, ordered)
  }

  return (
    <header className='flex h-10 shrink-0 items-center gap-2 border-b border-border/80 bg-[var(--surface-toolbar)] px-2.5'>
      <div className='min-w-0 flex-1' />
      <InferenceControl disabled={!page || Boolean(running)} onRun={run} />
    </header>
  )
}
