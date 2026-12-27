//! Keeps what Java and the loader print outside the game's log. When Java
//! refuses to start there is no latest.log, and this is the only evidence.

use crate::storage::safe_join;
use std::{collections::VecDeque, io::{self, Read, Write}, path::{Path, PathBuf}, sync::Mutex};

const MAX_LINES: usize = 400;
const MAX_BYTES: usize = 48 * 1024;
const LINE_BYTES: usize = 4 * 1024;
const FOLDER: &str = "java-output";

#[derive(Default)]
pub(crate) struct JavaOutput(Mutex<(VecDeque<String>, usize)>);

/// One pipe's position: a Log4j event spans several lines of one stream.
#[derive(Default)]
pub(crate) struct Stream { in_event: bool }

impl JavaOutput {
    /// Minecraft repeats its whole log on the console as XML events. Those lines are in latest.log.
    pub(crate) fn push(&self, stream: &mut Stream, line: &str) {
        let start = line.trim_start();
        if start.starts_with("<log4j:Event") { stream.in_event = true; }
        if stream.in_event {
            if line.contains("</log4j:Event>") { stream.in_event = false; }
            return;
        }
        if start.is_empty() { return; }
        // Half a credential no longer looks like one. Shorter lines are masked when they are saved.
        let masked = (line.len() > LINE_BYTES).then(|| crate::redaction::redact(line));
        let line = masked.as_deref().unwrap_or(line);
        let mut end = line.len().min(LINE_BYTES);
        while !line.is_char_boundary(end) { end -= 1; }
        let mut kept = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let (lines, bytes) = &mut *kept;
        *bytes += end;
        lines.push_back(line[..end].to_owned());
        while lines.len() > MAX_LINES || *bytes > MAX_BYTES {
            let Some(old) = lines.pop_front() else { break };
            *bytes -= old.len();
        }
    }

    /// `started` is the instance's `last_played`: it tells this start from the next one.
    pub(crate) fn save(&self, data: &Path, instance: &str, started: &str) -> Result<(), String> {
        let text = {
            let kept = self.0.lock().unwrap_or_else(|p| p.into_inner());
            kept.0.iter().map(|line| crate::redaction::redact(line)).collect::<Vec<_>>().join("\n")
        };
        if text.is_empty() { return Ok(()); }
        let path = path(data, instance)?;
        std::fs::create_dir_all(path.parent().ok_or("输出目录无效")?).map_err(|e| e.to_string())?;
        let part = path.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
        std::fs::File::create_new(&part).and_then(|mut file| file.write_all(format!("{started}\n{text}").as_bytes()))
            .and_then(|()| crate::storage::retry_transient_io(|| std::fs::rename(&part, &path)))
            .map_err(|e| { let _ = std::fs::remove_file(&part); e.to_string() })
    }
}

fn path(data: &Path, instance: &str) -> Result<PathBuf, String> {
    if instance.is_empty() || instance.len() > 128 || !instance.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return Err("实例 ID 无效".into());
    }
    safe_join(data, &format!("{FOLDER}/{instance}.log"))
}

/// The output of the start at `started`, if that start failed.
pub(crate) fn read(data: &Path, instance: &str, started: &str) -> Option<(PathBuf, String)> {
    // Masking can make a line longer, but not many times as long.
    const LIMIT: usize = 4 * MAX_BYTES;
    let path = path(data, instance).ok()?;
    let mut text = String::new();
    std::fs::File::open(&path).ok()?.take(LIMIT as u64 + 1).read_to_string(&mut text).ok()?;
    let (start, text) = text.split_once('\n').filter(|_| text.len() <= LIMIT)?;
    (start == started && !text.is_empty()).then(|| (path, text.to_owned()))
}

/// Called with the profile lock held before any game writers can start.
pub(crate) fn clear_abandoned_parts(data: &Path) {
    let Ok(entries) = safe_join(data, FOLDER).map_err(io::Error::other).and_then(std::fs::read_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((id, token)) = name.to_str().and_then(|s| s.strip_suffix(".part"))
            .and_then(|stem| stem.rsplit_once('.')) else { continue };
        if path(data, id).is_ok() && uuid::Uuid::parse_str(token).is_ok() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Tidies up after earlier starts and deleted instances. What is left is never read, see `read`.
pub(crate) fn clear(data: &Path, instance: Option<&str>, known: &[String]) {
    let Ok(entries) = safe_join(data, FOLDER).map_err(io::Error::other).and_then(std::fs::read_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((id, "log")) = name.rsplit_once('.') else { continue };
        if instance == Some(id) || !known.iter().any(|own| own == id) {
            let _ = crate::storage::retry_transient_io(|| std::fs::remove_file(entry.path()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "2026-12-24T11:00:00+00:00";

    fn data() -> PathBuf {
        std::env::temp_dir().join(format!("vx-java-output-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn keeps_what_java_says_and_leaves_the_games_log_out() {
        let (output, mut out, mut err) = (JavaOutput::default(), Stream::default(), Stream::default());
        output.push(&mut err, "Unrecognized VM option 'UseZGCC'");
        output.push(&mut out, "<log4j:Event logger=\"net.minecraft.client.main.Main\" level=\"INFO\">");
        // The other pipe can speak while an event is still being written.
        output.push(&mut err, "Error: Could not create the Java Virtual Machine.");
        output.push(&mut out, "  <log4j:Message><![CDATA[Setting user: Aurora]]></log4j:Message>");
        output.push(&mut out, "</log4j:Event>");
        output.push(&mut out, "# A fatal error has been detected by the Java Runtime Environment:");
        let data = data();
        output.save(&data, "vx-1", START).unwrap();
        let (path, text) = read(&data, "vx-1", START).unwrap();
        assert!(path.ends_with("java-output/vx-1.log"));
        assert_eq!(text.lines().collect::<Vec<_>>(), ["Unrecognized VM option 'UseZGCC'", "Error: Could not create the Java Virtual Machine.",
            "# A fatal error has been detected by the Java Runtime Environment:"]);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn output_of_another_start_is_never_read() {
        let (output, data) = (JavaOutput::default(), data());
        output.push(&mut Stream::default(), "Unrecognized VM option 'UseZGCC'");
        output.save(&data, "vx-1", START).unwrap();
        assert!(read(&data, "vx-1", START).is_some());
        // The file could not be removed at the next start.
        assert!(read(&data, "vx-1", "2026-12-24T12:00:00+00:00").is_none());
        // Something else made it far larger than this launcher ever writes it.
        std::fs::write(data.join(FOLDER).join("vx-1.log"), format!("{START}\n{}", "x".repeat(4 << 20))).unwrap();
        assert!(read(&data, "vx-1", START).is_none());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn saving_never_writes_into_a_file_that_is_there() {
        let (output, data) = (JavaOutput::default(), data());
        output.push(&mut Stream::default(), "Error: A fatal exception has occurred.");
        let other = data.join("other.txt");
        std::fs::create_dir_all(data.join(FOLDER)).unwrap();
        std::fs::write(&other, "mine").unwrap();
        std::fs::hard_link(&other, data.join(FOLDER).join("vx-1.part")).unwrap();
        output.save(&data, "vx-1", START).unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        assert!(read(&data, "vx-1", START).is_some());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_long_line_is_masked_before_it_is_cut() {
        let secret = format!("fixture{}", uuid::Uuid::new_v4().simple());
        crate::redaction::register_secret(&secret);
        let (output, data) = (JavaOutput::default(), data());
        output.push(&mut Stream::default(), &format!("{} {secret} {}", "x".repeat(LINE_BYTES - 20), "y".repeat(99)));
        output.save(&data, "vx-1", START).unwrap();
        let text = read(&data, "vx-1", START).unwrap().1;
        assert!(text.starts_with("xxx") && !text.contains(&secret[..12]), "{}", &text[LINE_BYTES - 40..]);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn aurora_cleanup_preserves_another_games_pending_output() {
        let data = data();
        let part = path(&data, "Aurora").unwrap().with_extension(format!("{}.part", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, b"pending").unwrap();
        clear(&data, Some("other"), &["Aurora".into()]);
        assert!(part.exists());
        clear_abandoned_parts(&data);
        assert!(!part.exists());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn stays_small_and_belongs_to_one_start() {
        let (output, mut stream) = (JavaOutput::default(), Stream::default());
        for i in 0..2000 { output.push(&mut stream, &format!("line {i} {}", "界".repeat(2000))); }
        let data = data();
        output.save(&data, "vx-1", START).unwrap();
        output.save(&data, "vx-2", START).unwrap();
        output.save(&data, "vx-deleted", START).unwrap();
        let text = read(&data, "vx-1", START).unwrap().1;
        assert!(text.len() <= MAX_BYTES + MAX_LINES && text.contains("line 1999"));
        clear(&data, Some("vx-1"), &["vx-1".into(), "vx-2".into()]);
        assert!(read(&data, "vx-1", START).is_none() && read(&data, "vx-deleted", START).is_none() && read(&data, "vx-2", START).is_some());
        assert!(output.save(&data, "../vx", START).is_err());
        std::fs::remove_dir_all(data).unwrap();
    }
}
