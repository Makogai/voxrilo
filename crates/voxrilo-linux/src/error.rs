/// Anything that went wrong while talking to the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

pub(crate) type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

macro_rules! convert {
    ($($from:ty),* $(,)?) => {
        $(impl From<$from> for Error {
            fn from(e: $from) -> Self {
                Self(e.to_string())
            }
        })*
    };
}

convert!(
    std::io::Error,
    rustix::io::Errno,
    x11rb::errors::ConnectError,
    x11rb::errors::ConnectionError,
    x11rb::errors::ReplyError,
    x11rb::errors::ReplyOrIdError,
    zbus::Error,
    zbus::fdo::Error,
    zbus::zvariant::Error,
);
