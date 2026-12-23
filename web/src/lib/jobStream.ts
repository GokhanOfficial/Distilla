import type { AiStats, JobKind, JobSnapshot, JobStreamHandlers } from './api';

/** Streaming text is handed to the UI at most this often; each update re-renders the preview. */
const CHUNK_FLUSH_MS = 150;
const RETRY_BASE_MS = 1000;
const RETRY_MAX_MS = 10_000;
/** Roughly two minutes of retries before giving up. */
const MAX_RETRIES = 15;

const TERMINAL: JobSnapshot['status'][] = ['completed', 'failed', 'cancelled'];

export interface ActiveJob {
  jobId: string;
  filename?: string;
}

const storageKey = (kind: JobKind) => `distilla-job-${kind}`;

/** Remembers the running job so a reload or page change can re-attach to it. */
export function saveActiveJob(kind: JobKind, job: ActiveJob): void {
  try {
    sessionStorage.setItem(storageKey(kind), JSON.stringify(job));
  } catch {
    // storage unavailable: only resuming after a reload is lost
  }
}

export function loadActiveJob(kind: JobKind): ActiveJob | null {
  try {
    const job = JSON.parse(sessionStorage.getItem(storageKey(kind)) || 'null');
    return typeof job?.jobId === 'string' ? job : null;
  } catch {
    return null;
  }
}

function forgetActiveJob(kind: JobKind, jobId: string): void {
  if (loadActiveJob(kind)?.jobId !== jobId) return;
  try {
    sessionStorage.removeItem(storageKey(kind));
  } catch {
    // ignore
  }
}

/**
 * Follows a job over SSE. A lost connection is re-established with backoff; the server
 * starts every connection with a full snapshot, so no text is lost or duplicated.
 * Returns a function that stops following (the job itself keeps running).
 */
export function subscribeToJob(kind: JobKind, jobId: string, handlers: JobStreamHandlers): () => void {
  const jobUrl = `/api/${kind}/jobs/${encodeURIComponent(jobId)}`;
  let source: EventSource | null = null;
  let closed = false;
  let retries = 0;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;

  let pendingText = '';
  let pendingStats: AiStats | null = null;
  let flushTimer: ReturnType<typeof setTimeout> | undefined;

  const dropPending = () => {
    clearTimeout(flushTimer);
    flushTimer = undefined;
    pendingText = '';
    pendingStats = null;
  };

  const flush = () => {
    const delta = pendingText;
    const aiStats = pendingStats;
    dropPending();
    if (delta && aiStats) handlers.onChunk?.({ delta, aiStats });
  };

  const close = () => {
    closed = true;
    clearTimeout(retryTimer);
    dropPending();
    source?.close();
    source = null;
  };

  const fail = (errorKey: string, forget: boolean) => {
    flush();
    close();
    if (forget) forgetActiveJob(kind, jobId);
    handlers.onError?.(errorKey);
  };

  const finish = (done: Parameters<NonNullable<JobStreamHandlers['onDone']>>[0]) => {
    flush();
    close();
    forgetActiveJob(kind, jobId);
    handlers.onDone?.(done);
  };

  const scheduleRetry = () => {
    if (retries >= MAX_RETRIES) {
      // Keep the stored id: reloading the page later can still pick the job up.
      fail('errors.connectionLost', false);
      return;
    }
    const delay = Math.min(RETRY_BASE_MS * 2 ** retries, RETRY_MAX_MS);
    retries++;
    handlers.onReconnecting?.();
    retryTimer = setTimeout(retry, delay);
  };

  const retry = async () => {
    // EventSource hides the HTTP status, so ask first whether the job still exists.
    let status = 0;
    try {
      status = (await fetch(jobUrl)).status;
    } catch {
      // still offline
    }
    if (closed) return;
    if (status === 404) fail('errors.jobNotFound', true);
    else if (status === 401) fail('errors.unauthorized', false);
    else if (status === 200) open();
    else scheduleRetry();
  };

  const open = () => {
    const es = new EventSource(`${jobUrl}/events`);
    source = es;

    const on = <T>(name: string, handle: (data: T) => void) => {
      es.addEventListener(name, (e) => {
        if (closed || source !== es) return;
        let data: T;
        try {
          data = JSON.parse((e as MessageEvent).data);
        } catch {
          return; // ignore malformed
        }
        handle(data);
      });
    };

    on<JobSnapshot>('snapshot', (snap) => {
      retries = 0;
      dropPending(); // already contained in the snapshot
      handlers.onSnapshot?.(snap);
      if (TERMINAL.includes(snap.status)) finish(snap);
    });
    on<Parameters<NonNullable<JobStreamHandlers['onState']>>[0]>('state', (state) => {
      handlers.onState?.(state);
    });
    on<{ delta: string; aiStats: AiStats }>('chunk', (chunk) => {
      pendingText += chunk.delta;
      pendingStats = chunk.aiStats;
      flushTimer ??= setTimeout(flush, CHUNK_FLUSH_MS);
    });
    on<Parameters<NonNullable<JobStreamHandlers['onDone']>>[0]>('done', finish);

    es.onerror = () => {
      if (closed || source !== es) return;
      es.close();
      source = null;
      scheduleRetry();
    };
  };

  open();
  return close;
}
