export type Lang = 'tr' | 'en';

const translations = {
  tr: {
    'app.tagline': 'AI Doküman & Medya → Markdown',
    'nav.converter': 'Metinleştirici',
    'nav.summarizer': 'Özetleyici',
    'nav.editor': 'MD → PDF',

    'converter.title': 'Dosyayı Markdown’a Dönüştür',
    'converter.subtitle': 'PDF, Office, görsel, ses veya video dosyanızı seçin; yapay zeka ile temiz Markdown’a dönüştürün.',
    'converter.dropTitle': 'Dosyanızı buraya sürükleyip bırakın',
    'converter.dropSubtitle': 'veya bilgisayarınızdan tek bir dosya seçin',
    'converter.maxSize': 'Maksimum boyut',
    'converter.changeFile': 'Değiştir',
    'converter.removeFile': 'Kaldır',
    'converter.advanced': 'Gelişmiş Seçenekler',
    'converter.modelLabel': 'Yapay Zeka Modeli',
    'converter.start': 'Dönüştürmeyi Başlat',
    'converter.uploading': 'Dosya Yükleniyor...',
    'converter.converting': 'Dönüştürülüyor...',
    'converter.cancel': 'İptal Et',
    'converter.cancelling': 'İptal Ediliyor...',
    'converter.uploaded': 'Yüklenen',
    'converter.speed': 'Hız',
    'converter.eta': 'Kalan',
    'converter.elapsed': 'Geçen',
    'converter.attempt': 'Deneme',
    'converter.duration': 'Süre',
    'converter.bitrate': 'Bitrate',
    'converter.aiLive': 'AI çıktısı akıyor',
    'converter.chars': 'karakter',
    'converter.words': 'kelime',
    'converter.editorPlaceholder': 'Dönüştürülen Markdown içeriği burada görünecek...',
    'converter.previewEmpty': 'Önizleme burada görünecek...',
    'converter.summarizeAction': 'Özetle',

    'progress.queued': 'Sırada bekleniyor...',
    'progress.preparing': 'Dosya hazırlanıyor...',
    'progress.officeConverting': 'Office belgesi PDF’e dönüştürülüyor...',
    'progress.mediaEncoding': 'FFmpeg ile ses işleniyor...',
    'progress.aiConverting': 'Yapay zeka ile metinleştiriliyor...',
    'progress.summarizing': 'Yapay zeka ile özetleniyor...',
    'progress.reconnecting': 'Bağlantı koptu, yeniden bağlanılıyor...',
    'progress.completed': 'Tamamlandı',
    'progress.failed': 'İşlem başarısız',
    'progress.cancelled': 'İşlem iptal edildi',

    'tabs.markdown': 'Markdown',
    'tabs.preview': 'Önizleme',
    'tabs.split': 'Bölünmüş',

    'actions.copy': 'Kopyala',
    'actions.downloadMd': '.md İndir',
    'actions.downloadPdf': '.pdf İndir',
    'actions.clear': 'Temizle',

    'summarizer.title': 'AI Metin Özetleyici',
    'summarizer.subtitle': 'Uzun metinleri veya Markdown belgelerini yapılandırılmış, akademik özetlere dönüştürün.',
    'summarizer.inputTitle': 'Kaynak Metin',
    'summarizer.outputTitle': 'Özet Çıktısı',
    'summarizer.inputPlaceholder': 'Özetlenecek metni buraya yapıştırın...',
    'summarizer.outputPlaceholder': 'Özet burada canlı olarak görünecek...',
    'summarizer.start': 'Özetle',
    'summarizer.summarizing': 'Özetleniyor...',

    'editor.title': 'MD → PDF Stüdyosu',
    'editor.subtitle': 'Markdown yazın, KaTeX matematik ve kod vurgulamasıyla canlı önizleyin ve A4 PDF olarak indirin.',
    'editor.markdownTitle': 'Markdown Editörü',
    'editor.previewTitle': 'Canlı Önizleme',
    'editor.placeholder': '# Başlık\n\nMarkdown içeriğinizi buraya yazın...\n\n## Matematik Örneği\n\n$$E = mc^2$$\n\n## Kod Örneği\n\n```ts\nconst greeting: string = "Merhaba Distilla";\nconsole.log(greeting);\n```',

    'toast.copied': 'Panoya kopyalandı',
    'toast.downloadStarted': 'İndirme başlatıldı',
    'toast.generatingTitle': 'Dosya adı üretiliyor...',
    'toast.generatingPdf': 'PDF oluşturuluyor...',
    'toast.pdfReady': 'PDF hazır ve indirildi',
    'toast.conversionComplete': 'Dönüştürme tamamlandı',
    'toast.conversionCancelled': 'İşlem iptal edildi',
    'toast.summaryComplete': 'Özetleme tamamlandı',
    'toast.summaryCancelled': 'Özetleme iptal edildi',
    'toast.unsupportedFormat': 'Desteklenmeyen dosya formatı',
    'toast.fileTooLarge': 'Dosya maksimum yükleme boyutunu aşıyor',
    'errors.badRequest': 'İstek anlaşılamadı. Sayfayı yenileyip tekrar deneyin.',
    'errors.emptyFile': 'Dosya boş.',
    'errors.emptyText': 'Metin boş.',
    'errors.fileTooLarge': 'Dosya maksimum yükleme boyutunu aşıyor.',
    'errors.noContent': 'İçerik boş.',
    'errors.noFile': 'Dosya alınamadı. Dosyayı yeniden seçin.',
    'errors.noModelConfigured': 'Bu işlem için sunucuda AI modeli yapılandırılmamış.',
    'errors.notFound': 'İstenen kayıt bulunamadı.',
    'errors.pdfFailed': 'PDF oluşturulamadı. Metniniz duruyor; tekrar deneyin veya .md olarak indirin.',
    'errors.serverError': 'Sunucuda bir hata oluştu. Tekrar deneyin.',
    'errors.unsupportedFormat': 'Desteklenmeyen dosya formatı.',
    'errors.uploadFailed': 'Dosya yüklenemedi. Tekrar deneyin.',
    'errors.aiRequestFailed': 'Yapay zeka servisi hata verdi veya ulaşılamıyor. Tekrar deneyin veya başka bir model seçin.',
    'errors.mediaDamaged': 'Ses veya video dosyası okunamadı. Dosya bozuk ya da desteklenmeyen biçimde olabilir.',
    'errors.noAudioTrack': 'Bu dosyada ses izi yok. Metne çevrilecek ses bulunamadı.',
    'errors.mediaTooLong': 'Kayıt, yapay zeka modeline gönderilemeyecek kadar uzun. Daha kısa parçalara bölün.',
    'errors.officeFailed': 'Belge açılamadı. Dosya bozuk ya da parola korumalı olabilir.',
    'errors.officeProtected': 'Belge parola korumalı. Parolayı kaldırıp tekrar yükleyin.',
    'errors.toolMissing': 'Sunucuda bu dosya türünü dönüştürecek araç kurulu değil.',
    'errors.aiInputTooLarge': 'Dosya, AI modeline gönderilemeyecek kadar büyük. Daha küçük bir dosya deneyin.',
    'errors.textTooLarge': 'Metin çok uzun. Daha kısa bir metin veya dosya deneyin.',
    'errors.modelNotAllowed': 'Seçilen model bu sunucuda kullanılamıyor',
    'errors.tooManyJobs': 'Aynı anda çok fazla işlem başlattınız. Birinin bitmesini bekleyin.',
    'errors.serverBusy': 'Sunucu şu anda yoğun. Biraz sonra tekrar deneyin.',
    'errors.unauthorized': 'Erişim anahtarı eksik veya geçersiz. Sayfayı yenileyip tekrar girin.',
    'errors.processTimeout': 'Dosyanın işlenmesi çok uzun sürdü ve durduruldu',
    'errors.aiTimeout': 'Yapay zeka servisi yanıt vermedi. Tekrar deneyin.',
    'errors.aiEmptyOutput': 'Yapay zeka boş yanıt döndürdü. Tekrar deneyin veya başka bir model seçin.',
    'errors.jobNotFound': 'İşlem artık sunucuda bulunmuyor. Yeniden başlatın.',
    'errors.connectionLost': 'Sunucu bağlantısı kurulamadı. İşleme geri dönmek için sayfayı yenileyin.',
    'warnings.aiLength': 'Metin eksik: model çıktı sınırına ulaştı, devamı üretilmedi.',
    'warnings.aiContentFilter': 'Metin eksik: yapay zeka servisi içerik filtresi nedeniyle durdu.',
    'warnings.aiInterrupted': 'Metin eksik olabilir: yapay zeka bağlantısı yanıt bitmeden kesildi.',
    'warnings.aiStalled': 'Metin eksik: yapay zeka servisi yanıtın ortasında durdu.',
    'auth.title': 'Erişim anahtarı gerekli',
    'auth.placeholder': 'API_TOKEN',
    'auth.submit': 'Giriş Yap',
    'auth.invalid': 'Erişim anahtarı geçersiz',
    'toast.noFile': 'Lütfen önce bir dosya seçin',
    'toast.emptyContent': 'İçerik boş',
    'toast.serverUnreachable': 'Sunucu bağlantısı kurulamadı',
    'toast.aiNotConfigured': 'Sunucuda OPENAI_API_KEY yapılandırılmamış',
    'toast.noModelConfigured': 'Bu işlem için .env dosyasında AI modeli yapılandırılmamış',
    'models.noneConfigured': 'Model tanımlanmamış (.env)',

    'theme.dark': 'Karanlık Tema',
    'theme.light': 'Aydınlık Tema',
  },
  en: {
    'app.tagline': 'AI Document & Media → Markdown',
    'nav.converter': 'Converter',
    'nav.summarizer': 'Summarizer',
    'nav.editor': 'MD → PDF',

    'converter.title': 'Convert File to Markdown',
    'converter.subtitle': 'Select a PDF, Office document, image, audio, or video file to distill into clean Markdown with AI.',
    'converter.dropTitle': 'Drag and drop your file here',
    'converter.dropSubtitle': 'or click to select a single file from your device',
    'converter.maxSize': 'Max size',
    'converter.changeFile': 'Change',
    'converter.removeFile': 'Remove',
    'converter.advanced': 'Advanced Options',
    'converter.modelLabel': 'AI Model',
    'converter.start': 'Start Conversion',
    'converter.uploading': 'Uploading File...',
    'converter.converting': 'Converting...',
    'converter.cancel': 'Cancel',
    'converter.cancelling': 'Cancelling...',
    'converter.uploaded': 'Uploaded',
    'converter.speed': 'Speed',
    'converter.eta': 'ETA',
    'converter.elapsed': 'Elapsed',
    'converter.attempt': 'Attempt',
    'converter.duration': 'Duration',
    'converter.bitrate': 'Bitrate',
    'converter.aiLive': 'Streaming AI output',
    'converter.chars': 'chars',
    'converter.words': 'words',
    'converter.editorPlaceholder': 'Converted Markdown content will appear here...',
    'converter.previewEmpty': 'Preview will appear here...',
    'converter.summarizeAction': 'Summarize',

    'progress.queued': 'Queued...',
    'progress.preparing': 'Preparing file...',
    'progress.officeConverting': 'Converting Office document to PDF...',
    'progress.mediaEncoding': 'Processing audio with FFmpeg...',
    'progress.aiConverting': 'Distilling content with AI...',
    'progress.summarizing': 'Summarizing with AI...',
    'progress.reconnecting': 'Connection lost, reconnecting...',
    'progress.completed': 'Completed',
    'progress.failed': 'Failed',
    'progress.cancelled': 'Cancelled',

    'tabs.markdown': 'Markdown',
    'tabs.preview': 'Preview',
    'tabs.split': 'Split View',

    'actions.copy': 'Copy',
    'actions.downloadMd': 'Download .md',
    'actions.downloadPdf': 'Download .pdf',
    'actions.clear': 'Clear',

    'summarizer.title': 'AI Text Summarizer',
    'summarizer.subtitle': 'Turn long texts or Markdown notes into crisp, structured summaries.',
    'summarizer.inputTitle': 'Source Text',
    'summarizer.outputTitle': 'Summary Output',
    'summarizer.inputPlaceholder': 'Paste text to summarize here...',
    'summarizer.outputPlaceholder': 'Your live summary will appear here...',
    'summarizer.start': 'Summarize',
    'summarizer.summarizing': 'Summarizing...',

    'editor.title': 'MD → PDF Studio',
    'editor.subtitle': 'Write Markdown with live KaTeX math and syntax highlighting, then export a clean A4 PDF.',
    'editor.markdownTitle': 'Markdown Editor',
    'editor.previewTitle': 'Live Preview',
    'editor.placeholder': '# Heading\n\nWrite your Markdown content here...\n\n## Math Example\n\n$$E = mc^2$$\n\n## Code Example\n\n```ts\nconst greeting: string = "Hello Distilla";\nconsole.log(greeting);\n```',

    'toast.copied': 'Copied to clipboard',
    'toast.downloadStarted': 'Download started',
    'toast.generatingTitle': 'Generating filename...',
    'toast.generatingPdf': 'Generating PDF...',
    'toast.pdfReady': 'PDF ready and downloaded',
    'toast.conversionComplete': 'Conversion complete',
    'toast.conversionCancelled': 'Operation cancelled',
    'toast.summaryComplete': 'Summarization complete',
    'toast.summaryCancelled': 'Summarization cancelled',
    'toast.unsupportedFormat': 'Unsupported file format',
    'toast.fileTooLarge': 'File exceeds maximum upload size',
    'errors.badRequest': 'The request was not understood. Reload the page and try again.',
    'errors.emptyFile': 'The file is empty.',
    'errors.emptyText': 'The text is empty.',
    'errors.fileTooLarge': 'The file exceeds the maximum upload size.',
    'errors.noContent': 'Content is empty.',
    'errors.noFile': 'No file was received. Select the file again.',
    'errors.noModelConfigured': 'No AI model is configured on the server for this action.',
    'errors.notFound': 'Not found.',
    'errors.pdfFailed': 'Could not create the PDF. Your text is still here; try again or download it as .md.',
    'errors.serverError': 'Something went wrong on the server. Try again.',
    'errors.unsupportedFormat': 'Unsupported file format.',
    'errors.uploadFailed': 'The upload failed. Try again.',
    'errors.aiRequestFailed': 'The AI service returned an error or cannot be reached. Try again or pick another model.',
    'errors.mediaDamaged': 'The audio or video file could not be read. It may be damaged or in an unsupported format.',
    'errors.noAudioTrack': 'This file has no audio track, so there is no speech to transcribe.',
    'errors.mediaTooLong': 'The recording is too long to send to the AI model. Split it into shorter parts.',
    'errors.officeFailed': 'The document could not be opened. It may be damaged or password-protected.',
    'errors.officeProtected': 'The document is password-protected. Remove the password and upload it again.',
    'errors.toolMissing': 'The server has no tool installed to convert this type of file.',
    'errors.aiInputTooLarge': 'The file is too large to send to the AI model. Try a smaller file.',
    'errors.textTooLarge': 'The text is too long. Try a shorter text or file.',
    'errors.modelNotAllowed': 'The selected model is not available on this server',
    'errors.tooManyJobs': 'You have too many jobs running. Wait for one to finish.',
    'errors.serverBusy': 'The server is busy. Try again shortly.',
    'errors.unauthorized': 'The access token is missing or invalid. Reload the page and enter it again.',
    'errors.processTimeout': 'Processing the file took too long and was stopped',
    'errors.aiTimeout': 'The AI service did not respond. Try again.',
    'errors.aiEmptyOutput': 'The AI returned an empty answer. Try again or pick another model.',
    'errors.jobNotFound': 'The job no longer exists on the server. Start it again.',
    'errors.connectionLost': 'Could not reach the server. Reload the page to return to the job.',
    'warnings.aiLength': 'Incomplete text: the model hit its output limit and stopped.',
    'warnings.aiContentFilter': 'Incomplete text: the AI service stopped because of its content filter.',
    'warnings.aiInterrupted': 'The text may be incomplete: the AI connection dropped before the answer ended.',
    'warnings.aiStalled': 'Incomplete text: the AI service went silent mid-answer.',
    'auth.title': 'Access token required',
    'auth.placeholder': 'API_TOKEN',
    'auth.submit': 'Sign In',
    'auth.invalid': 'Invalid access token',
    'toast.noFile': 'Please select a file first',
    'toast.emptyContent': 'Content is empty',
    'toast.serverUnreachable': 'Could not connect to server',
    'toast.aiNotConfigured': 'OPENAI_API_KEY is not configured on the server',
    'toast.noModelConfigured': 'No AI model is configured in .env for this action',
    'models.noneConfigured': 'No models configured (.env)',

    'theme.dark': 'Dark Theme',
    'theme.light': 'Light Theme',
  },
} as const;

export type TranslationKey = keyof (typeof translations)['tr'];

const STORAGE_KEY = 'distilla-lang';

function getInitialLang(): Lang {
  if (typeof localStorage !== 'undefined') {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === 'tr' || saved === 'en') return saved;
  }
  return 'tr';
}

class I18nStore {
  lang = $state<Lang>(getInitialLang());

  constructor() {
    if (typeof document !== 'undefined') {
      document.documentElement.lang = this.lang;
    }
  }

  setLang(next: Lang) {
    this.lang = next;
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(STORAGE_KEY, next);
    }
    if (typeof document !== 'undefined') {
      document.documentElement.lang = next;
    }
  }

  t(key: TranslationKey | string): string {
    const dict = translations[this.lang] as Record<string, string>;
    const fallback = translations.tr as Record<string, string>;
    return dict[key] ?? fallback[key] ?? key;
  }
}

export const i18n = new I18nStore();
