use crate::config::{OpenAiConfig, PdfInputMode};
use crate::error::KeyedError;
use crate::prompts::{
    clean_ai_filename, clean_markdown_fence, sanitize_filename, DOCUMENT_PROMPT, FILENAME_PROMPT,
    MEDIA_PROMPT, SUMMARIZE_PROMPT,
};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// Binary payload for the AI request. `File` is streamed from disk and base64-encoded
/// on the fly, so memory stays O(chunk) regardless of file size.
#[derive(Debug)]
pub enum BinarySource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug)]
pub enum PreparedInput {
    Text {
        content: String,
        filename: String,
    },
    Image {
        source: BinarySource,
        mime: String,
    },
    Pdf {
        source: BinarySource,
        filename: String,
    },
    Audio {
        source: BinarySource,
        format: String,
    },
}

/// Why the model's answer is (or may be) cut short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incomplete {
    /// `finish_reason: length`: the output token limit was reached.
    Length,
    /// `finish_reason: content_filter`.
    ContentFilter,
    /// The stream broke off without `[DONE]` or a finish reason.
    Interrupted,
    /// The API went silent mid-answer.
    Stalled,
}

impl Incomplete {
    /// i18n key shown next to the partial result.
    pub fn warning_key(self) -> &'static str {
        match self {
            Self::Length => "warnings.aiLength",
            Self::ContentFilter => "warnings.aiContentFilter",
            Self::Interrupted => "warnings.aiInterrupted",
            Self::Stalled => "warnings.aiStalled",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct AiOutput {
    pub text: String,
    /// `Some` if `text` is only part of the answer.
    pub incomplete: Option<Incomplete>,
}

/// Raw bytes per base64 chunk; a multiple of 3 so no padding appears mid-stream.
const B64_CHUNK_RAW: usize = 3 * 64 * 1024;

#[derive(Clone)]
pub struct OpenAiService {
    client: Client,
    config: OpenAiConfig,
}

impl OpenAiService {
    pub fn new(config: OpenAiConfig) -> Self {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client");
        Self { client, config }
    }

    pub fn is_configured(&self) -> bool {
        !self.config.api_key.trim().is_empty()
    }

    pub async fn stream_convert<F, Fut>(
        &self,
        input: PreparedInput,
        model: &str,
        cancel_token: CancellationToken,
        on_chunk: F,
    ) -> Result<AiOutput>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        // The binary data is never put into the JSON tree: a unique token marks its
        // place, and the request body is streamed as prefix + base64(file) + suffix.
        let token = format!("__distilla_bin_{}__", uuid::Uuid::new_v4().simple());
        let mut binary: Option<BinarySource> = None;

        let (content_parts, is_media) = match input {
            PreparedInput::Text { content, filename } => (
                vec![json!({
                    "type": "text",
                    "text": format!(
                        "{}\n\n---\nDosya: {}\n---\n{}",
                        DOCUMENT_PROMPT, filename, content
                    )
                })],
                false,
            ),
            PreparedInput::Image { source, mime } => {
                binary = Some(source);
                let url = format!("data:{};base64,{}", mime, token);
                (
                    vec![
                        json!({ "type": "image_url", "image_url": { "url": url } }),
                        json!({ "type": "text", "text": DOCUMENT_PROMPT }),
                    ],
                    false,
                )
            }
            PreparedInput::Pdf { source, filename } => {
                binary = Some(source);
                let data_uri = format!("data:application/pdf;base64,{}", token);
                let pdf_part = match self.config.pdf_input_mode {
                    PdfInputMode::File => json!({
                        "type": "file",
                        "file": { "filename": filename, "file_data": data_uri }
                    }),
                    PdfInputMode::ImageUrl => {
                        json!({ "type": "image_url", "image_url": { "url": data_uri } })
                    }
                };
                (
                    vec![pdf_part, json!({ "type": "text", "text": DOCUMENT_PROMPT })],
                    false,
                )
            }
            PreparedInput::Audio { source, format } => {
                binary = Some(source);
                (
                    vec![
                        json!({
                            "type": "input_audio",
                            "input_audio": { "data": token, "format": format }
                        }),
                        json!({ "type": "text", "text": MEDIA_PROMPT }),
                    ],
                    true,
                )
            }
        };

        let mut payload = json!({
            "model": model,
            "messages": [{ "role": "user", "content": null }],
            "stream": true,
            "temperature": if is_media { 0.15 } else { 0.1 },
            "top_p": 0.95
        });
        set_value(
            &mut payload,
            "/messages/0/content",
            Value::Array(content_parts),
        );

        let json_bytes = serde_json::to_vec(&payload).context("Failed to serialize AI request")?;
        drop(payload);

        let (body, content_length) = match binary {
            None => {
                let len = json_bytes.len() as u64;
                (reqwest::Body::from(json_bytes), len)
            }
            Some(source) => build_streamed_body(json_bytes, token.as_bytes(), source).await?,
        };

        self.stream_chat_completion(body, content_length, cancel_token, on_chunk)
            .await
    }

    pub async fn stream_summarize<F, Fut>(
        &self,
        markdown: &str,
        model: &str,
        cancel_token: CancellationToken,
        on_chunk: F,
    ) -> Result<AiOutput>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        let payload = json!({
            "model": model,
            "messages": [
                {
                    "role": "user",
                    "content": format!("{}\n\n{}", SUMMARIZE_PROMPT, markdown)
                }
            ],
            "stream": true,
            "temperature": 0.3,
            "top_p": 0.95
        });
        let json_bytes = serde_json::to_vec(&payload).context("Failed to serialize AI request")?;
        drop(payload);
        let len = json_bytes.len() as u64;

        self.stream_chat_completion(reqwest::Body::from(json_bytes), len, cancel_token, on_chunk)
            .await
    }

    pub async fn generate_filename(
        &self,
        markdown: &str,
        model_override: Option<&str>,
    ) -> Result<String> {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        let model = self
            .config
            .filename_model
            .as_deref()
            .or(model_override)
            .or(self.config.default_summarize_model.as_deref())
            .or(self.config.default_convert_model.as_deref())
            .ok_or_else(|| anyhow!("No AI model configured for filename generation"))?;

        let sample = sample_markdown(markdown, 4000);
        let prompt = format!("{}\n{}\n\nDosya adı:", FILENAME_PROMPT, sample);

        let payload = json!({
            "model": model,
            "messages": [
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "temperature": 0.3,
            // Reasoning models spend tokens on thinking; keep room for the answer.
            "max_tokens": 8192,
            "reasoning_effort": "low",
            "top_p": 0.8
        });

        let url = format!("{}/chat/completions", self.config.base_url);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.config.api_key)
            .timeout(Duration::from_secs(30))
            .json(&payload)
            .send()
            .await
            .context("Failed to reach AI API for filename generation")?;

        let status = response.status();
        let body: Value = response
            .json()
            .await
            .context("Invalid JSON response from AI API")?;

        if !status.is_success() {
            let msg = extract_api_error(&body).unwrap_or_else(|| format!("HTTP {}", status));
            return Err(anyhow!("AI API error: {}", msg));
        }

        let finish_reason = body
            .pointer("/choices/0/finish_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let text = body
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if text.trim().is_empty() {
            return Err(anyhow!(
                "AI returned empty filename (finish_reason: {})",
                finish_reason
            ));
        }

        let name = sanitize_filename(&clean_ai_filename(text));
        if name == "document" {
            return Err(anyhow!(
                "AI filename unusable after sanitizing (finish_reason: {}, raw: {:?})",
                finish_reason,
                text.chars().take(80).collect::<String>()
            ));
        }
        Ok(name)
    }

    async fn stream_chat_completion<F, Fut>(
        &self,
        body: reqwest::Body,
        content_length: u64,
        cancel_token: CancellationToken,
        mut on_chunk: F,
    ) -> Result<AiOutput>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        let url = format!("{}/chat/completions", self.config.base_url);
        let idle_timeout = self.config.idle_timeout;

        let send_fut = self
            .client
            .post(&url)
            .bearer_auth(&self.config.api_key)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            // Explicit length: some proxies reject chunked uploads.
            .header("Content-Length", content_length)
            .body(body)
            .send();

        let response = tokio::select! {
            _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
            res = tokio::time::timeout(idle_timeout, send_fut) => res
                .map_err(|_| ai_timeout(idle_timeout))?
                .map_err(|err| ai_failed(format!("Failed to connect to AI API: {err}")))?,
        };

        let status = response.status();
        if !status.is_success() {
            let text = tokio::time::timeout(Duration::from_secs(30), response.text())
                .await
                .map(|body| body.unwrap_or_default())
                .unwrap_or_default();
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| extract_api_error(&v))
                .unwrap_or_else(|| {
                    if text.is_empty() {
                        format!("HTTP {}", status)
                    } else {
                        text.chars().take(300).collect()
                    }
                });
            return Err(ai_failed(format!(
                "AI API error ({}): {}",
                status.as_u16(),
                detail
            )));
        }

        let mut stream = response.bytes_stream();
        let mut parser = StreamParser::default();
        let mut broke_off = None;

        while !parser.done {
            let next_chunk = tokio::select! {
                _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
                item = tokio::time::timeout(idle_timeout, stream.next()) => item,
            };
            let deltas = match next_chunk {
                Ok(Some(Ok(bytes))) => parser.push(&bytes)?,
                Ok(None) => {
                    let deltas = parser.finish()?;
                    parser.done = true;
                    deltas
                }
                // A lost connection must not throw away what was already received.
                Ok(Some(Err(err))) if parser.has_text() => {
                    tracing::warn!("AI stream broke off: {}", err);
                    broke_off = Some(Incomplete::Interrupted);
                    break;
                }
                Err(_) if parser.has_text() => {
                    tracing::warn!("AI stream silent for {} s", idle_timeout.as_secs());
                    broke_off = Some(Incomplete::Stalled);
                    break;
                }
                Ok(Some(Err(err))) => {
                    return Err(ai_failed(format!("AI stream read error: {err}")))
                }
                Err(_) => return Err(ai_timeout(idle_timeout)),
            };
            for delta in deltas {
                on_chunk(delta).await;
            }
            if let Some(err) = parser.error.take() {
                return Err(err);
            }
        }

        parser.into_output(broke_off)
    }
}

fn ai_timeout(limit: Duration) -> anyhow::Error {
    KeyedError::new(
        "errors.aiTimeout",
        format!("AI API sent no data for {} s", limit.as_secs()),
    )
    .into()
}

/// The provider refused, broke or could not be reached; `detail` goes to the log.
fn ai_failed(detail: String) -> anyhow::Error {
    KeyedError::new("errors.aiRequestFailed", detail).into()
}

/// Incremental parser for a chat-completions SSE stream.
#[derive(Default)]
struct StreamParser {
    buffer: Vec<u8>,
    text: String,
    finish_reason: Option<String>,
    /// `[DONE]` was seen (or the stream was read to its end).
    done: bool,
    done_marker: bool,
    saw_event: bool,
    /// An error event that followed text in the same network chunk; the text goes out first.
    error: Option<anyhow::Error>,
    /// Non-SSE lines, kept until the first event: the whole response is plain JSON if a
    /// proxy ignored `stream: true`.
    plain: Vec<u8>,
}

impl StreamParser {
    fn has_text(&self) -> bool {
        !self.text.trim().is_empty()
    }

    /// Consumes a network chunk and returns the text deltas it completed.
    fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        self.buffer.extend_from_slice(bytes);
        let mut deltas = Vec::new();
        while let Some(newline_pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=newline_pos).collect();
            match self.line(&line) {
                Ok(delta) => deltas.extend(delta),
                Err(err) if deltas.is_empty() => return Err(err),
                Err(err) => {
                    self.error = Some(err);
                    break;
                }
            }
            if self.done {
                break;
            }
        }
        Ok(deltas)
    }

    /// Call at end of stream: handles an unterminated last line and plain JSON responses.
    fn finish(&mut self) -> Result<Vec<String>> {
        let rest = std::mem::take(&mut self.buffer);
        let mut deltas: Vec<String> = self.line(&rest)?.into_iter().collect();
        if !self.saw_event {
            let plain = std::mem::take(&mut self.plain);
            if let Ok(parsed) = serde_json::from_slice::<Value>(&plain) {
                deltas.extend(self.completion(&parsed, "/choices/0/message/content")?);
                // The response is a single document, so it cannot have broken off.
                self.done_marker = true;
            }
        }
        Ok(deltas)
    }

    fn line(&mut self, raw: &[u8]) -> Result<Option<String>> {
        let line = String::from_utf8_lossy(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            return Ok(None);
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            if !self.saw_event {
                self.plain.extend_from_slice(raw);
            }
            return Ok(None);
        };
        self.saw_event = true;
        self.plain = Vec::new();
        let data = data.trim();
        if data == "[DONE]" {
            self.done = true;
            self.done_marker = true;
            return Ok(None);
        }
        match serde_json::from_str::<Value>(data) {
            Ok(parsed) => self.completion(&parsed, "/choices/0/delta/content"),
            Err(_) => Ok(None),
        }
    }

    fn completion(&mut self, parsed: &Value, content_ptr: &str) -> Result<Option<String>> {
        if let Some(err) = extract_api_error(parsed) {
            return Err(ai_failed(format!("AI API error: {}", err)));
        }
        if let Some(reason) = parsed
            .pointer("/choices/0/finish_reason")
            .and_then(|v| v.as_str())
            .filter(|r| !r.is_empty())
        {
            self.finish_reason = Some(reason.to_string());
        }
        let delta = parsed
            .pointer(content_ptr)
            .and_then(|v| v.as_str())
            .filter(|d| !d.is_empty());
        if let Some(delta) = delta {
            self.text.push_str(delta);
        }
        Ok(delta.map(str::to_string))
    }

    /// `broke_off` is set when reading stopped before the end of the stream.
    fn into_output(self, broke_off: Option<Incomplete>) -> Result<AiOutput> {
        let incomplete = match self.finish_reason.as_deref() {
            Some(r) if r.eq_ignore_ascii_case("length") || r.eq_ignore_ascii_case("max_tokens") => {
                Some(Incomplete::Length)
            }
            Some(r) if r.eq_ignore_ascii_case("content_filter") => Some(Incomplete::ContentFilter),
            // The model finished; only the (optional) `[DONE]` got lost.
            Some(_) => None,
            None if self.done_marker => None,
            None => Some(broke_off.unwrap_or(Incomplete::Interrupted)),
        };

        let text = clean_markdown_fence(&self.text);
        if text.is_empty() {
            return Err(KeyedError::new(
                "errors.aiEmptyOutput",
                format!(
                    "AI returned no text (finish_reason: {})",
                    self.finish_reason.as_deref().unwrap_or("none")
                ),
            )
            .into());
        }
        Ok(AiOutput { text, incomplete })
    }
}

/// Splits the serialized JSON at `token` and returns a body that streams
/// `prefix + base64(source) + suffix`, plus its exact length.
async fn build_streamed_body(
    json_bytes: Vec<u8>,
    token: &[u8],
    source: BinarySource,
) -> Result<(reqwest::Body, u64)> {
    let pos = find_subslice(&json_bytes, token)
        .ok_or_else(|| anyhow!("internal: binary placeholder missing from AI request"))?;
    let prefix = bytes::Bytes::copy_from_slice(&json_bytes[..pos]);
    let suffix = bytes::Bytes::copy_from_slice(&json_bytes[pos + token.len()..]);
    drop(json_bytes);

    let raw_len = match &source {
        BinarySource::File(path) => tokio::fs::metadata(path)
            .await
            .with_context(|| format!("Failed to stat {}", path.display()))?
            .len(),
        BinarySource::Bytes(b) => b.len() as u64,
    };
    let total = prefix.len() as u64 + base64_len(raw_len) + suffix.len() as u64;

    let middle: futures_util::stream::BoxStream<'static, std::io::Result<bytes::Bytes>> =
        match source {
            BinarySource::Bytes(b) => {
                let encoded = BASE64.encode(&b);
                drop(b);
                futures_util::stream::once(async move { Ok(bytes::Bytes::from(encoded)) }).boxed()
            }
            BinarySource::File(path) => {
                let file = tokio::fs::File::open(&path)
                    .await
                    .with_context(|| format!("Failed to open {}", path.display()))?;
                base64_file_stream(file, raw_len).boxed()
            }
        };

    let stream = futures_util::stream::once(async move { Ok(prefix) })
        .chain(middle)
        .chain(futures_util::stream::once(async move { Ok(suffix) }));
    Ok((reqwest::Body::wrap_stream(stream), total))
}

/// Reads `file` in B64_CHUNK_RAW blocks and yields base64 text. Fails if the file
/// length differs from `expected_len` (the declared Content-Length would be wrong).
fn base64_file_stream(
    file: tokio::fs::File,
    expected_len: u64,
) -> impl futures_util::Stream<Item = std::io::Result<bytes::Bytes>> + Send + 'static {
    futures_util::stream::try_unfold(
        (file, 0u64, false),
        move |(mut file, read, done)| async move {
            if done {
                return Ok(None);
            }
            let mut buf = vec![0u8; B64_CHUNK_RAW];
            let mut filled = 0;
            while filled < buf.len() {
                let n = file.read(&mut buf[filled..]).await?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            let read = read + filled as u64;
            let eof = filled < buf.len();
            if eof && read != expected_len {
                return Err(std::io::Error::other(format!(
                    "file size changed while streaming ({} != {})",
                    read, expected_len
                )));
            }
            if filled == 0 {
                return Ok(None);
            }
            let encoded = BASE64.encode(&buf[..filled]);
            Ok(Some((bytes::Bytes::from(encoded), (file, read, eof))))
        },
    )
}

fn base64_len(raw: u64) -> u64 {
    raw.div_ceil(3) * 4
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Replaces the value at JSON pointer `ptr` by move (no clone).
fn set_value(target: &mut Value, ptr: &str, value: Value) {
    if let Some(slot) = target.pointer_mut(ptr) {
        *slot = value;
    }
}

fn extract_api_error(val: &Value) -> Option<String> {
    val.pointer("/error/message")
        .and_then(|v| v.as_str())
        .or_else(|| val.pointer("/error").and_then(|v| v.as_str()))
        .or_else(|| val.pointer("/detail").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
}

fn sample_markdown(markdown: &str, edge_chars: usize) -> String {
    let total = markdown.chars().count();
    if total <= edge_chars * 2 {
        return markdown.to_string();
    }
    let first: String = markdown.chars().take(edge_chars).collect();
    let last: String = markdown.chars().skip(total - edge_chars).collect();
    format!("{}\n\n[...]\n\n{}", first, last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::error_key;
    use tokio::io::AsyncWriteExt;

    fn delta(text: &str) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":text}}]})
        )
    }

    fn finish(reason: &str) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{},"finish_reason":reason}]})
        )
    }

    /// Runs a summarization against a local server that sends `body` and then either
    /// closes the connection or (`hang`) keeps it open without sending anything.
    async fn summarize_against(
        body: String,
        declared_len: Option<usize>,
        hang: bool,
    ) -> (Result<AiOutput>, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while !request.ends_with(b"}") {
                let n = socket.read(&mut buf).await.unwrap();
                request.extend_from_slice(&buf[..n]);
            }
            let length = declared_len
                .map(|n| format!("Content-Length: {}\r\n", n))
                .unwrap_or_default();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{}Connection: close\r\n\r\n",
                length
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
            if hang {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });

        let service = OpenAiService::new(OpenAiConfig {
            api_key: "test".into(),
            base_url,
            convert_models: vec![],
            default_convert_model: None,
            summarize_models: vec![],
            default_summarize_model: None,
            filename_model: None,
            pdf_input_mode: PdfInputMode::ImageUrl,
            idle_timeout: Duration::from_millis(400),
        });
        let mut streamed = String::new();
        let result = service
            .stream_summarize("text", "model", CancellationToken::new(), |d| {
                streamed.push_str(&d);
                async {}
            })
            .await;
        server.abort();
        (result, streamed)
    }

    async fn outcome(body: String) -> Result<AiOutput> {
        summarize_against(body, None, false).await.0
    }

    fn output(text: &str, incomplete: Option<Incomplete>) -> AiOutput {
        AiOutput {
            text: text.into(),
            incomplete,
        }
    }

    #[tokio::test]
    async fn complete_streams_have_no_warning() {
        let done = "data: [DONE]\n\n";
        for body in [
            delta("Hel") + &delta("lo") + &finish("stop") + done,
            // Proxies that omit the finish reason, or `[DONE]`, or the last newline.
            delta("Hel") + &delta("lo") + done,
            delta("Hel") + &delta("lo") + &finish("stop"),
            delta("Hel") + &delta("lo") + "data: [DONE]",
        ] {
            assert_eq!(outcome(body).await.unwrap(), output("Hello", None));
        }
    }

    #[tokio::test]
    async fn truncated_output_is_kept_and_flagged() {
        let done = "data: [DONE]\n\n";
        for (body, expected) in [
            (delta("Half") + &finish("length") + done, Incomplete::Length),
            (
                delta("Half") + &finish("content_filter") + done,
                Incomplete::ContentFilter,
            ),
            (delta("Half"), Incomplete::Interrupted),
        ] {
            assert_eq!(outcome(body).await.unwrap(), output("Half", Some(expected)));
        }
    }

    #[tokio::test]
    async fn connection_loss_keeps_partial_text() {
        let (result, streamed) = summarize_against(delta("Half"), Some(100_000), false).await;
        assert_eq!(
            result.unwrap(),
            output("Half", Some(Incomplete::Interrupted))
        );
        assert_eq!(streamed, "Half");

        let (result, _) = summarize_against(String::new(), Some(100_000), false).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn silent_stream_hits_the_idle_timeout() {
        let (result, _) = summarize_against(delta("Half"), None, true).await;
        assert_eq!(result.unwrap(), output("Half", Some(Incomplete::Stalled)));

        let (result, _) = summarize_against(String::new(), None, true).await;
        assert_eq!(error_key(&result.unwrap_err()), Some("errors.aiTimeout"));
    }

    #[tokio::test]
    async fn empty_output_is_an_error() {
        for body in [
            finish("stop") + "data: [DONE]\n\n",
            delta("```markdown\n```") + &finish("stop"),
            String::new(),
        ] {
            let err = outcome(body).await.unwrap_err();
            assert_eq!(error_key(&err), Some("errors.aiEmptyOutput"));
        }
    }

    #[tokio::test]
    async fn accepts_plain_json_from_non_streaming_proxies() {
        let response = |reason: &str| {
            let value = json!({"choices":[{
                "message": {"content": "Hello"}, "finish_reason": reason
            }]});
            serde_json::to_string_pretty(&value).unwrap() + "\n"
        };
        assert_eq!(
            outcome(response("stop")).await.unwrap(),
            output("Hello", None)
        );
        assert_eq!(
            outcome(response("length")).await.unwrap(),
            output("Hello", Some(Incomplete::Length))
        );
        let err = outcome(json!({"error": {"message": "quota"}}).to_string())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("quota"));
    }

    #[tokio::test]
    async fn streams_file_as_exact_base64() {
        let dir = std::env::temp_dir().join(format!("distilla-b64-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        // Spans several chunks and ends on a non-multiple of 3.
        let data: Vec<u8> = (0..(B64_CHUNK_RAW * 2 + 7))
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        let path = dir.join("in.bin");
        tokio::fs::write(&path, &data).await.unwrap();

        let file = tokio::fs::File::open(&path).await.unwrap();
        let chunks: Vec<_> = base64_file_stream(file, data.len() as u64)
            .collect::<Vec<_>>()
            .await;
        let joined: Vec<u8> = chunks
            .into_iter()
            .flat_map(|c| c.unwrap().to_vec())
            .collect();
        assert_eq!(joined, BASE64.encode(&data).into_bytes());
        assert_eq!(joined.len() as u64, base64_len(data.len() as u64));

        // A wrong expected length must fail rather than send a bad Content-Length.
        let file = tokio::fs::File::open(&path).await.unwrap();
        let results: Vec<_> = base64_file_stream(file, data.len() as u64 + 1)
            .collect::<Vec<_>>()
            .await;
        assert!(results.iter().any(|r| r.is_err()));

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn finds_placeholder_in_serialized_json() {
        let token = "__distilla_bin_abc__";
        let v = json!({ "url": format!("data:application/pdf;base64,{}", token) });
        let bytes = serde_json::to_vec(&v).unwrap();
        let pos = find_subslice(&bytes, token.as_bytes()).unwrap();
        assert_eq!(&bytes[..pos], br#"{"url":"data:application/pdf;base64,"#);
        assert_eq!(&bytes[pos + token.len()..], br#""}"#);
    }

    #[test]
    fn samples_unicode_safely() {
        let s = "ğ".repeat(100);
        let sampled = sample_markdown(&s, 20);
        assert!(sampled.contains("[...]"));
        assert!(sampled.chars().count() < 60);
    }
}
