//! Session transcript export formatting for Markdown, SRT, and plain text.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::types::{ExportPreviewDto, SegmentDto, SessionSummary};

/// Formats milliseconds as `HH:MM:SS`.
pub fn format_hms(ms: i64) -> String {
    let total_sec = (ms.max(0)) / 1000;
    let h = total_sec / 3600;
    let m = (total_sec % 3600) / 60;
    let s = total_sec % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Formats milliseconds as SRT timestamp `HH:MM:SS,mmm`.
pub fn format_srt_time(ms: i64) -> String {
    let safe = ms.max(0);
    let h = safe / 3_600_000;
    let m = (safe % 3_600_000) / 60_000;
    let s = (safe % 60_000) / 1000;
    let milli = safe % 1000;
    format!("{h:02}:{m:02}:{s:02},{milli:03}")
}

/// Formats a Unix millisecond timestamp as `YYYY-MM-DD HH:MM UTC`.
fn format_started_label(started_at_ms: i64) -> String {
    let secs = (started_at_ms / 1000).max(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hh:02}:{mm:02} UTC")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// Builds export preview content for `"md"`, `"srt"`, or `"txt"`.
pub fn format_export(
    session: &SessionSummary,
    segments: &[SegmentDto],
    format: &str,
) -> Result<ExportPreviewDto> {
    let norm = format.trim().to_ascii_lowercase();
    let content = match norm.as_str() {
        "md" | "markdown" => {
            let source_label = match session.source_type.as_str() {
                "mixed" => "系统音频 + 麦克风",
                "system" => "系统音频",
                _ => "麦克风",
            };
            let mut lines = vec![
                format!("# {}", session.title),
                String::new(),
                format!("- 时间：{}", format_started_label(session.started_at)),
                format!("- 音源：{source_label}"),
                format!("- 格式：{} / {}", session.codec, session.asr_provider),
                String::new(),
            ];
            for seg in segments {
                let mark = if seg.is_bookmarked { " [书签]" } else { "" };
                lines.push(format!(
                    "- **[{}]**{} {}",
                    format_hms(seg.start_ms),
                    mark,
                    seg.text
                ));
            }
            lines.join("\n")
        }
        "srt" => segments
            .iter()
            .enumerate()
            .map(|(idx, seg)| {
                format!(
                    "{}\n{} --> {}\n{}\n",
                    idx + 1,
                    format_srt_time(seg.start_ms),
                    format_srt_time(seg.end_ms.max(seg.start_ms + 500)),
                    seg.text
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "txt" | "text" => segments
            .iter()
            .map(|seg| format!("[{}] {}", format_hms(seg.start_ms), seg.text))
            .collect::<Vec<_>>()
            .join("\n"),
        other => bail!("unsupported export format: {other}"),
    };

    let char_count = content.chars().count() as u32;
    let segment_count = segments.len() as u32;
    Ok(ExportPreviewDto {
        content,
        segment_count,
        char_count,
    })
}

/// Writes formatted export output to `target_path`.
pub fn write_export_file(
    session: &SessionSummary,
    segments: &[SegmentDto],
    format: &str,
    target_path: &Path,
) -> Result<ExportPreviewDto> {
    let preview = format_export(session, segments, format)?;
    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create parent directory {}", parent.display()))?;
    }
    fs::write(target_path, &preview.content)
        .with_context(|| format!("failed to write export file {}", target_path.display()))?;
    Ok(preview)
}
