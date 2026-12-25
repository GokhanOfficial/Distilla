<h1 align="center">
  <img src="web/public/favicon.svg" width="72" alt="Distilla icon"><br>
  Distilla
</h1>

Distilla is a self-hosted web app for people who need to turn PDFs, Office documents, images, audio or video into editable Markdown, summarize long texts and export the result as an A4 PDF.

![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Rust](https://img.shields.io/badge/backend-Rust%20%2F%20Axum-orange.svg)
![Svelte](https://img.shields.io/badge/frontend-Svelte%205%20%2B%20TS-ff3e00.svg)

[Türkçe Dokümantasyon (README_TR.md)](README_TR.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/summary-dark-en.webp">
  <img src="docs/images/summary-light-en.webp" alt="Summarizer page with the source Markdown on the left and a finished summary on the right, showing a KaTeX formula and a cost table">
</picture>

- Converts documents, images, audio and video to Markdown through an OpenAI-compatible API
- Streams conversions and summaries live, and cancelling stops the work on the server
- Exports Markdown to A4 PDF with KaTeX math and syntax highlighting, without a CDN
- Ships as one Rust binary (Axum + Tokio) with an embedded Svelte 5 interface
- Turkish and English interface, dark and light theme

## Screenshots

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/converter-file-selected-en.webp" alt="Converter page with a PDF file selected, a model list and the Start Conversion button"><br>
      Pick a file and a model.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/conversion-result-en.webp" alt="Converted document as editable Markdown next to its rendered preview"><br>
      Edit the converted Markdown next to its preview.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/summary-streaming-en.webp" alt="Summarizer while the summary is still arriving, with a progress bar and a Cancel button"><br>
      The summary appears as it is generated.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/pdf-export-en.webp" alt="One A4 PDF page with headings, a formula, a table and a numbered list"><br>
      A page from the exported PDF.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/phone-converter-en.webp" alt="Converter page on a narrow phone screen with a file selected"><br>
      Converter on a phone.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/phone-summary-en.webp" alt="Finished summary on a narrow phone screen with copy and download buttons"><br>
      Summary on a phone.
    </td>
  </tr>
</table>

<sub>The screenshots show an invented document; a local stub stood in for the AI provider.</sub>

## Quick Start

### Prerequisites
- **Rust** (`cargo`) and **Node.js 20+** (for local builds)
- **OpenAI-compatible API key** (OpenAI, OpenRouter, Gemini proxy, etc.)
- **FFmpeg & FFprobe** (for video/audio conversion)
- **Chromium / Google Chrome** (for Markdown → PDF export)
- *(Optional)* **LibreOffice (`soffice`)** or Google Drive OAuth credentials (for Office → PDF conversion)

### Local Build & Run

```bash
cp .env.example .env
# Edit .env with your OPENAI_API_KEY and preferred models

# 1. Build frontend & copy offline PDF assets
cd web && npm install && npm run build && cd ..

# 2. Build and run the single Rust binary
cargo run --release
```

Open `http://localhost:3000`.

### Docker Compose

The prebuilt image (linux/amd64, linux/arm64) is published on Docker Hub: [`gokhanofficial/distilla`](https://hub.docker.com/r/gokhanofficial/distilla)

```bash
curl -fsSLO https://raw.githubusercontent.com/GokhanOfficial/Distilla/main/docker-compose.yml
curl -fsSL https://raw.githubusercontent.com/GokhanOfficial/Distilla/main/.env.example -o .env
# Edit .env with your OPENAI_API_KEY and preferred models
docker compose up -d
```

To update:

```bash
docker compose pull && docker compose up -d
```

To build the image from a local clone instead:

```bash
docker build -t gokhanofficial/distilla:latest .
```

The final Docker image contains **only** the compiled Rust binary plus Chromium, FFmpeg, LibreOffice, and Noto fonts — no Node.js runtime in production.

## Environment Variables

See [`.env.example`](.env.example) for all options, including `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `CONVERT_MODELS`, `CONVERT_DEFAULT_MODEL`, `SUMMARIZE_MODELS`, `SUMMARIZE_DEFAULT_MODEL`, `FILENAME_MODEL`, `PDF_INPUT_MODE`, `AI_IDLE_TIMEOUT_SECS`, `MAX_UPLOAD_SIZE_MB`, `AI_MAX_INPUT_MB`, `TEXT_MAX_INPUT_MB`, `MEDIA_*`, `LIBREOFFICE_PATH`, `OFFICE_TIMEOUT_SECS`, `CHROMIUM_PATH`, `PDF_MAX_CONCURRENCY`, and `HEAVY_MAX_CONCURRENCY`.

### Exposing the server

Without further settings anyone who can reach the server can use your AI key. Before publishing it:

- Set `API_TOKEN`. API clients then send `Authorization: Bearer <token>`; the web UI asks for the token once and keeps it in an HttpOnly cookie. `/api/health` stays open for health checks.
- `MAX_ACTIVE_JOBS` and `MAX_JOBS_PER_IP` cap concurrent work. Behind Cloudflare or several proxies, see `CLIENT_IP_HEADER`.
- Clients can only choose models listed in `CONVERT_MODELS` / `SUMMARIZE_MODELS`.
- `CORS_ORIGIN` is unset by default: other websites cannot read the API from a browser.

## Features in detail

- **Single-File, Single-Step Streaming Pipeline:** Select a file locally, then upload with real-time progress (speed & ETA) directly to an isolated non-public temp directory. No fragile pre-upload cache, no orphan files — temporary directories are unconditionally cleaned up via RAII (`Drop`) on completion, error, or cancellation.
- **Broad Format Support:**
  - **Documents:** PDF, TXT, Markdown (`.md`)
  - **Office:** DOCX, DOC, PPTX, PPT, XLSX, XLS *(LibreOffice headless primary; optional Google Drive API fallback)*
  - **Images:** PNG, JPG/JPEG, WebP, GIF
  - **Audio:** MP3, WAV, OGG, M4A, AAC, OPUS, FLAC, OGA, WebM Audio
  - **Video:** MP4, MOV, AVI, MKV, WebM, 3GP, M4V, MPEG/MPG, WMV, FLV *(audio extracted and encoded via FFmpeg)*
- **Smart FFmpeg Media Compression:** Native MP3/WAV/OGG under 100 MB bypass FFmpeg completely. Videos and oversized audio files are automatically encoded to MP3 with dynamic bitrate calculation (32–320 kbps targeting 95 MB) and real-time progress + process-group cancellation.
- **Real-Time SSE Streaming & True Cancellation:** Live Server-Sent Events stream FFmpeg progress and AI Markdown deltas to the UI; cancelling aborts both child processes and the upstream OpenAI HTTP stream immediately.
- **AI Summarizer:** Turn notes or converted Markdown into structured summaries with live preview, cancellation, and auto-generated filenames.
- **MD → PDF Studio:** Split Markdown editor with synchronized scrolling, XSS-safe DOMPurify preview, AST-level KaTeX math (never corrupts code blocks), offline local KaTeX & Highlight.js assets, proper multi-page A4 margins, concurrency limiting, and UTF-16 PDF metadata.
- **Dynamic Configuration:** Separate `.env`-driven model lists for Converter (`CONVERT_MODELS`) and Summarizer (`SUMMARIZE_MODELS`) with zero hardcoded models, full **TR / EN** localization, and **Dark / Light** theme support.

## Development

```bash
cd web && npm ci && npm run check && npm test && npm run build && cd ..
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

CI runs the same checks on every pull request and before every image build.

## License

MIT — see [LICENSE](LICENSE).
