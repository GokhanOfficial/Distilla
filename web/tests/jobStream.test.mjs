import assert from 'node:assert/strict';
import { afterEach, beforeEach, mock, test } from 'node:test';
import { loadActiveJob, saveActiveJob, subscribeToJob } from '../src/lib/jobStream.ts';

class FakeEventSource {
  static instances = [];
  listeners = {};
  closed = false;

  constructor(url) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }
  addEventListener(name, fn) {
    this.listeners[name] = fn;
  }
  close() {
    this.closed = true;
  }
  emit(name, data) {
    this.listeners[name]({ data: JSON.stringify(data) });
  }
}

const stats = (chars) => ({ chars, words: 1, elapsedSeconds: 0 });
const snapshot = (markdown, status = 'processing') => ({ status, markdown });
const latest = () => FakeEventSource.instances.at(-1);

let text;
let log;
let respond;

/** Mirrors how the pages build up their text. */
const handlers = {
  onSnapshot: (s) => {
    text = s.markdown;
    log.push('snapshot');
  },
  onChunk: (c) => {
    text += c.delta;
    log.push(`chunk:${c.delta}:${c.aiStats.chars}`);
  },
  onDone: (d) => log.push(`done:${d.status}:${d.warningKey ?? ''}`),
  onReconnecting: () => log.push('reconnecting'),
  onError: (key) => log.push(`error:${key}`),
};

/** Advances the clock and lets the retry's awaited fetch settle. */
async function advance(ms) {
  mock.timers.tick(ms);
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

beforeEach(() => {
  text = '';
  log = [];
  respond = async () => ({ status: 200 });
  FakeEventSource.instances = [];
  const store = new Map();
  globalThis.sessionStorage = {
    getItem: (k) => store.get(k) ?? null,
    setItem: (k, v) => store.set(k, v),
    removeItem: (k) => store.delete(k),
  };
  globalThis.EventSource = FakeEventSource;
  globalThis.fetch = () => respond();
  mock.timers.enable({ apis: ['setTimeout'] });
});

afterEach(() => mock.timers.reset());

test('groups chunks into one update per 150 ms', () => {
  subscribeToJob('convert', 'j1', handlers);
  latest().emit('snapshot', snapshot(''));
  latest().emit('chunk', { delta: 'a', aiStats: stats(1) });
  mock.timers.tick(100);
  latest().emit('chunk', { delta: 'b', aiStats: stats(2) });
  assert.deepEqual(log, ['snapshot']);
  mock.timers.tick(50);
  assert.deepEqual(log, ['snapshot', 'chunk:ab:2']);
  latest().emit('chunk', { delta: 'c', aiStats: stats(3) });
  mock.timers.tick(150);
  assert.equal(text, 'abc');
});

test('delivers buffered text before the final event and forgets the job', () => {
  saveActiveJob('convert', { jobId: 'j1', filename: 'a.pdf' });
  subscribeToJob('convert', 'j1', handlers);
  latest().emit('chunk', { delta: 'x', aiStats: stats(1) });
  latest().emit('done', { ...snapshot('x', 'completed'), warningKey: 'warnings.aiLength' });
  assert.deepEqual(log, ['chunk:x:1', 'done:completed:warnings.aiLength']);
  assert.equal(loadActiveJob('convert'), null);
  assert.ok(latest().closed);
});

test('reconnects from a snapshot without losing or repeating text', async () => {
  saveActiveJob('convert', { jobId: 'j1' });
  subscribeToJob('convert', 'j1', handlers);
  latest().emit('snapshot', snapshot('one '));
  latest().emit('chunk', { delta: 'two ', aiStats: stats(8) });
  const first = latest();
  first.onerror();
  assert.ok(first.closed);
  assert.deepEqual(loadActiveJob('convert'), { jobId: 'j1' });

  await advance(1000);
  assert.equal(FakeEventSource.instances.length, 2);
  latest().emit('snapshot', snapshot('one two three '));
  first.emit('chunk', { delta: 'stale', aiStats: stats(9) });
  latest().emit('chunk', { delta: 'four', aiStats: stats(18) });
  mock.timers.tick(150);
  assert.equal(text, 'one two three four');
});

test('backs off while offline, then gives up but keeps the job id', async () => {
  respond = async () => {
    throw new TypeError('offline');
  };
  saveActiveJob('summarize', { jobId: 'j2' });
  subscribeToJob('summarize', 'j2', handlers);
  latest().onerror();
  await advance(999);
  assert.equal(log.length, 1);
  for (let i = 0; i < 20; i++) await advance(10_000);
  assert.equal(log.filter((l) => l === 'reconnecting').length, 15);
  assert.equal(log.at(-1), 'error:errors.connectionLost');
  assert.deepEqual(loadActiveJob('summarize'), { jobId: 'j2' });
  assert.equal(FakeEventSource.instances.length, 1);
});

test('stops at once when the job is gone', async () => {
  respond = async () => ({ status: 404 });
  saveActiveJob('convert', { jobId: 'j1' });
  subscribeToJob('convert', 'j1', handlers);
  latest().onerror();
  await advance(1000);
  assert.deepEqual(log, ['reconnecting', 'error:errors.jobNotFound']);
  assert.equal(loadActiveJob('convert'), null);
});

test('unsubscribing cancels pending retries and keeps the stored job', async () => {
  saveActiveJob('convert', { jobId: 'j1' });
  const stop = subscribeToJob('convert', 'j1', handlers);
  latest().emit('chunk', { delta: 'x', aiStats: stats(1) });
  latest().onerror();
  stop();
  await advance(60_000);
  assert.deepEqual(log, ['reconnecting']);
  assert.equal(FakeEventSource.instances.length, 1);
  assert.deepEqual(loadActiveJob('convert'), { jobId: 'j1' });
});

test('an old job does not clear a newer one from storage', () => {
  subscribeToJob('convert', 'old', handlers);
  saveActiveJob('convert', { jobId: 'new' });
  latest().emit('done', snapshot('', 'cancelled'));
  assert.deepEqual(loadActiveJob('convert'), { jobId: 'new' });
});
