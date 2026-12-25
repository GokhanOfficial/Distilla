import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

/** Every `errors.*` / `warnings.*` key the server or the job stream can hand to the UI. */
const used = new Set(
  [
    ...readdirSync(new URL('../../src', import.meta.url), { recursive: true })
      .filter((file) => file.endsWith('.rs'))
      .map((file) => read(`../../src/${file}`)),
    read('../src/lib/jobStream.ts'),
  ].flatMap((source) => source.match(/(?<=["'])(errors|warnings)\.[A-Za-z]+(?=["'])/g) ?? []),
);

test('every server error key is translated into both languages', () => {
  const [tr, en] = read('../src/lib/i18n.svelte.ts').split(/^  en: \{$/m);
  assert.ok(used.size > 10);
  for (const [lang, dictionary] of Object.entries({ tr, en })) {
    const missing = [...used].filter((key) => !dictionary.includes(`'${key}':`));
    assert.deepEqual(missing, [], `missing in ${lang}`);
  }
});
