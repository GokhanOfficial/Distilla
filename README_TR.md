<h1 align="center">
  <img src="web/public/favicon.svg" width="72" alt="Distilla icon"><br>
  Distilla
</h1>

Distilla; PDF, Office belgesi, görsel, ses veya video dosyalarını düzenlenebilir Markdown’a çevirmek, uzun metinleri özetlemek ve sonucu A4 PDF olarak almak isteyenler için kendi sunucunuzda çalışan bir web uygulamasıdır.

![Lisans](https://img.shields.io/badge/license-MIT-blue.svg)
![Rust](https://img.shields.io/badge/backend-Rust%20%2F%20Axum-orange.svg)
![Svelte](https://img.shields.io/badge/frontend-Svelte%205%20%2B%20TS-ff3e00.svg)

[English Documentation (README.md)](README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/summary-dark-tr.webp">
  <img src="docs/images/summary-light-tr.webp" alt="Özetleyici sayfası: solda kaynak Markdown, sağda KaTeX formülü ve maliyet tablosu içeren tamamlanmış özet">
</picture>

- Belge, görsel, ses ve videoyu OpenAI uyumlu bir API ile Markdown’a dönüştürür
- Dönüştürme ve özetleri canlı akıtır; iptal, sunucudaki işi de durdurur
- Markdown’ı KaTeX matematik ve kod vurgulamasıyla, CDN kullanmadan A4 PDF’e aktarır
- Svelte 5 arayüzü gömülü tek bir Rust binary’si (Axum + Tokio) olarak çalışır
- Türkçe ve İngilizce arayüz, karanlık ve aydınlık tema

## Ekran Görüntüleri

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/converter-file-selected-tr.webp" alt="Metinleştirici sayfası: seçilmiş bir PDF, model listesi ve Dönüştürmeyi Başlat düğmesi"><br>
      Dosyayı ve modeli seçin.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/conversion-result-tr.webp" alt="Dönüştürülen belgenin düzenlenebilir Markdown’ı ve yanında önizlemesi"><br>
      Markdown’ı önizlemesinin yanında düzenleyin.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/summary-streaming-tr.webp" alt="Özet henüz gelirken Özetleyici: ilerleme çubuğu ve İptal Et düğmesi"><br>
      Özet üretildikçe ekrana gelir.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/pdf-export-tr.webp" alt="Başlıklar, formül, tablo ve numaralı liste içeren tek bir A4 PDF sayfası"><br>
      Dışa aktarılan PDF’ten bir sayfa.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/phone-converter-tr.webp" alt="Dar telefon ekranında dosya seçilmiş Metinleştirici sayfası"><br>
      Telefonda Metinleştirici.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/phone-summary-tr.webp" alt="Dar telefon ekranında kopyalama ve indirme düğmeleriyle tamamlanmış özet"><br>
      Telefonda özet.
    </td>
  </tr>
</table>

<sub>Görüntülerdeki belge kurgudur; yapay zeka sağlayıcısının yerine yerel bir taklit sunucu kullanılmıştır.</sub>

## Hızlı Başlangıç

### Gereksinimler
- **Rust** (`cargo`) ve **Node.js 20+** (yerel derleme için)
- **OpenAI uyumlu API anahtarı** (OpenAI, OpenRouter, Gemini proxy vb.)
- **FFmpeg ve FFprobe** (video/ses dönüştürme için)
- **Chromium / Google Chrome** (Markdown → PDF için)
- *(İsteğe bağlı)* **LibreOffice (`soffice`)** veya Google Drive OAuth bilgileri (Office → PDF dönüştürme için)

### Yerel Derleme ve Çalıştırma

```bash
cp .env.example .env
# .env dosyasına OPENAI_API_KEY ve modellerinizi girin

# 1. Frontend'i derleyin ve çevrimdışı PDF assetlerini hazırlayın
cd web && npm install && npm run build && cd ..

# 2. Tek Rust binary'sini derleyip çalıştırın
cargo run --release
```

Tarayıcıda `http://localhost:3000` adresini açın.

### Docker Compose

Hazır imaj (linux/amd64, linux/arm64) Docker Hub'da yayınlanır: [`gokhanofficial/distilla`](https://hub.docker.com/r/gokhanofficial/distilla)

```bash
curl -fsSLO https://raw.githubusercontent.com/GokhanOfficial/Distilla/main/docker-compose.yml
curl -fsSL https://raw.githubusercontent.com/GokhanOfficial/Distilla/main/.env.example -o .env
# .env dosyasına OPENAI_API_KEY ve modellerinizi girin
docker compose up -d
```

Güncellemek için:

```bash
docker compose pull && docker compose up -d
```

İmajı yerel klondan derlemek isterseniz:

```bash
docker build -t gokhanofficial/distilla:latest .
```

Final Docker imajında Node.js runtime'ı yer almaz; yalnızca derlenmiş Rust binary'si ile Chromium, FFmpeg, LibreOffice ve Noto fontları bulunur.

## Ortam Değişkenleri

`OPENAI_API_KEY`, `OPENAI_BASE_URL`, `CONVERT_MODELS`, `CONVERT_DEFAULT_MODEL`, `SUMMARIZE_MODELS`, `SUMMARIZE_DEFAULT_MODEL`, `FILENAME_MODEL`, `PDF_INPUT_MODE`, `AI_IDLE_TIMEOUT_SECS`, `MAX_UPLOAD_SIZE_MB`, `AI_MAX_INPUT_MB`, `TEXT_MAX_INPUT_MB`, `MEDIA_*`, `LIBREOFFICE_PATH`, `OFFICE_TIMEOUT_SECS`, `CHROMIUM_PATH`, `PDF_MAX_CONCURRENCY` ve `HEAVY_MAX_CONCURRENCY` dahil tüm ayarlar için [`.env.example`](.env.example) dosyasına bakın.

### Sunucuyu dışarı açmak

Ek ayar yapılmazsa sunucuya erişebilen herkes AI anahtarınızı kullanabilir. Yayına almadan önce:

- `API_TOKEN` tanımlayın. API istemcileri `Authorization: Bearer <token>` gönderir; web arayüzü anahtarı bir kez sorar ve HttpOnly çerezde saklar. `/api/health` sağlık kontrolleri için açık kalır.
- `MAX_ACTIVE_JOBS` ve `MAX_JOBS_PER_IP` eşzamanlı iş sayısını sınırlar. Cloudflare veya birden fazla proxy arkasında `CLIENT_IP_HEADER` ayarına bakın.
- İstemciler yalnızca `CONVERT_MODELS` / `SUMMARIZE_MODELS` içindeki modelleri seçebilir.
- `CORS_ORIGIN` varsayılan olarak boştur: başka siteler API'yi tarayıcıdan okuyamaz.

## Özelliklerin ayrıntısı

- **Tek Dosya, Tek Aşamalı Streaming Akışı:** Dosya yerel olarak seçilir; "Dönüştürmeyi Başlat" ile canlı hız/ETA takibi eşliğinde sunucudaki public olmayan izole geçici klasöre stream edilir. Kırılgan ön-yükleme önbelleği yoktur; geçici dosyalar işlem bitiminde, hatada veya iptalde RAII (`Drop`) ile kesin olarak silinir.
- **Geniş Format Desteği:**
  - **Belgeler:** PDF, TXT, Markdown (`.md`)
  - **Office:** DOCX, DOC, PPTX, PPT, XLSX, XLS *(Birincil: LibreOffice headless; isteğe bağlı Google Drive API yedeği)*
  - **Görseller:** PNG, JPG/JPEG, WebP, GIF
  - **Ses:** MP3, WAV, OGG, M4A, AAC, OPUS, FLAC, OGA, WebM Audio
  - **Video:** MP4, MOV, AVI, MKV, WebM, 3GP, M4V, MPEG/MPG, WMV, FLV *(FFmpeg ile ses çıkarılıp MP3'e dönüştürülür)*
- **Akıllı FFmpeg Medya Sıkıştırma:** 100 MB altındaki native MP3/WAV/OGG dosyaları FFmpeg gerektirmeden doğrudan işlenir. Video ve 100 MB üzeri ses dosyaları dinamik bitrate hesabıyla (32–320 kbps, hedef 95 MB) MP3'e kodlanır.
- **Gerçek Zamanlı SSE Akışı ve Gerçek İptal:** FFmpeg ilerlemesi ve AI Markdown çıktısı Server-Sent Events ile anlık akar. İptal edildiğinde hem alt süreçler (FFmpeg/LibreOffice) hem de OpenAI HTTP akışı anında durdurulur.
- **AI Özetleyici:** Metinleri veya dönüştürülen belgeleri canlı önizlemeyle özetler, otomatik açıklayıcı dosya adı üretir.
- **MD → PDF Stüdyosu:** Çift yönlü senkronize kaydırmalı editör, DOMPurify XSS korumalı önizleme, kod bloklarını asla bozmayan AST tabanlı KaTeX matematik desteği, dış CDN'siz yerel assetler, gerçek çok sayfalı A4 kenar boşlukları ve UTF-16 PDF metadata.
- **Dinamik Yapılandırma:** Kod içine gömülü model olmadan `.env` üzerinden ayrı Dönüştürücü (`CONVERT_MODELS`) ve Özetleyici (`SUMMARIZE_MODELS`) model listeleri, eksiksiz **TR / EN** dil desteği ve **Karanlık / Aydınlık** tema.

## Geliştirme

```bash
cd web && npm ci && npm run check && npm test && npm run build && cd ..
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

CI aynı kontrolleri her pull request'te ve her imaj derlemesinden önce çalıştırır.

## Lisans

MIT — detaylar için [LICENSE](LICENSE) dosyasına bakın.
