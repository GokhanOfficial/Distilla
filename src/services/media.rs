use crate::config::{find_in_path, MediaConfig};
use crate::error::{tool_failed, KeyedError};
use crate::formats::{FormatKind, FormatSpec};
use crate::jobs::MediaProgress;
use crate::services::process;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const FFPROBE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct PreparedAudio {
    pub path: PathBuf,
    pub format: String,
    pub size_bytes: u64,
    pub bitrate_kbps: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub duration_seconds: f64,
}

#[derive(Deserialize)]
struct FfprobeOutput {
    format: Option<FfprobeFormat>,
    streams: Option<Vec<FfprobeStream>>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
}

#[derive(Clone)]
pub struct MediaEncoder {
    config: MediaConfig,
}

impl MediaEncoder {
    pub fn new(config: MediaConfig) -> Self {
        Self { config }
    }

    pub fn is_ffmpeg_available(&self) -> bool {
        find_in_path(&self.config.ffmpeg_path)
    }

    pub fn is_ffprobe_available(&self) -> bool {
        find_in_path(&self.config.ffprobe_path)
    }

    pub fn max_output_bytes(&self) -> u64 {
        self.config.max_output_size_mb * 1024 * 1024
    }

    pub fn target_output_bytes(&self) -> u64 {
        self.config.target_output_size_mb * 1024 * 1024
    }

    pub fn calculate_bitrate(&self, duration_secs: f64, target_bytes: u64) -> Result<u32> {
        if !duration_secs.is_finite() || duration_secs <= 0.0 {
            return Err(damaged("media duration is not above zero"));
        }
        let safe_bytes = (target_bytes as f64) * 0.94;
        let kbps = ((safe_bytes * 8.0) / duration_secs / 1000.0).floor() as u32;
        Ok(kbps.clamp(
            self.config.min_audio_bitrate_kbps,
            self.config.max_audio_bitrate_kbps,
        ))
    }

    pub fn estimate_size_bytes(&self, duration_secs: f64, bitrate_kbps: u32) -> u64 {
        ((duration_secs * (bitrate_kbps as f64) * 1000.0) / 8.0).ceil() as u64
    }

    pub fn ensure_fits_minimum_bitrate(&self, duration_secs: f64) -> Result<()> {
        let estimated = self.estimate_size_bytes(duration_secs, self.config.min_audio_bitrate_kbps);
        if estimated > self.max_output_bytes() {
            let est_mb = estimated as f64 / (1024.0 * 1024.0);
            return Err(too_long(format!(
                "Media cannot fit under {}MB even at {}kbps minimum bitrate (duration: {}s, estimated: {:.1}MB)",
                self.config.max_output_size_mb,
                self.config.min_audio_bitrate_kbps,
                duration_secs.round() as u64,
                est_mb
            )));
        }
        Ok(())
    }

    pub async fn probe(
        &self,
        input_path: &Path,
        cancel_token: &CancellationToken,
    ) -> Result<MediaInfo> {
        let mut cmd = process::command(&self.config.ffprobe_path);
        cmd.args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(input_path);
        let output =
            process::run("ffprobe", cmd, FFPROBE_TIMEOUT, cancel_token, |_| async {}).await?;

        if !output.status.success() {
            return Err(damaged(format!(
                "ffprobe: {}",
                output.stderr_tail.join(" | ")
            )));
        }

        media_info(&output.stdout)
    }

    pub async fn prepare_audio<F, Fut>(
        &self,
        input_path: &Path,
        spec: &FormatSpec,
        temp_dir: &Path,
        cancel_token: CancellationToken,
        mut on_progress: F,
    ) -> Result<PreparedAudio>
    where
        F: FnMut(MediaProgress) -> Fut,
        Fut: Future<Output = ()>,
    {
        let meta = tokio::fs::metadata(input_path)
            .await
            .context("Failed to stat input media")?;
        let input_size = meta.len();

        // Direct native audio under output size limit does NOT require FFmpeg at all.
        if let FormatKind::DirectAudio { format } = spec.kind {
            if input_size <= self.max_output_bytes() {
                return Ok(PreparedAudio {
                    path: input_path.to_path_buf(),
                    format: format.to_string(),
                    size_bytes: input_size,
                    bitrate_kbps: None,
                });
            }
        }

        if !self.is_ffmpeg_available() || !self.is_ffprobe_available() {
            return Err(tool_failed(
                "errors.toolMissing",
                "FFmpeg is not available on the server",
                "check FFMPEG_PATH and FFPROBE_PATH",
            ));
        }

        let info = self.probe(input_path, &cancel_token).await?;
        self.ensure_fits_minimum_bitrate(info.duration_seconds)?;

        let mut bitrate =
            self.calculate_bitrate(info.duration_seconds, self.target_output_bytes())?;
        let mut last_output: Option<PathBuf> = None;

        for attempt in 1u8..=3u8 {
            if cancel_token.is_cancelled() {
                return Err(anyhow!("Cancelled"));
            }

            let out_path = temp_dir.join(format!("encoded-attempt-{}.mp3", attempt));
            self.run_ffmpeg(
                input_path,
                &out_path,
                info.duration_seconds,
                bitrate,
                attempt,
                cancel_token.clone(),
                &mut on_progress,
            )
            .await?;

            if let Some(prev) = last_output.take() {
                let _ = tokio::fs::remove_file(prev).await;
            }
            last_output = Some(out_path.clone());

            let out_size = tokio::fs::metadata(&out_path)
                .await
                .context("Failed to stat encoded MP3")?
                .len();

            if out_size <= self.max_output_bytes() {
                return Ok(PreparedAudio {
                    path: out_path,
                    format: "mp3".to_string(),
                    size_bytes: out_size,
                    bitrate_kbps: Some(bitrate),
                });
            }

            if bitrate <= self.config.min_audio_bitrate_kbps {
                let out_mb = out_size as f64 / (1024.0 * 1024.0);
                return Err(too_long(format!(
                    "Encoded MP3 still exceeds {}MB at {}kbps ({:.1}MB)",
                    self.config.max_output_size_mb, self.config.min_audio_bitrate_kbps, out_mb
                )));
            }

            // Compute next lower bitrate and allow the next iteration to actually try it (including min bitrate)
            let ratio = (self.target_output_bytes() as f64) / (out_size as f64);
            let next_kbps = ((bitrate as f64) * ratio * 0.96).floor() as u32;
            bitrate = next_kbps.max(self.config.min_audio_bitrate_kbps);
        }

        Err(too_long(format!(
            "Failed to compress audio under {}MB within 3 attempts",
            self.config.max_output_size_mb
        )))
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_ffmpeg<F, Fut>(
        &self,
        input_path: &Path,
        output_path: &Path,
        duration_secs: f64,
        bitrate_kbps: u32,
        attempt: u8,
        cancel_token: CancellationToken,
        on_progress: &mut F,
    ) -> Result<()>
    where
        F: FnMut(MediaProgress) -> Fut,
        Fut: Future<Output = ()>,
    {
        let channels = if bitrate_kbps <= 48 { "1" } else { "2" };
        let mut cmd = process::command(&self.config.ffmpeg_path);
        cmd.args(["-hide_banner", "-y", "-i"])
            .arg(input_path)
            .args([
                "-vn",
                "-map",
                "0:a:0",
                "-codec:a",
                "libmp3lame",
                "-b:a",
                &format!("{}k", bitrate_kbps),
                "-ar",
                &self.config.output_sample_rate.to_string(),
                "-ac",
                channels,
                "-f",
                "mp3",
                "-progress",
                "pipe:2",
                "-nostats",
            ])
            .arg(output_path);

        let started = Instant::now();
        let mut last_reported_percent: Option<u8> = None;

        let output = process::run("FFmpeg", cmd, self.config.timeout, &cancel_token, |line| {
            let progress = parse_out_time_secs(&line).and_then(|current_secs| {
                let pct = ((current_secs / duration_secs) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8;
                if last_reported_percent == Some(pct) {
                    return None;
                }
                last_reported_percent = Some(pct);
                let eta = (pct > 0 && pct < 100).then(|| {
                    let elapsed = started.elapsed().as_secs_f64().max(0.5);
                    ((elapsed / (pct as f64)) * ((100 - pct) as f64)).ceil() as u64
                });
                Some(on_progress(MediaProgress {
                    percent: pct,
                    bitrate_kbps,
                    attempt,
                    duration_seconds: duration_secs,
                    elapsed_seconds: started.elapsed().as_secs(),
                    eta_seconds: eta,
                }))
            });
            async move {
                if let Some(report) = progress {
                    report.await;
                }
            }
        })
        .await?;

        if !output.status.success() {
            let err_summary = output.stderr_tail.join(" | ");
            return Err(damaged(format!(
                "FFmpeg exited with {}: {}",
                output.status, err_summary
            )));
        }

        on_progress(MediaProgress {
            percent: 100,
            bitrate_kbps,
            attempt,
            duration_seconds: duration_secs,
            elapsed_seconds: started.elapsed().as_secs(),
            eta_seconds: Some(0),
        })
        .await;

        Ok(())
    }
}

fn damaged(detail: impl std::fmt::Display) -> anyhow::Error {
    tool_failed(
        "errors.mediaDamaged",
        "The audio or video file could not be read",
        detail,
    )
}

fn too_long(message: String) -> anyhow::Error {
    KeyedError::new("errors.mediaTooLong", message).into()
}

/// Reads ffprobe's JSON report: the file needs an audio stream and a duration.
fn media_info(report: &[u8]) -> Result<MediaInfo> {
    let parsed: FfprobeOutput =
        serde_json::from_slice(report).context("Invalid ffprobe JSON output")?;

    let has_audio = parsed
        .streams
        .unwrap_or_default()
        .iter()
        .any(|s| s.codec_type.as_deref() == Some("audio"));

    if !has_audio {
        return Err(
            KeyedError::new("errors.noAudioTrack", "No audio stream found in media file").into(),
        );
    }

    let duration = parsed
        .format
        .and_then(|f| f.duration)
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| damaged("ffprobe reported no duration"))?;

    Ok(MediaInfo {
        duration_seconds: duration,
    })
}

/// Both `out_time_us` and (despite its name) `out_time_ms` are in microseconds.
fn parse_out_time_secs(line: &str) -> Option<f64> {
    line.strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|us| us as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::error_key;

    fn test_encoder() -> MediaEncoder {
        MediaEncoder::new(MediaConfig {
            ffmpeg_path: "ffmpeg".into(),
            ffprobe_path: "ffprobe".into(),
            max_output_size_mb: 100,
            target_output_size_mb: 95,
            min_audio_bitrate_kbps: 32,
            max_audio_bitrate_kbps: 320,
            output_sample_rate: 44100,
            timeout: Duration::from_secs(60),
        })
    }

    #[test]
    fn calculates_clamped_bitrate() {
        let enc = test_encoder();
        // Short 60s clip -> clamped to 320 kbps
        assert_eq!(
            enc.calculate_bitrate(60.0, enc.target_output_bytes())
                .unwrap(),
            320
        );
        // 2 hours (7200s) -> ~104 kbps
        let kbps = enc
            .calculate_bitrate(7200.0, enc.target_output_bytes())
            .unwrap();
        assert!((95..=115).contains(&kbps));
        // Zero duration fails
        assert!(enc
            .calculate_bitrate(0.0, enc.target_output_bytes())
            .is_err());
    }

    #[tokio::test]
    async fn an_unreadable_file_is_reported_as_damaged() {
        let mut enc = test_encoder();
        enc.config.ffprobe_path = "false".into();
        let err = enc
            .probe(Path::new("x.mp4"), &CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(error_key(&err), Some("errors.mediaDamaged"));
    }

    #[test]
    fn a_file_without_audio_says_so() {
        let err = media_info(br#"{"streams":[{"codec_type":"video"}],"format":{"duration":"3"}}"#)
            .unwrap_err();
        assert_eq!(error_key(&err), Some("errors.noAudioTrack"));
    }

    #[test]
    fn too_long_media_has_its_own_message() {
        let err = test_encoder()
            .ensure_fits_minimum_bitrate(36000.0)
            .unwrap_err();
        assert_eq!(error_key(&err), Some("errors.mediaTooLong"));
    }

    #[test]
    fn enforces_minimum_bitrate_limit() {
        let enc = test_encoder();
        // 1 hour fits easily at 32kbps
        assert!(enc.ensure_fits_minimum_bitrate(3600.0).is_ok());
        // 10 hours (36000s) at 32kbps is ~144MB > 100MB -> fails
        assert!(enc.ensure_fits_minimum_bitrate(36000.0).is_err());
    }
}
