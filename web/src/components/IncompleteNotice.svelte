<script lang="ts">
  import { i18n } from '../lib/i18n.svelte';

  let { messageKey }: { messageKey: string } = $props();
</script>

<div
  role="alert"
  class="rounded-xl border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm text-main"
>
  {i18n.t(messageKey)}
</div>
