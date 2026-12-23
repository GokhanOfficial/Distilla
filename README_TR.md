# Distilla

![Lisans](https://img.shields.io/badge/license-MIT-blue.svg)
![Rust](https://img.shields.io/badge/backend-Rust%20%2F%20Axum-orange.svg)
![Svelte](https://img.shields.io/badge/frontend-Svelte%205%20%2B%20TS-ff3e00.svg)

[English Documentation (README.md)](README.md)

**Distilla**; **PDF, Office belgeleri, görseller, ses ve video** dosyalarını yapay zeka ile temiz, düzenlenebilir **Markdown** formatına dönüştüren, uzun metinleri canlı akışla (streaming) özetleyen ve çevrimdışı KaTeX matematik + sözdizimi vurgulamasıyla **A4 PDF** üreten yüksek verimli bir web uygulamasıdır.

Minimum RAM tüketimi ve anında açılış için **tek derlenmiş Rust binary'si** (Axum + Tokio) içine gömülü **Virtual-DOM'suz Svelte 5** arayüzü ile geliştirilmiştir.

## Özellikler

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

## Hızlı Başlangıç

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

### Sunucuyu dışarı açmak

Ek ayar yapılmazsa sunucuya erişebilen herkes AI anahtarınızı kullanabilir. Yayına almadan önce:

- `API_TOKEN` tanımlayın. API istemcileri `Authorization: Bearer <token>` gönderir; web arayüzü anahtarı bir kez sorar ve HttpOnly çerezde saklar. `/api/health` sağlık kontrolleri için açık kalır.
- `MAX_ACTIVE_JOBS` ve `MAX_JOBS_PER_IP` eşzamanlı iş sayısını sınırlar. Cloudflare veya birden fazla proxy arkasında `CLIENT_IP_HEADER` ayarına bakın.
- İstemciler yalnızca `CONVERT_MODELS` / `SUMMARIZE_MODELS` içindeki modelleri seçebilir.
- `CORS_ORIGIN` varsayılan olarak boştur: başka siteler API'yi tarayıcıdan okuyamaz.

Tüm ayarlar için [`.env.example`](.env.example) dosyasına bakın.

## Geliştirme

```bash
cd web && npm ci && npm run check && npm test && npm run build && cd ..
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

CI aynı kontrolleri her pull request'te ve her imaj derlemesinden önce çalıştırır.

## Lisans

MIT — detaylar için [LICENSE](LICENSE) dosyasına bakın.
