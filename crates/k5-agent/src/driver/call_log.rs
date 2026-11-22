//! The stub driver's call log writer: one JSON object per line, appended.
//! Apart from the stub so its test runs in the crate's plain test build.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;

/// Appends `v` as one whole line. The driver thread and a turn's thread
/// both log (a turn's end and the next start_turn come together): one
/// whole line per write, one writer at a time, or two lines interleave and
/// the reader can't parse either.
pub fn append_json_line(path: &Path, v: &Value) {
    static ONE_WRITER: Mutex<()> = Mutex::new(());
    let line = format!("{v}\n");
    let _one = ONE_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The call log is read line by line while two threads write it: every
    /// line written comes back whole.
    #[test]
    fn lines_logged_from_four_threads_at_once_all_parse() {
        let dir = std::env::temp_dir().join(format!("k5-call-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stub.log");
        let _ = std::fs::remove_file(&path);
        let text = "x".repeat(200);
        let writers: Vec<_> = (0..4)
            .map(|w| {
                let (path, text) = (path.clone(), text.clone());
                std::thread::spawn(move || {
                    for i in 0..300 {
                        append_json_line(&path, &json!({"call": "start_turn", "text": text, "writer": w, "i": i}));
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let body = std::fs::read_to_string(&path).unwrap();
        let parsed = body.lines().filter(|l| serde_json::from_str::<Value>(l).is_ok()).count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((body.lines().count(), parsed), (1200, 1200));
    }
}
