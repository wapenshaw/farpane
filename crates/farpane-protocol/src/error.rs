/// Why a session cannot continue. Every variant ends the connection.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this is not Apple Screen Sharing: {0}")]
    NotScreenSharing(String),

    #[error("the Mac refused the connection: {0}")]
    Refused(String),

    #[error("the Mac does not offer SRP sign-in (it offers types {offered:?})")]
    SrpNotOffered { offered: Vec<u8> },

    #[error("the Mac offered an untrusted {bits}-bit SRP group")]
    UntrustedGroup { bits: usize },

    #[error("the Mac sent an invalid SRP public key")]
    InvalidServerKey,

    #[error("the Mac asked for {0} password iterations, outside the accepted range")]
    Iterations(u64),

    /// The Mac gives no reason. A missing permission looks the same as a wrong
    /// password, and so does an SRP field this client filled in differently.
    #[error("the Mac refused the sign-in at the {step} step (code {code})")]
    SignInRefused { step: &'static str, code: u32 },

    #[error("the Mac did not prove that it knows this account's password")]
    ServerProofMismatch,

    #[error("the Mac did not start encryption: {0}")]
    EncryptionNotStarted(String),

    #[error("encrypted record {record} failed its integrity check")]
    RecordIntegrity { record: u32 },

    #[error("malformed data from the Mac: {0}")]
    Malformed(String),
}

impl Error {
    pub(crate) fn malformed(what: impl Into<String>) -> Self {
        Self::Malformed(what.into())
    }
}
