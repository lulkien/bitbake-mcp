//! Compact, log-derived facts for `job_wait`: the latest BitBake task-progress
//! line and the tail of a failed job's output. Only the end of the log is read,
//! so polling a multi-megabyte log stays cheap.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// How much of the log's end is scanned.
const SCAN_BYTES: u64 = 64 * 1024;
/// Lines of error output returned for a failed job.
pub(super) const ERROR_TAIL_LINES: usize = 30;
/// Longest line (chars) returned.
const LINE_CAP: usize = 300;

fn read_tail(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(SCAN_BYTES))).ok()?;
    let mut buf = Vec::new();
    file.take(SCAN_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The last `Currently N running tasks (X of Y)` line in `text`.
fn last_progress(text: &str) -> Option<String> {
    text.rsplit(['\n', '\r'])
        .map(str::trim)
        .find(|line| line.starts_with("Currently ") && line.contains("running tasks"))
        .map(|line| line.trim_end_matches(':').to_string())
}

/// The last `n` non-empty lines of `text`, each cut to `LINE_CAP` chars.
fn last_lines(text: &str, n: usize) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .take(n)
        .map(|line| line.chars().take(LINE_CAP).collect())
        .collect();
    lines.reverse();
    lines.join("\n")
}

pub(super) async fn progress_line(log: Option<&Path>) -> Option<String> {
    let path = log?.to_path_buf();
    tokio::task::spawn_blocking(move || read_tail(&path).and_then(|t| last_progress(&t)))
        .await
        .ok()
        .flatten()
}

/// Tail of the failed job's output: the log when there is one, else `fallback`
/// (the inline stderr/stdout of a command that never produced a log).
pub(super) async fn error_tail(log: Option<&Path>, fallback: Option<&str>) -> Option<String> {
    let from_log = match log {
        Some(path) => {
            let path = path.to_path_buf();
            tokio::task::spawn_blocking(move || read_tail(&path))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    let tail = last_lines(from_log.as_deref().or(fallback)?, ERROR_TAIL_LINES);
    (!tail.is_empty()).then_some(tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_picks_last_currently_line() {
        let text = "NOTE: x\nCurrently 2 running tasks (10 of 99):\n0: a do_compile\r\
                    Currently 1 running tasks (11 of 99):\n0: b do_fetch\n";
        assert_eq!(
            last_progress(text).as_deref(),
            Some("Currently 1 running tasks (11 of 99)")
        );
        assert_eq!(last_progress("nothing here"), None);
    }

    #[test]
    fn tail_keeps_last_n_nonempty_lines() {
        let text: String = (1..=40).map(|i| format!("l{i}\n\n")).collect();
        let tail = last_lines(&text, 30);
        assert_eq!(tail.lines().count(), 30);
        assert!(tail.starts_with("l11") && tail.ends_with("l40"));
    }
}
