import { beforeEach, describe, expect, it, vi } from 'vitest'

import {
  initialQueueState,
  startQueue,
  useQueue,
  type QueueDeps,
  type QueueJob,
  type QueueState,
} from '@/lib/queue'
import { useKoharuStore } from '@/lib/store'
import { commands, type RunId, type Stage } from '@koharu/ipc/protocol'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

/** Flushes the runner's chained microtasks without timers. */
async function tick() {
  for (let i = 0; i < 10; i++) await Promise.resolve()
}

function setup(events: string[] = []) {
  const jobs = new Map<RunId, QueueJob>()
  const listeners = new Set<() => void>()
  let nextRun = 0
  const setJob = (id: RunId, state: QueueJob['state'], error: string | null = null) => {
    jobs.set(id, { state, error })
    for (const listener of listeners) listener()
  }
  const openChapter = vi.fn(async (name: string) => {
    events.push(`open:${name}`)
    return null
  })
  const runPipeline = vi.fn(async (_target: 'project', stages: Stage[]) => {
    const id = ++nextRun
    events.push(`run:${id}:${stages.join(',')}`)
    setJob(id, 'running')
    return id
  })
  const stopPipeline = vi.fn(async () => null)
  const refresh = vi.fn(async () => {
    events.push('refresh')
    return null
  })
  const deps: QueueDeps = {
    openChapter,
    runPipeline,
    stopPipeline,
    job: (id) => jobs.get(id),
    subscribe: (listener) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    refresh,
  }
  return { deps, jobs, setJob, openChapter, runPipeline, stopPipeline, refresh }
}

describe('startQueue', () => {
  it('runs chapters in order, continues past failures, and records them', async () => {
    const events: string[] = []
    const h = setup(events)
    const reports: QueueState[] = []
    const handle = startQueue(
      ['01 One', '02 Two', '03 Three'],
      ['detect', 'translate'],
      h.deps,
      (state) => reports.push(state),
    )
    await tick()
    expect(events).toEqual(['open:01 One', 'run:1:detect,translate'])
    expect(reports.at(-1)).toMatchObject({
      status: 'running',
      index: 0,
      currentName: '01 One',
      runId: 1,
    })

    h.setJob(1, 'failed', 'boom')
    await tick()
    expect(events).toEqual([
      'open:01 One',
      'run:1:detect,translate',
      'open:02 Two',
      'run:2:detect,translate',
    ])
    h.setJob(2, 'done')
    await tick()
    expect(events.at(-1)).toBe('run:3:detect,translate')
    h.setJob(3, 'stopped')
    await handle.finished

    expect(events).toEqual([
      'open:01 One',
      'run:1:detect,translate',
      'open:02 Two',
      'run:2:detect,translate',
      'open:03 Three',
      'run:3:detect,translate',
      'refresh',
    ])
    expect(h.refresh).toHaveBeenCalledTimes(1)
    expect(h.runPipeline).toHaveBeenCalledTimes(3)
    expect(reports.at(-1)).toEqual({
      status: 'done',
      names: ['01 One', '02 Two', '03 Three'],
      index: 2,
      currentName: '03 Three',
      runId: 3,
      failures: [{ name: '01 One', reason: 'boom' }, { name: '03 Three' }],
      error: null,
    })
  })

  it('records a chapter that cannot be opened and continues with the next', async () => {
    const h = setup()
    h.openChapter.mockRejectedValueOnce('missing chapter')
    const reports: QueueState[] = []
    const handle = startQueue(['01', '02'], ['detect'], h.deps, (state) => reports.push(state))
    await tick()
    expect(h.openChapter.mock.calls.map(([name]) => name)).toEqual(['01', '02'])
    h.setJob(1, 'done')
    await handle.finished
    expect(h.runPipeline).toHaveBeenCalledTimes(1)
    expect(reports.at(-1)).toMatchObject({
      status: 'done',
      failures: [{ name: '01', reason: 'missing chapter' }],
    })
  })

  it('cancel stops the pipeline, waits for the current run to end, and opens no more chapters', async () => {
    const events: string[] = []
    const h = setup(events)
    const reports: QueueState[] = []
    const handle = startQueue(['a', 'b', 'c'], ['detect'], h.deps, (state) => reports.push(state))
    await tick()
    let settled = false
    void handle.finished.then(() => {
      settled = true
    })
    handle.cancel()
    expect(h.stopPipeline).toHaveBeenCalledTimes(1)
    await tick()
    expect(settled).toBe(false)
    expect(events).toEqual(['open:a', 'run:1:detect'])

    h.setJob(1, 'stopped')
    await handle.finished
    expect(settled).toBe(true)
    expect(h.openChapter.mock.calls.map(([name]) => name)).toEqual(['a'])
    expect(events).toEqual(['open:a', 'run:1:detect', 'refresh'])
    expect(reports.at(-1)).toEqual({
      status: 'cancelled',
      names: ['a', 'b', 'c'],
      index: 0,
      currentName: 'a',
      runId: 1,
      failures: [],
      error: null,
    })
  })

  it('does not start a run when cancelled while opening a chapter', async () => {
    const h = setup()
    const opened = deferred<null>()
    h.openChapter.mockReturnValueOnce(opened.promise)
    const handle = startQueue(['a', 'b'], ['detect'], h.deps, () => undefined)
    await tick()
    expect(h.openChapter).toHaveBeenCalledTimes(1)
    handle.cancel()
    expect(h.stopPipeline).toHaveBeenCalledTimes(1)
    opened.resolve(null)
    await handle.finished
    expect(h.runPipeline).not.toHaveBeenCalled()
    expect(h.openChapter).toHaveBeenCalledTimes(1)
  })

  it('settles when the run already ended before the runner waits for it', async () => {
    const h = setup()
    h.runPipeline.mockImplementationOnce(async () => {
      h.setJob(7, 'done')
      return 7
    })
    const reports: QueueState[] = []
    const handle = startQueue(['only'], ['translate'], h.deps, (state) => reports.push(state))
    await handle.finished
    expect(h.openChapter).toHaveBeenCalledTimes(1)
    expect(h.refresh).toHaveBeenCalledTimes(1)
    expect(reports.at(-1)).toMatchObject({ status: 'done', failures: [] })
  })
})

describe('useQueue', () => {
  beforeEach(() => {
    useQueue.setState({ ...initialQueueState })
    useKoharuStore.setState({ jobs: {} })
  })

  it('ignores empty chapter or stage lists and a running pipeline', () => {
    const open = vi.spyOn(commands, 'openWorkspaceChapter').mockResolvedValue(null)
    useQueue.getState().start([], ['detect'])
    useQueue.getState().start(['01'], [])
    useKoharuStore.setState({
      jobs: {
        '7': {
          id: 7,
          state: 'running',
          completed: 0,
          total: 1,
          stage: null,
          page: null,
          error: null,
          failed: [],
        },
      },
    })
    useQueue.getState().start(['01'], ['detect'])
    expect(useQueue.getState().status).toBe('idle')
    expect(open).not.toHaveBeenCalled()
  })

  it('does not start a second queue while one is running', () => {
    const open = vi.spyOn(commands, 'openWorkspaceChapter').mockResolvedValue(null)
    useQueue.setState({ ...initialQueueState, status: 'running' })
    useQueue.getState().start(['01'], ['detect'])
    expect(open).not.toHaveBeenCalled()
  })
})
