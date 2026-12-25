import { i18n } from './i18n.svelte';

export { loadActiveJob, saveActiveJob, subscribeToJob } from './jobStream';

export type JobKind = 'convert' | 'summarize';

export interface ModelOption {
  id: string;
  label: string;
}

export interface FormatInfo {
  ext: string;
  name: string;
  category: string;
  mime: string;
}

export interface AppConfigResponse {
  appName: string;
  convertModels: ModelOption[];
  defaultConvertModel: string | null;
  summarizeModels: ModelOption[];
  defaultSummarizeModel: string | null;
  maxUploadSizeMb: number;
  textMaxInputMb: number;
  mediaMaxOutputSizeMb: number;
  supportedExtensions: string[];
  formats: FormatInfo[];
  capabilities: {
    ai: boolean;
    ffmpeg: boolean;
    office: boolean;
    pdf: boolean;
  };
}

export interface UploadProgress {
  percent: number;
  loaded: number;
  total: number;
  averageSpeed: number;
  etaSeconds: number | null;
}

export interface MediaProgress {
  percent: number;
  bitrateKbps: number;
  attempt: number;
  durationSeconds: number;
  elapsedSeconds: number;
  etaSeconds: number | null;
}

export interface AiStats {
  chars: number;
  words: number;
  elapsedSeconds: number;
}

export interface JobSnapshot {
  jobId: string;
  kind: JobKind;
  status: 'pending' | 'processing' | 'completed' | 'failed' | 'cancelled';
  phase: string;
  messageKey: string;
  filename?: string | null;
  generatedTitle?: string | null;
  markdown: string;
  progress: number;
  mediaProgress?: MediaProgress | null;
  aiStats?: AiStats | null;
  error?: string | null;
  errorKey?: string | null;
  /** Set when the job completed but the text is only a partial result. */
  warningKey?: string | null;
}

export interface JobStreamHandlers {
  onSnapshot?: (snap: JobSnapshot) => void;
  onState?: (state: {
    status: JobSnapshot['status'];
    phase: string;
    messageKey: string;
    progress: number;
    mediaProgress?: MediaProgress | null;
    aiStats?: AiStats | null;
  }) => void;
  onChunk?: (chunk: { delta: string; aiStats: AiStats }) => void;
  onDone?: (done: {
    status: JobSnapshot['status'];
    markdown: string;
    generatedTitle?: string | null;
    error?: string | null;
    errorKey?: string | null;
    warningKey?: string | null;
  }) => void;
  /** The connection dropped and is being re-established; onSnapshot follows on success. */
  onReconnecting?: () => void;
  /** Following the job failed for good; receives an i18n key. */
  onError?: (errorKey: string) => void;
}

export class UnauthorizedError extends Error {}

/** Localized text for a server error, falling back to the server's own message. */
export function serverErrorText(
  data: { error?: string | null; errorKey?: string | null },
  fallback: string,
): string {
  const localized = data.errorKey ? i18n.t(data.errorKey) : '';
  if (localized && localized !== data.errorKey) return localized;
  return data.error || fallback;
}

/** fetch() that reports an unreachable server in the user's language. */
async function request(url: string, init?: RequestInit): Promise<Response> {
  try {
    return await fetch(url, init);
  } catch {
    throw new Error(i18n.t('toast.serverUnreachable'));
  }
}

async function readJson(res: Response) {
  return res.json().catch(() => ({}));
}

export async function fetchAppConfig(): Promise<AppConfigResponse> {
  const res = await fetch('/api/config');
  if (res.status === 401) throw new UnauthorizedError();
  if (!res.ok) throw new Error('Failed to load server configuration');
  return res.json();
}

/** Exchanges the API token for an HttpOnly cookie. Returns false if it was rejected. */
export async function login(token: string): Promise<boolean> {
  const res = await fetch('/api/auth', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ token }),
  });
  if (res.status === 401) return false;
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return true;
}

export function startConversionUpload(
  file: File,
  model: string,
  onProgress: (p: UploadProgress) => void,
): { promise: Promise<{ jobId: string }>; abort: () => void } {
  const xhr = new XMLHttpRequest();
  const formData = new FormData();
  formData.append('model', model);
  formData.append('file', file);

  const startedAt = Date.now();

  const promise = new Promise<{ jobId: string }>((resolve, reject) => {
    xhr.upload.addEventListener('progress', (e) => {
      if (!e.lengthComputable) return;
      const elapsedSec = Math.max((Date.now() - startedAt) / 1000, 0.001);
      const averageSpeed = e.loaded / elapsedSec;
      const remaining = Math.max(e.total - e.loaded, 0);
      const etaSeconds = averageSpeed > 0 ? remaining / averageSpeed : null;
      const percent = Math.round((e.loaded / e.total) * 100);
      onProgress({
        percent,
        loaded: e.loaded,
        total: e.total,
        averageSpeed,
        etaSeconds,
      });
    });

    xhr.addEventListener('load', () => {
      try {
        const data = JSON.parse(xhr.responseText || '{}');
        if (xhr.status >= 200 && xhr.status < 300 && data.jobId) {
          resolve({ jobId: data.jobId });
        } else {
          reject(new Error(serverErrorText(data, i18n.t('errors.uploadFailed'))));
        }
      } catch {
        reject(new Error(i18n.t('errors.uploadFailed')));
      }
    });

    xhr.addEventListener('abort', () => {
      reject(new DOMException('Upload cancelled', 'AbortError'));
    });

    xhr.addEventListener('error', () => {
      reject(new Error(i18n.t('toast.serverUnreachable')));
    });

    xhr.open('POST', '/api/convert/jobs');
    xhr.send(formData);
  });

  return {
    promise,
    abort: () => xhr.abort(),
  };
}

export async function startSummarizeJob(markdown: string, model: string): Promise<{ jobId: string }> {
  const res = await request('/api/summarize/jobs', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ markdown, model }),
  });
  const data = await readJson(res);
  if (!res.ok || !data.jobId) {
    throw new Error(serverErrorText(data, i18n.t('errors.serverError')));
  }
  return { jobId: data.jobId };
}

export async function cancelJob(kind: JobKind, jobId: string): Promise<void> {
  await fetch(`/api/${kind}/jobs/${encodeURIComponent(jobId)}/cancel`, {
    method: 'POST',
  });
}

export async function generateTitle(markdown: string, model?: string): Promise<string> {
  const res = await request('/api/generate-title', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ markdown, model }),
  });
  const data = await readJson(res);
  if (!res.ok) throw new Error(serverErrorText(data, `HTTP ${res.status}`));
  return data.title || 'document';
}

export async function generatePdfBlob(markdown: string, filename: string): Promise<{ blob: Blob; filename: string }> {
  const res = await request('/api/pdf', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ markdown, filename }),
  });

  if (!res.ok) {
    throw new Error(serverErrorText(await readJson(res), i18n.t('errors.pdfFailed')));
  }

  const blob = await res.blob();
  const safeFilename = filename.endsWith('.pdf') ? filename : `${filename}.pdf`;
  return { blob, filename: safeFilename };
}
