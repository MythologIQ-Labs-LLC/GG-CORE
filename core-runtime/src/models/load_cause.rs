//! Private, closed category of why a model load failed (#137/#50 rollback
//! cause, plan R3). Assigned only where the code compares a file's actual
//! SHA-256 digest with the digest the load is bound to; never derived from
//! error text, a tier or a scenario. Crate-private: public error types and
//! signatures are unchanged, and the category travels beside the error.

/// A typed load-failure category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadCause {
    /// The bytes read hash to a digest other than the bound one.
    DigestMismatch,
}

/// An error with its optional typed category (`None`: unattributed).
#[derive(Debug)]
pub(crate) struct Caused<E> {
    pub(crate) error: E,
    pub(crate) cause: Option<LoadCause>,
}

impl<E> Caused<E> {
    /// An error at an actual digest comparison.
    pub(crate) fn digest_mismatch(error: E) -> Self {
        Self {
            error,
            cause: Some(LoadCause::DigestMismatch),
        }
    }

    /// The same category over a converted error.
    pub(crate) fn map<F>(self, convert: impl FnOnce(E) -> F) -> Caused<F> {
        Caused {
            error: convert(self.error),
            cause: self.cause,
        }
    }
}

/// Any other error is unattributed.
impl<E> From<E> for Caused<E> {
    fn from(error: E) -> Self {
        Self { error, cause: None }
    }
}
