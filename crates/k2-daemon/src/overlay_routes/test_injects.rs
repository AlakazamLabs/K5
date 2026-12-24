//! What a test reads back of the lines this module types into sessions.

#[cfg(test)]
static TEST_INJECTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub(super) fn record_test_inject(line: &str) {
    #[cfg(test)]
    if let Ok(mut g) = TEST_INJECTS.lock() {
        g.push(line.to_string());
    }
    let _ = line;
}

#[cfg(test)]
pub(crate) fn recorded_injects() -> Vec<String> {
    TEST_INJECTS.lock().map(|g| g.clone()).unwrap_or_default()
}
