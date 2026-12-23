<script lang="ts">
  import { login } from '../lib/api';
  import { i18n } from '../lib/i18n.svelte';
  import { toasts } from '../lib/toast.svelte';

  let { onsuccess }: { onsuccess: () => void } = $props();

  let token = $state('');
  let submitting = $state(false);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!token.trim()) return;
    submitting = true;
    try {
      if (await login(token)) onsuccess();
      else toasts.show(i18n.t('auth.invalid'), 'error');
    } catch {
      toasts.show(i18n.t('toast.serverUnreachable'), 'error');
    } finally {
      submitting = false;
    }
  }
</script>

<form onsubmit={submit} class="surface-card mx-auto mt-16 max-w-sm space-y-4 p-6">
  <label for="api-token" class="block text-sm font-semibold text-main">{i18n.t('auth.title')}</label>
  <input
    id="api-token"
    type="password"
    autocomplete="current-password"
    bind:value={token}
    placeholder={i18n.t('auth.placeholder')}
    class="surface-input w-full rounded-lg px-3 py-2 text-sm"
  />
  <button type="submit" disabled={submitting} class="btn-primary w-full px-5 py-2.5 text-sm">
    {i18n.t('auth.submit')}
  </button>
</form>
