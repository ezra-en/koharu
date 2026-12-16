'use client'

import { create } from 'zustand'

import { commands, type RunId, type Stage } from '@koharu/ipc/protocol'

import { workspaceKey, pageKey, projectKey, refresh } from './queries'
import { pipelineStages, useKoharuStore } from './store'

export type QueueStatus = 'idle' | 'running' | 'done' | 'cancelled'

export interface QueueFailure {
  name: string
  reason?: string
}

export interface QueueState {
  status: QueueStatus
  names: string[]
  /** The chapter being processed, 0-based; the last one when finished. */
  index: number
  currentName: string | null
  runId: RunId | null
  failures: QueueFailure[]
  error: string | null
}

export const initialQueueState: QueueState = {
  status: 'idle',
  names: [],
  index: 0,
  currentName: null,
  runId: null,
  failures: [],
  error: null,
}

export interface QueueJob {
  state: 'running' | 'done' | 'failed' | 'stopped'
  error?: string | null
}

/** What the runner needs of the desktop and the store, injected so the queue is testable. */
export interface QueueDeps {
  openChapter: (name: string) => Promise<unknown>
  runPipeline: (target: 'project', stages: Stage[]) => Promise<RunId>
  stopPipeline: () => Promise<unknown>
  job: (runId: RunId) => QueueJob | undefined
  subscribe: (listener: () => void) => () => void
  refresh: () => Promise<unknown>
}

export interface QueueHandle {
  /** Stops the current run, or the next chapter before it starts, then ends the queue. */
  cancel: () => void
  /** Resolves once the queue is over and its queries refreshed. */
  finished: Promise<void>
}

function reason(error: unknown): string {
  return error instanceof Error ? error.message : typeof error === 'string' ? error : String(error)
}

/** Resolves with the job once it leaves `running`, checking its state right after subscribing
 * so one that ended before the wait still settles. */
function waitForJob(runId: RunId, deps: QueueDeps): Promise<QueueJob> {
  return new Promise((resolve) => {
    let settled = false
    let unsubscribe: (() => void) | undefined
    const check = () => {
      if (settled) return
      const job = deps.job(runId)
      if (job === undefined || job.state === 'running') return
      settled = true
      unsubscribe?.()
      resolve(job)
    }
    unsubscribe = deps.subscribe(check)
    if (settled) unsubscribe()
    else check()
  })
}

/** Runs the chapters in order, opening each and running the stages on the whole project, and
 * continues past a chapter that fails. Cancelling stops the current run through the desktop and
 * waits for it to end before ending the queue, leaving the remaining chapters unopened. */
export function startQueue(
  names: string[],
  stages: Stage[],
  deps: QueueDeps,
  report: (state: QueueState) => void,
): QueueHandle {
  if (names.length === 0 || stages.length === 0) {
    return { cancel: () => undefined, finished: Promise.resolve() }
  }
  const failures: QueueFailure[] = []
  let index = 0
  let currentName: string | null = null
  let runId: RunId | null = null
  let error: string | null = null
  let cancelled = false

  const snapshot = (status: QueueStatus): QueueState => ({
    status,
    names: [...names],
    index,
    currentName,
    runId,
    failures: failures.map((failure) => ({ ...failure })),
    error,
  })

  const stop = () => {
    try {
      return Promise.resolve(deps.stopPipeline()).catch((failure: unknown) => {
        error = reason(failure)
      })
    } catch (failure) {
      error = reason(failure)
      return Promise.resolve()
    }
  }

  const cancel = () => {
    if (cancelled) return
    cancelled = true
    void stop()
  }

  const run = async () => {
    report(snapshot('running'))
    try {
      for (let i = 0; i < names.length; i++) {
        if (cancelled) break
        index = i
        const name = names[i]!
        currentName = name
        runId = null
        report(snapshot('running'))
        try {
          await deps.openChapter(name)
        } catch (failure) {
          if (cancelled) break
          failures.push({ name, reason: reason(failure) })
          report(snapshot('running'))
          continue
        }
        if (cancelled) break
        let started: RunId
        try {
          started = await deps.runPipeline('project', stages)
        } catch (failure) {
          if (cancelled) break
          failures.push({ name, reason: reason(failure) })
          report(snapshot('running'))
          continue
        }
        runId = started
        report(snapshot('running'))
        // A cancel that arrived while the run was being started stopped nothing yet.
        if (cancelled) void stop()
        const job = await waitForJob(started, deps)
        if (cancelled) break
        if (job.state !== 'done') {
          failures.push(job.error ? { name, reason: job.error } : { name })
          report(snapshot('running'))
        }
      }
    } catch (failure) {
      error = reason(failure)
    } finally {
      try {
        await deps.refresh()
      } catch (failure) {
        error ??= reason(failure)
      }
      report(snapshot(cancelled ? 'cancelled' : 'done'))
    }
  }

  return { cancel, finished: run() }
}

interface QueueStore extends QueueState {
  start: (names: string[], stages: Stage[]) => void
  cancel: () => void
  dismiss: () => void
}

let active: QueueHandle | null = null

const deps: QueueDeps = {
  openChapter: (name) => commands.openWorkspaceChapter(name),
  runPipeline: (target, stages) => commands.runPipeline(target, stages),
  stopPipeline: () => commands.stopPipeline(),
  job: (runId) => useKoharuStore.getState().jobs[String(runId)],
  subscribe: (listener) => useKoharuStore.subscribe(listener),
  refresh: () => refresh(workspaceKey, projectKey, pageKey),
}

/** The sequential run across the active workspace's chapters. */
export const useQueue = create<QueueStore>()((set, get) => ({
  ...initialQueueState,
  start: (names, stages) => {
    const ordered = pipelineStages.filter((stage) => stages.includes(stage))
    if (get().status === 'running' || names.length === 0 || ordered.length === 0) return
    if (Object.values(useKoharuStore.getState().jobs).some((job) => job.state === 'running')) return
    const list = [...names]
    set({ ...initialQueueState, status: 'running', names: list })
    const handle = startQueue(list, ordered, deps, (state) => set(state))
    active = handle
    void handle.finished.finally(() => {
      if (active === handle) active = null
    })
  },
  cancel: () => {
    if (get().status !== 'running') return
    active?.cancel()
  },
  dismiss: () => {
    if (get().status === 'running') return
    set({ ...initialQueueState })
  },
}))
