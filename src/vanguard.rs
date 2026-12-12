//! Vanguard information, not an update policy.
//!
//! A past download, failure or cancellation in Riot's logs says nothing about
//! what the current session needs. Only Riot Client should make that decision.
//! Expose the local service file's version as text, never an update target.

type Version = [u16; 4];

pub fn display_version(version: Version) -> String {
    let [major, minor, build, revision] = version;
    format!("{major}.{minor}.{build}.{revision}")
}

fn file_label(version: Option<Version>) -> Option<String> {
    version.filter(|v| *v != [0; 4]).map(display_version)
}

/// `None` means unknown, not that Vanguard is missing or out of date.
#[cfg(windows)]
pub fn local_version() -> Option<String> {
    file_label(crate::windows::vanguard_version())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_or_empty_file_version_is_unknown() {
        assert_eq!(file_label(None), None);
        assert_eq!(file_label(Some([0; 4])), None);
    }

    #[test]
    fn shows_only_the_observed_file_version_without_a_verdict() {
        for (observed, expected) in [
            ([1, 19, 3, 23], "1.19.3.23"),
            ([1, 19, 4, 7], "1.19.4.7"),
            ([1, 20, 0, u16::MAX], "1.20.0.65535"),
        ] {
            assert_eq!(file_label(Some(observed)).as_deref(), Some(expected));
        }
    }
}
