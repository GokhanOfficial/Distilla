/// An error the frontend can localize via `key` (see `errors.*` in web i18n).
#[derive(Debug)]
pub struct KeyedError {
    pub key: &'static str,
    msg: String,
}

impl KeyedError {
    pub fn new(key: &'static str, msg: impl Into<String>) -> Self {
        Self {
            key,
            msg: msg.into(),
        }
    }
}

impl std::fmt::Display for KeyedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for KeyedError {}

/// A failed external tool: the full `detail` goes to the log, the client gets `message`.
pub fn tool_failed(
    key: &'static str,
    message: &str,
    detail: impl std::fmt::Display,
) -> anyhow::Error {
    tracing::warn!("{message}: {detail}");
    KeyedError::new(key, message).into()
}

pub fn error_key(err: &anyhow::Error) -> Option<&'static str> {
    err.downcast_ref::<KeyedError>().map(|e| e.key)
}
