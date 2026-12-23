<script lang="ts">
  import { onMount } from 'svelte';
  import Header from './components/Header.svelte';
  import LoginForm from './components/LoginForm.svelte';
  import ToastContainer from './components/ToastContainer.svelte';
  import ConverterPage from './pages/ConverterPage.svelte';
  import SummarizerPage from './pages/SummarizerPage.svelte';
  import MdToPdfPage from './pages/MdToPdfPage.svelte';
  import { fetchAppConfig, UnauthorizedError, type AppConfigResponse } from './lib/api';
  import { i18n } from './lib/i18n.svelte';
  import { router } from './lib/router.svelte';
  import { toasts } from './lib/toast.svelte';

  const fallbackConfig: AppConfigResponse = {
    appName: 'Distilla',
    convertModels: [],
    defaultConvertModel: null,
    summarizeModels: [],
    defaultSummarizeModel: null,
    maxUploadSizeMb: 1024,
    textMaxInputMb: 5,
    mediaMaxOutputSizeMb: 100,
    supportedExtensions: [
      '.pdf', '.txt', '.md', '.docx', '.doc', '.pptx', '.ppt', '.xlsx', '.xls',
      '.png', '.jpg', '.jpeg', '.webp', '.gif',
      '.mp3', '.wav', '.ogg', '.m4a', '.aac', '.opus', '.flac', '.oga', '.weba',
      '.mp4', '.mov', '.avi', '.mkv', '.webm', '.3gp', '.m4v', '.mpeg', '.mpg', '.wmv', '.flv',
    ],
    formats: [],
    capabilities: { ai: true, ffmpeg: true, office: true, pdf: true },
  };

  let appConfig = $state<AppConfigResponse>(fallbackConfig);

  // Pages resume running jobs on mount, so they wait until access is settled.
  let access = $state<'pending' | 'denied' | 'granted'>('pending');

  async function loadConfig() {
    try {
      appConfig = await fetchAppConfig();
      document.title = `${appConfig.appName} — ${i18n.t('app.tagline')}`;
      access = 'granted';
    } catch (err) {
      if (err instanceof UnauthorizedError) {
        access = 'denied';
        return;
      }
      toasts.show(i18n.t('toast.serverUnreachable'), 'error');
      access = 'granted';
    }
  }

  onMount(loadConfig);
</script>

<div class="flex min-h-screen flex-col">
  <Header appName={appConfig.appName} />

  <main class="flex-1 px-4 py-8">
    {#if access === 'denied'}
      <LoginForm onsuccess={loadConfig} />
    {:else if access === 'pending'}
      <!-- config request in flight -->
    {:else if router.path === '/summarizer'}
      <SummarizerPage config={appConfig} />
    {:else if router.path === '/md-to-pdf'}
      <MdToPdfPage config={appConfig} />
    {:else}
      <ConverterPage config={appConfig} />
    {/if}
  </main>

  <ToastContainer />
</div>
