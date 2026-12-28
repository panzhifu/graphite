//! Bounded-memory streaming output accumulator with tail truncation and full
//! output spill to a temporary file.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

/// Result of finishing an output accumulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccumulatedOutput {
    pub content: String,
    pub truncated: bool,
    pub full_output_path: Option<PathBuf>,
    pub total_lines: usize,
    pub total_bytes: usize,
}

/// Streams chunks into a bounded tail buffer while writing the complete output
/// to a temporary file. The temporary file is removed when the output fits in
/// the returned tail; otherwise its path is reported for later reads.
pub struct OutputAccumulator {
    max_lines: usize,
    max_bytes: usize,
    tail: Vec<u8>,
    tail_limit: usize,
    total_bytes: usize,
    total_newlines: usize,
    last_byte: Option<u8>,
    file: Option<FullOutputFile>,
}

struct FullOutputFile {
    path: PathBuf,
    file: File,
    failed: bool,
}

impl OutputAccumulator {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        let max_lines = max_lines.max(1);
        let max_bytes = max_bytes.max(1);
        let tail_limit = max_bytes.saturating_mul(2).max(64 * 1024);
        Self {
            max_lines,
            max_bytes,
            tail: Vec::new(),
            tail_limit,
            total_bytes: 0,
            total_newlines: 0,
            last_byte: None,
            file: create_full_output_file(),
        }
    }

    pub fn append(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        self.total_newlines += chunk.iter().filter(|byte| **byte == b'\n').count();
        self.last_byte = chunk.last().copied();
        if let Some(file) = &mut self.file
            && !file.failed
            && file.file.write_all(chunk).is_err()
        {
            file.failed = true;
        }
        self.tail.extend_from_slice(chunk);
        if self.tail.len() > self.tail_limit {
            let excess = self.tail.len() - self.tail_limit;
            self.tail.drain(0..excess);
        }
    }

    /// Non-destructive view of the current tail and truncated status while a
    /// job is still running.
    pub(crate) fn snapshot(&self) -> AccumulatedOutput {
        let dropped_before_tail = self.total_bytes > self.tail.len();
        let text = String::from_utf8_lossy(&self.tail).into_owned();
        let (content, cut) = truncate_tail(&text, self.max_lines, self.max_bytes);
        let truncated = dropped_before_tail || cut;
        let full_output_path = if truncated {
            self.file
                .as_ref()
                .filter(|file| !file.failed)
                .map(|file| file.path.clone())
        } else {
            None
        };
        AccumulatedOutput {
            content,
            truncated,
            full_output_path,
            total_lines: line_count(self.total_bytes, self.total_newlines, self.last_byte),
            total_bytes: self.total_bytes,
        }
    }

    pub fn finish(self) -> AccumulatedOutput {
        let Self {
            max_lines,
            max_bytes,
            tail,
            total_bytes,
            total_newlines,
            last_byte,
            file,
            ..
        } = self;
        let dropped_before_tail = total_bytes > tail.len();
        let text = String::from_utf8_lossy(&tail).into_owned();
        let (content, cut) = truncate_tail(&text, max_lines, max_bytes);
        let truncated = dropped_before_tail || cut;
        let total_lines = line_count(total_bytes, total_newlines, last_byte);
        let full_output_path = match file {
            Some(mut file) => {
                if truncated && !file.failed {
                    let _ = file.file.flush();
                    Some(file.path)
                } else {
                    drop(file.file);
                    let _ = std::fs::remove_file(&file.path);
                    None
                }
            }
            None => None,
        };
        AccumulatedOutput {
            content,
            truncated,
            full_output_path,
            total_lines,
            total_bytes,
        }
    }
}

fn line_count(total_bytes: usize, total_newlines: usize, last_byte: Option<u8>) -> usize {
    if total_bytes == 0 {
        0
    } else if last_byte == Some(b'\n') {
        total_newlines
    } else {
        total_newlines + 1
    }
}

fn create_full_output_file() -> Option<FullOutputFile> {
    let dir = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    for _ in 0..8 {
        let sequence = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "graphite-shell-{}-{nanos}-{sequence}.log",
            std::process::id()
        ));
        match OpenOptions::new().create_new(true).write(true).open(&path) {
            Ok(file) => {
                return Some(FullOutputFile {
                    path,
                    file,
                    failed: false,
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Keep the trailing `max_lines` lines and at most `max_bytes` bytes. Returns
/// the retained text and whether anything was dropped.
fn truncate_tail(text: &str, max_lines: usize, max_bytes: usize) -> (String, bool) {
    let mut truncated = false;
    let mut kept = text.to_owned();
    let lines: Vec<&str> = kept.split_inclusive('\n').collect();
    if lines.len() > max_lines {
        let start = lines.len() - max_lines;
        kept = lines[start..].concat();
        truncated = true;
    }
    if kept.len() > max_bytes {
        truncated = true;
        let mut start = kept.len() - max_bytes;
        while start < kept.len() && !kept.is_char_boundary(start) {
            start += 1;
        }
        kept = kept[start..].to_owned();
    }
    (kept, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_short_output_without_spill_file() {
        let mut accumulator = OutputAccumulator::new(2000, 50 * 1024);
        accumulator.append(b"hello\nworld\n");
        let output = accumulator.finish();
        assert_eq!(output.content, "hello\nworld\n");
        assert!(!output.truncated);
        assert!(output.full_output_path.is_none());
        assert_eq!(output.total_bytes, 12);
        assert_eq!(output.total_lines, 2);
    }

    #[test]
    fn truncates_tail_by_lines_and_spills_full_output() {
        let mut accumulator = OutputAccumulator::new(3, 64 * 1024);
        let full = "one\ntwo\nthree\nfour\nfive\n";
        accumulator.append(full.as_bytes());
        let output = accumulator.finish();
        assert!(output.truncated);
        assert_eq!(output.content, "three\nfour\nfive\n");
        let path = output.full_output_path.expect("spill file path");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), full);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn truncates_tail_by_bytes_on_char_boundary() {
        let mut accumulator = OutputAccumulator::new(100, 5);
        accumulator.append("你好世界\n".as_bytes());
        let output = accumulator.finish();
        assert!(output.truncated);
        assert!(output.content.len() <= 5);
        let path = output.full_output_path.expect("spill file path");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn trims_tail_buffer_while_streaming() {
        let mut accumulator = OutputAccumulator::new(2, 16);
        for index in 0..20_000 {
            accumulator.append(format!("line-{index}\n").as_bytes());
        }
        let output = accumulator.finish();
        assert!(output.truncated);
        assert!(output.content.ends_with("line-19999\n"));
        assert!(output.content.lines().count() <= 2);
        let path = output.full_output_path.expect("spill file path");
        let full = std::fs::read_to_string(&path).unwrap();
        assert!(full.ends_with("line-19999\n"));
        assert!(full.starts_with("line-0\n"));
        let _ = std::fs::remove_file(path);
    }
}
