use crate::config::{find_in_path, PdfConfig};
use anyhow::{anyhow, Context, Result};
use lopdf::{Dictionary, Document, Object, StringFormat};
use pulldown_cmark::{html, Event, Options, Parser};
use rust_embed::Embed;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Semaphore;
use uuid::Uuid;

const PDF_TIMEOUT: Duration = Duration::from_secs(45);
const INIT_JS_NAME: &str = "render-init.js";

/// KaTeX / highlight.js bootstrap. Kept in a separate file (not inline) so the CSP can
/// forbid inline scripts entirely.
const INIT_JS: &str = r#"(function() {
  try {
    if (window.hljs) {
      document.querySelectorAll('pre code').forEach(function(block) {
        window.hljs.highlightElement(block);
      });
    }
    if (window.renderMathInElement) {
      window.renderMathInElement(document.getElementById('doc-root'), {
        delimiters: [
          { left: '$$', right: '$$', display: true },
          { left: '\\[', right: '\\]', display: true },
          { left: '\\(', right: '\\)', display: false }
        ],
        ignoredTags: ['script', 'noscript', 'style', 'textarea', 'pre', 'code'],
        throwOnError: false,
        strict: false
      });
    }
  } catch (e) {
    console.error(e);
  }
})();
"#;

/// Kills the whole Chromium process group when dropped (e.g. the request future is
/// cancelled), since `kill_on_drop` only kills the group leader.
struct KillGroupGuard {
    pid: Option<u32>,
}

impl KillGroupGuard {
    fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }

    /// SIGKILLs leftover group members (renderer/zygote) and disarms the guard.
    /// Call right after the leader is reaped: delaying it widens the window in which
    /// the pgid could be reused by an unrelated process group.
    fn kill_now(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        {
            self.pid = None;
        }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for KillGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

#[derive(Embed)]
#[folder = "assets/pdf/"]
struct PdfAssets;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PdfMetadata {
    pub title: Option<String>,
    pub subject: Option<String>,
    pub keywords: Vec<String>,
}

#[derive(Clone)]
pub struct PdfService {
    config: PdfConfig,
    app_name: String,
    app_url: Option<String>,
    temp_root: PathBuf,
    semaphore: Arc<Semaphore>,
    heavy: Arc<Semaphore>,
}

impl PdfService {
    pub fn new(
        config: PdfConfig,
        heavy: Arc<Semaphore>,
        app_name: String,
        app_url: Option<String>,
        temp_root: PathBuf,
    ) -> Self {
        let semaphore = Arc::new(Semaphore::new(config.max_concurrency));
        Self {
            config,
            heavy,
            app_name,
            app_url,
            temp_root,
            semaphore,
        }
    }

    pub fn is_available(&self) -> bool {
        self.config
            .chromium_path
            .as_deref()
            .is_some_and(find_in_path)
    }

    pub async fn generate_pdf(&self, markdown: &str) -> Result<Vec<u8>> {
        let chromium = self
            .config
            .chromium_path
            .as_deref()
            .filter(|p| find_in_path(p))
            .ok_or_else(|| {
                anyhow!("Chromium/Chrome binary not found. Install chromium or set CHROMIUM_PATH.")
            })?;

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| anyhow!("PDF queue closed"))?;
        // Lock order: PDF permit, then global heavy permit (convert takes only heavy).
        let _heavy = self
            .heavy
            .acquire()
            .await
            .map_err(|_| anyhow!("Heavy-work queue closed"))?;

        let render_dir = self.temp_root.join(format!("pdf-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&render_dir).await?;

        let result = self.render_in_dir(chromium, markdown, &render_dir).await;
        let _ = tokio::fs::remove_dir_all(&render_dir).await;
        result
    }

    async fn render_in_dir(
        &self,
        chromium: &str,
        markdown: &str,
        render_dir: &Path,
    ) -> Result<Vec<u8>> {
        // Materialize embedded offline KaTeX + Highlight.js assets
        for file_path in PdfAssets::iter() {
            if let Some(file) = PdfAssets::get(file_path.as_ref()) {
                let target = render_dir.join(file_path.as_ref());
                if let Some(parent) = target.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&target, file.data.as_ref()).await?;
            }
        }

        let body_html = render_markdown_to_html(markdown);
        let full_html = build_pdf_html(&body_html);
        tokio::fs::write(render_dir.join(INIT_JS_NAME), INIT_JS).await?;

        let html_path = render_dir.join("document.html");
        let pdf_path = render_dir.join("document.pdf");
        tokio::fs::write(&html_path, full_html).await?;

        let file_url = format!("file://{}", html_path.display());

        let mut cmd = Command::new(chromium);
        cmd.args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--disable-setuid-sandbox",
            "--disable-dev-shm-usage",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-default-apps",
            "--no-first-run",
            "--mute-audio",
            // crashpad daemonizes outside our process group; no crash reports needed.
            "--disable-crash-reporter",
            "--disable-breakpad",
            // Network is blocked at the resolver level (defense in depth next to CSP + sanitizer).
            "--host-resolver-rules=MAP * ~NOTFOUND",
            "--js-flags=--max-old-space-size=512",
            "--no-pdf-header-footer",
            "--virtual-time-budget=5000",
            &format!("--print-to-pdf={}", pdf_path.display()),
            &file_url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

        // Own process group so the whole Chromium tree (renderer/gpu/zygote) can be killed.
        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .context("Failed to execute Chromium for PDF generation")?;
        // SIGKILLs the whole group if this future is dropped mid-render (client disconnect).
        let mut group_guard = KillGroupGuard::new(child.id());

        let stderr_task = child.stderr.take().map(|mut stderr| {
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut tail: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > 2048 {
                        let cut = tail.len() - 2048;
                        tail.drain(..cut);
                    }
                }
                String::from_utf8_lossy(&tail).into_owned()
            })
        });

        let status = tokio::select! {
            res = child.wait() => {
                group_guard.kill_now();
                res.context("Failed to wait for Chromium")?
            }
            _ = tokio::time::sleep(PDF_TIMEOUT) => {
                // Kill the whole group before returning so the semaphore permit and
                // render_dir are only released once Chromium is really gone.
                crate::services::media::kill_child_group(&mut child).await;
                group_guard.disarm();
                if let Some(task) = stderr_task {
                    task.abort();
                }
                return Err(anyhow!("PDF generation timed out"));
            }
        };

        let stderr_text = match stderr_task {
            Some(task) => match tokio::time::timeout(Duration::from_secs(1), task).await {
                Ok(Ok(text)) => text,
                _ => String::new(),
            },
            None => String::new(),
        };

        if !status.success() || !pdf_path.exists() {
            let chars: Vec<char> = stderr_text.chars().collect();
            let start = chars.len().saturating_sub(400);
            return Err(anyhow!(
                "Chromium PDF generation failed: {}",
                chars[start..].iter().collect::<String>()
            ));
        }

        let raw_pdf = tokio::fs::read(&pdf_path)
            .await
            .context("Failed to read generated PDF")?;

        let metadata = extract_metadata(markdown);
        match apply_pdf_metadata(&raw_pdf, &metadata, &self.app_name, self.app_url.as_deref()) {
            Ok(updated) => Ok(updated),
            Err(err) => {
                tracing::warn!("Could not update PDF metadata, returning raw PDF: {}", err);
                Ok(raw_pdf)
            }
        }
    }
}

/// Converts Markdown to HTML using pulldown-cmark's AST with built-in math parsing.
/// Code blocks (` ``` `) and inline code (`` ` ``) are NEVER touched by math replacement.
pub fn render_markdown_to_html(markdown: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_MATH);

    let parser = Parser::new_ext(markdown, options).map(|event| match event {
        Event::InlineMath(tex) => {
            let escaped = escape_html(&tex);
            Event::Html(format!(r#"<span class="math-inline">\({}\)</span>"#, escaped).into())
        }
        Event::DisplayMath(tex) => {
            let escaped = escape_html(&tex);
            Event::Html(format!(r#"<div class="math-display">\[{}\]</div>"#, escaped).into())
        }
        other => other,
    });

    let mut html_output = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut html_output, parser);
    sanitize_html(&html_output)
}

/// Allowlist-sanitizes the rendered HTML. pulldown-cmark passes raw HTML through and
/// Chromium runs with `--no-sandbox` on a file:// origin, so this is a security boundary.
///
/// Images are limited to `data:image/` URIs (no network, no file://); links to
/// http(s)/mailto. `class` is only kept on code/span/div and only for `language-*`,
/// `math-inline`, `math-display` and `hljs`-style safe tokens.
fn sanitize_html(input: &str) -> String {
    use std::borrow::Cow;
    use std::collections::HashSet;

    let mut builder = ammonia::Builder::default();
    builder
        .add_tags(["input", "span", "div", "del", "sup", "sub"])
        .add_tag_attributes("th", ["align", "style"])
        .add_tag_attributes("td", ["align", "style"])
        .add_tag_attributes("code", ["class"])
        .add_tag_attributes("span", ["class"])
        .add_tag_attributes("div", ["class"])
        .add_tag_attributes("input", ["type", "disabled", "checked"])
        .add_tag_attributes("img", ["src", "alt", "title"])
        // "data" is needed for img src; non-image uses are rejected in attribute_filter.
        .url_schemes(HashSet::from(["http", "https", "mailto", "data"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .attribute_filter(|element, attribute, value| {
            let keep = match (element, attribute) {
                ("a", "href") => {
                    let v = value.trim_start().to_ascii_lowercase();
                    v.starts_with("http://")
                        || v.starts_with("https://")
                        || v.starts_with("mailto:")
                        || v.starts_with('#')
                }
                ("img", "src") => {
                    let v = value.trim_start().to_ascii_lowercase();
                    v.starts_with("data:image/") && !v.starts_with("data:image/svg")
                }
                // pulldown-cmark emits column alignment as an inline style; only that exact form.
                ("th" | "td", "style") => matches!(
                    value.trim(),
                    "text-align: left" | "text-align: center" | "text-align: right"
                ),
                ("input", "type") => value.eq_ignore_ascii_case("checkbox"),
                (_, "class") => {
                    return Some(Cow::Owned(
                        value
                            .split_whitespace()
                            .filter(|c| {
                                matches!(*c, "math-inline" | "math-display")
                                    || (c.starts_with("language-")
                                        && c.chars().all(|ch| {
                                            ch.is_ascii_alphanumeric()
                                                || matches!(ch, '-' | '_' | '+' | '#' | '.')
                                        }))
                            })
                            .collect::<Vec<_>>()
                            .join(" "),
                    ))
                    .filter(|v: &Cow<str>| !v.is_empty());
                }
                _ => true,
            };
            keep.then_some(Cow::Borrowed(value))
        });
    builder.clean(input).to_string()
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_pdf_html(body_html: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="tr">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src file:; style-src file: 'unsafe-inline'; font-src file: data:; img-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'">
<link rel="stylesheet" href="katex.min.css">
<link rel="stylesheet" href="github.min.css">
<style>
@page {{
  size: A4;
  margin: 18mm 16mm;
}}
* {{
  box-sizing: border-box;
}}
body {{
  font-family: 'Inter', 'Noto Sans', 'Liberation Sans', 'Segoe UI', system-ui, -apple-system, sans-serif;
  font-size: 11pt;
  line-height: 1.65;
  color: #1e293b;
  margin: 0;
  padding: 0;
}}
h1, h2, h3, h4 {{
  break-after: avoid;
  page-break-after: avoid;
  color: #0f172a;
}}
h1 {{
  font-size: 1.9em;
  border-bottom: 2px solid #e2e8f0;
  padding-bottom: 0.35rem;
  margin: 0 0 1rem 0;
}}
h2 {{
  font-size: 1.4em;
  margin: 1.4rem 0 0.65rem 0;
}}
h3 {{
  font-size: 1.15em;
  margin: 1.1rem 0 0.45rem 0;
}}
p {{
  margin: 0 0 0.85rem 0;
}}
pre {{
  background: #f8fafc;
  border: 1px solid #e2e8f0;
  border-radius: 6px;
  padding: 0.85em 1em;
  margin: 0.9em 0;
  overflow-x: hidden;
  white-space: pre-wrap;
  word-wrap: break-word;
  break-inside: avoid;
}}
code {{
  font-family: 'JetBrains Mono', 'Fira Code', 'Liberation Mono', Consolas, monospace;
  font-size: 0.88em;
}}
:not(pre) > code {{
  background: #f1f5f9;
  color: #be185d;
  padding: 2px 5px;
  border-radius: 4px;
}}
table {{
  border-collapse: collapse;
  width: 100%;
  margin: 1em 0;
  font-size: 0.95em;
}}
tr {{
  break-inside: avoid;
}}
th, td {{
  border: 1px solid #cbd5e1;
  padding: 8px 10px;
  text-align: left;
  vertical-align: top;
}}
th {{
  background-color: #f1f5f9;
  font-weight: 600;
  color: #0f172a;
}}
blockquote {{
  border-left: 4px solid #6366f1;
  background: #f8fafc;
  padding: 0.65em 1em;
  margin: 0.9em 0;
  color: #475569;
  border-radius: 0 6px 6px 0;
}}
ul, ol {{
  padding-left: 1.6em;
  margin: 0.4em 0 0.9em 0;
}}
li {{
  margin: 0.25em 0;
}}
img {{
  max-width: 100%;
  height: auto;
  border-radius: 4px;
}}
a {{
  color: #4f46e5;
  text-decoration: none;
}}
hr {{
  border: none;
  border-top: 1px solid #e2e8f0;
  margin: 1.5rem 0;
}}
.math-display {{
  margin: 1em 0;
  text-align: center;
  overflow-x: auto;
}}
</style>
</head>
<body>
<article id="doc-root">{body}</article>
<script src="highlight.min.js"></script>
<script src="katex.min.js"></script>
<script src="auto-render.min.js"></script>
<script src="render-init.js"></script>
</body>
</html>"#,
        body = body_html
    )
}

pub fn extract_metadata(markdown: &str) -> PdfMetadata {
    let mut meta = PdfMetadata::default();
    let mut found_h1 = false;

    for line in markdown.lines() {
        let trimmed = line.trim();
        if !found_h1 {
            if let Some(title) = trimmed.strip_prefix("# ") {
                let t = title.trim();
                if !t.is_empty() {
                    meta.title = Some(t.chars().take(150).collect());
                    found_h1 = true;
                    continue;
                }
            }
        } else if meta.subject.is_none()
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with("```")
        {
            meta.subject = Some(trimmed.chars().take(200).collect());
        }

        if let Some(kw) = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("### "))
        {
            let kw_clean = kw.trim().to_string();
            if !kw_clean.is_empty()
                && meta.keywords.len() < 10
                && !meta.keywords.contains(&kw_clean)
            {
                meta.keywords.push(kw_clean);
            }
        }
    }

    meta
}

fn apply_pdf_metadata(
    pdf_bytes: &[u8],
    metadata: &PdfMetadata,
    app_name: &str,
    app_url: Option<&str>,
) -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(pdf_bytes).context("lopdf failed to load PDF")?;

    let info_id = if let Ok(Object::Reference(id)) = doc.trailer.get(b"Info") {
        *id
    } else {
        let id = doc.add_object(Dictionary::new());
        doc.trailer.set("Info", Object::Reference(id));
        id
    };

    if let Ok(Object::Dictionary(dict)) = doc.get_object_mut(info_id) {
        if let Some(ref title) = metadata.title {
            dict.set("Title", pdf_utf16_string(title));
        }
        if let Some(ref subject) = metadata.subject {
            dict.set("Subject", pdf_utf16_string(subject));
        }
        if !metadata.keywords.is_empty() {
            dict.set("Keywords", pdf_utf16_string(&metadata.keywords.join(", ")));
        }
        dict.set("Producer", pdf_utf16_string(app_name));
        dict.set("Creator", pdf_utf16_string(app_name));
        if let Some(url) = app_url {
            dict.set("Website", pdf_utf16_string(url));
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 512);
    doc.save_to(&mut out).context("lopdf failed to save PDF")?;
    Ok(out)
}

/// Encodes text as UTF-16BE with BOM so Turkish/Unicode metadata renders properly in all PDF readers.
fn pdf_utf16_string(text: &str) -> Object {
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Hexadecimal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_code_blocks_while_rendering_math() {
        let md = "# Title\n\nInline $x_1 < 5$ math.\n\n```bash\necho $HOME\nif [ $a < 10 ]; then echo ok; fi\n```\n\n$$E = mc^2$$\n";
        let html = render_markdown_to_html(md);
        assert!(html.contains(r#"<span class="math-inline">\(x_1 &lt; 5\)</span>"#));
        assert!(html.contains(r#"<div class="math-display">\[E = mc^2\]</div>"#));
        assert!(html.contains("echo $HOME"));
        assert!(!html.contains(r#"\(HOME"#));
    }

    #[test]
    fn strips_dangerous_html() {
        let md = "<script>alert(1)</script>\n\n<iframe src=\"file:///etc/passwd\"></iframe>\n\n<img src=x onerror=alert(1)>\n\n<a href=\"javascript:alert(1)\">x</a>\n\n<img src=\"http://internal/\">\n\n<p style=\"x\" onclick=\"y\">p</p>\n\n<object data=\"a\"></object><link rel=stylesheet href=http://a><form action=x></form>";
        let html = render_markdown_to_html(md).to_lowercase();
        for bad in [
            "<script",
            "alert(1)",
            "<iframe",
            "file://",
            "onerror",
            "javascript:",
            "http://internal",
            "onclick",
            "style=",
            "<object",
            "<link",
            "<form",
        ] {
            assert!(!html.contains(bad), "{bad} survived: {html}");
        }
    }

    #[test]
    fn keeps_markdown_features() {
        let md = "| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n- [x] done\n- [ ] todo\n\n```rust\nfn main() {}\n```\n\n~~gone~~ [l](https://example.com) ![i](data:image/png;base64,AAAA)\n\n$a^2$\n";
        let html = render_markdown_to_html(md);
        assert!(html.contains("<table>"));
        assert!(html.contains("text-align: center") && html.contains("text-align: right"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("checked"));
        assert!(html.contains(r#"class="language-rust""#));
        assert!(html.contains("<del>gone</del>"));
        assert!(html.contains("https://example.com"));
        assert!(html.contains("data:image/png;base64,AAAA"));
        assert!(html.contains(r#"<span class="math-inline">\(a^2\)</span>"#));
    }

    #[test]
    fn extracts_markdown_metadata() {
        let md = "# Makine Öğrenmesi\n\nBu belge temel kavramları açıklar.\n\n## Regresyon\n### Lineer Regresyon\n";
        let meta = extract_metadata(md);
        assert_eq!(meta.title.as_deref(), Some("Makine Öğrenmesi"));
        assert_eq!(
            meta.subject.as_deref(),
            Some("Bu belge temel kavramları açıklar.")
        );
        assert_eq!(meta.keywords, vec!["Regresyon", "Lineer Regresyon"]);
    }
}
