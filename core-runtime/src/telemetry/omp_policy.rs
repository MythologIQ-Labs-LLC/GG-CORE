//! Sanitised observation of the OpenMP wait policy the serving process
//! inherited (#184, plan R3). Read-only: the daemon never writes
//! `OMP_WAIT_POLICY`, because the OpenMP runtime (MSVC `vcomp140.dll`,
//! `libgomp`) can initialise before `main` and only a value present at
//! process creation is known to apply. The launcher or supervisor sets it
//! before spawn; embedders own their process environment. The raw value is
//! never reported, only a closed category and its origin.

use std::ffi::OsStr;

/// The closed category of an inherited `OMP_WAIT_POLICY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmpWaitPolicy {
    /// Not set: the OpenMP runtime's own default (active spinning on MSVC).
    Absent,
    /// `PASSIVE` (ASCII case-insensitive, surrounding whitespace ignored).
    Passive,
    /// `ACTIVE` (ASCII case-insensitive, surrounding whitespace ignored).
    Active,
    /// Any other value, including empty.
    Other,
    /// Not valid Unicode.
    NonUnicode,
}

impl OmpWaitPolicy {
    /// Classify a value as read from the environment.
    pub fn classify(value: Option<&OsStr>) -> Self {
        let Some(value) = value else {
            return Self::Absent;
        };
        let Some(text) = value.to_str() else {
            return Self::NonUnicode;
        };
        match text.trim() {
            t if t.eq_ignore_ascii_case("passive") => Self::Passive,
            t if t.eq_ignore_ascii_case("active") => Self::Active,
            _ => Self::Other,
        }
    }

    /// Stable lower-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Passive => "passive",
            Self::Active => "active",
            Self::Other => "other",
            Self::NonUnicode => "non_unicode",
        }
    }

    /// `inherited` when the process received a value, else `absent`.
    pub fn origin(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            _ => "inherited",
        }
    }
}

/// One startup line for the serving process, from a single read.
pub fn describe_from_env() -> String {
    describe(OmpWaitPolicy::classify(
        std::env::var_os("OMP_WAIT_POLICY").as_deref(),
    ))
}

/// The startup line for `policy` (category and origin, never the value).
pub fn describe(policy: OmpWaitPolicy) -> String {
    format!(
        "OpenMP wait policy: {} (origin={})",
        policy.as_str(),
        policy.origin()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_map_to_the_closed_categories() {
        let cases: [(Option<&str>, OmpWaitPolicy); 8] = [
            (None, OmpWaitPolicy::Absent),
            (Some("PASSIVE"), OmpWaitPolicy::Passive),
            (Some(" passive "), OmpWaitPolicy::Passive),
            (Some("Active"), OmpWaitPolicy::Active),
            (Some(""), OmpWaitPolicy::Other),
            (Some("TURBO"), OmpWaitPolicy::Other),
            (Some("passive,active"), OmpWaitPolicy::Other),
            (Some("ACTIVE "), OmpWaitPolicy::Active),
        ];
        for (value, want) in cases {
            assert_eq!(OmpWaitPolicy::classify(value.map(OsStr::new)), want);
        }
    }

    #[test]
    fn the_report_names_category_and_origin_never_the_value() {
        let secret = "ACTIVE-but-a-private-marker";
        let line = describe(OmpWaitPolicy::classify(Some(OsStr::new(secret))));
        assert_eq!(line, "OpenMP wait policy: other (origin=inherited)");
        assert!(!line.contains("marker"));
        let absent = describe(OmpWaitPolicy::Absent);
        assert_eq!(absent, "OpenMP wait policy: absent (origin=absent)");
    }

    #[cfg(windows)]
    #[test]
    fn invalid_unicode_is_its_own_category() {
        use std::os::windows::ffi::OsStringExt;
        let value = std::ffi::OsString::from_wide(&[0xD800]);
        let policy = OmpWaitPolicy::classify(Some(&value));
        assert_eq!(policy, OmpWaitPolicy::NonUnicode);
        assert_eq!(policy.origin(), "inherited");
    }

    #[cfg(unix)]
    #[test]
    fn invalid_unicode_is_its_own_category() {
        use std::os::unix::ffi::OsStrExt;
        let value = OsStr::from_bytes(&[0xff]);
        let policy = OmpWaitPolicy::classify(Some(value));
        assert_eq!(policy, OmpWaitPolicy::NonUnicode);
        assert_eq!(policy.origin(), "inherited");
    }
}
