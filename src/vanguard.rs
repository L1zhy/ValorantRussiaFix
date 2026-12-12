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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceState {
    Running,
    Stopped,
    Transitional,
    Paused,
    Missing,
    Unavailable,
}

// Win32 SERVICE_STATUS values; an unexpected value is ambiguous.
fn service_status(result: Result<u32, ServiceLookupError>) -> ServiceState {
    match result {
        Ok(1) => ServiceState::Stopped,
        Ok(4) => ServiceState::Running,
        Ok(2 | 3 | 5 | 6) => ServiceState::Transitional,
        Ok(7) => ServiceState::Paused,
        Err(ServiceLookupError::Absent) => ServiceState::Missing,
        Ok(_) | Err(ServiceLookupError::Unknown) => ServiceState::Unavailable,
    }
}

#[derive(Clone, Copy)]
enum ServiceLookupError {
    Absent,
    Unknown,
}

/// Point-in-time read of the official service. A stopped service may be
/// configured to run on demand. No service is opened with write rights.
#[cfg(windows)]
pub fn service_state() -> ServiceState {
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, GetLastError};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
        SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_STATUS,
    };
    use windows_sys::core::w;
    struct ServiceHandle(SC_HANDLE);
    impl Drop for ServiceHandle {
        fn drop(&mut self) {
            unsafe { CloseServiceHandle(self.0) };
        }
    }

    let result = (|| unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return Err(ServiceLookupError::Unknown);
        }
        let manager = ServiceHandle(manager);
        let service = OpenServiceW(manager.0, w!("vgc"), SERVICE_QUERY_STATUS);
        if service.is_null() {
            return Err(if GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST {
                ServiceLookupError::Absent
            } else {
                ServiceLookupError::Unknown
            });
        }
        let service = ServiceHandle(service);
        let mut status = SERVICE_STATUS::default();
        if QueryServiceStatus(service.0, &mut status) == 0 {
            return Err(ServiceLookupError::Unknown);
        }
        Ok(status.dwCurrentState)
    })();
    service_status(result)
}

#[cfg(test)]
mod service_tests {
    use super::*;
    #[test]
    fn only_observed_service_states_are_reported() {
        assert_eq!(service_status(Ok(1)), ServiceState::Stopped);
        assert_eq!(service_status(Ok(4)), ServiceState::Running);
        for pending in [2, 3, 5, 6] {
            assert_eq!(service_status(Ok(pending)), ServiceState::Transitional);
        }
        assert_eq!(service_status(Ok(7)), ServiceState::Paused);
        assert_eq!(service_status(Ok(0)), ServiceState::Unavailable);
        assert_eq!(
            service_status(Err(ServiceLookupError::Unknown)),
            ServiceState::Unavailable
        );
        assert_eq!(
            service_status(Err(ServiceLookupError::Absent)),
            ServiceState::Missing
        );
    }
}
