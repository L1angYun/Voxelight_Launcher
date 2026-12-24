//! What a proxy setting or a connection through it can report.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    InvalidMode,
    InvalidScheme,
    InvalidHost,
    InvalidPort,
    InvalidGameMode,
    InvalidCredentials,
    SaveEndpointFirst,
    TlsInheritance,
    Authentication,
    Connection,
    TestUnavailable,
    Tls,
    Timeout,
}

impl Error {
    pub(crate) fn is_code(code: &str) -> bool {
        [
            Self::InvalidMode,
            Self::InvalidScheme,
            Self::InvalidHost,
            Self::InvalidPort,
            Self::InvalidGameMode,
            Self::InvalidCredentials,
            Self::SaveEndpointFirst,
            Self::TlsInheritance,
            Self::Authentication,
            Self::Connection,
            Self::TestUnavailable,
            Self::Tls,
            Self::Timeout,
        ]
        .iter()
        .any(|error| error.code() == code)
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidMode => "proxy.invalidMode",
            Self::InvalidScheme => "proxy.invalidScheme",
            Self::InvalidHost => "proxy.invalidHost",
            Self::InvalidPort => "proxy.invalidPort",
            Self::InvalidGameMode => "proxy.invalidGameMode",
            Self::InvalidCredentials => "proxy.invalidCredentials",
            Self::SaveEndpointFirst => "proxy.saveEndpointFirst",
            Self::TlsInheritance => "proxy.tlsInheritance",
            Self::Authentication => "proxy.authentication",
            Self::Connection => "proxy.connection",
            Self::TestUnavailable => "proxy.testUnavailable",
            Self::Tls => "proxy.tls",
            Self::Timeout => "proxy.timeout",
        }
    }
}

impl From<Error> for super::AppError {
    fn from(error: Error) -> Self {
        Self::new(error.code())
    }
}
