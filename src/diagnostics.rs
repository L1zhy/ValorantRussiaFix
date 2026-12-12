//! One explicit HTTPS request. Never changes DNS, uses candidate addresses, or performs repair.

use curl::easy::Easy;
use std::time::Duration;

const CONFIG_URL: &str = "https://clientconfig.rpg.riotgames.com/api/v1/config/public?app=Riot%20Client&patchline=KeystoneFoundationLiveWin&namespace=keystone.self_update";
const MAX_BODY_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionResult {
    Reachable,
    HttpStatus(u32),
    Unavailable,
}

pub fn check_connection() -> ConnectionResult {
    let mut request = Easy::new();
    if setup(&mut request).is_err() {
        return ConnectionResult::Unavailable;
    }
    let mut received = 0usize;
    let result = {
        let mut transfer = request.transfer();
        if transfer
            .write_function(|chunk| {
                received = received.saturating_add(chunk.len());
                Ok(if received > MAX_BODY_BYTES {
                    0
                } else {
                    chunk.len()
                })
            })
            .is_err()
        {
            return ConnectionResult::Unavailable;
        }
        transfer.perform()
    };
    classify(
        result.is_ok(),
        request.response_code().unwrap_or(0),
        received,
    )
}

fn setup(request: &mut Easy) -> Result<(), curl::Error> {
    request.url(CONFIG_URL)?;
    request.connect_timeout(Duration::from_secs(5))?;
    request.timeout(Duration::from_secs(10))?;
    request.follow_location(false)?;
    request.ssl_verify_peer(true)?;
    request.ssl_verify_host(true)?;
    Ok(())
}

fn classify(complete: bool, code: u32, bytes: usize) -> ConnectionResult {
    match (complete, code, bytes) {
        (true, 200, 1..=MAX_BODY_BYTES) => ConnectionResult::Reachable,
        (true, 201..=599, _) => ConnectionResult::HttpStatus(code),
        _ => ConnectionResult::Unavailable,
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub enum Resource {
    RiotStatus,
    RiotRepair,
    RiotVoice,
    RiotVanguard,
    RiotVal,
    RiotVan5001,
    SoundSettings,
    MicSettings,
    AppReleases,
}

#[cfg(windows)]
pub fn open_resource(resource: Resource) -> std::io::Result<()> {
    use crate::locale::text;
    let url = match resource {
        Resource::RiotStatus => text(
            "https://status.riotgames.com/?locale=ru_RU&product=valorant",
            "https://status.riotgames.com/?locale=en_US&product=valorant",
        ),
        Resource::RiotRepair => text(
            "https://support.riotgames.com/ru-ru/riot/connectivity/riot-client-full-repair-tool",
            "https://support.riotgames.com/en-us/riot/connectivity/riot-client-full-repair-tool",
        ),
        Resource::RiotVoice => text(
            "https://support.riotgames.com/ru-ru/valorant/gameplay/valorant-voice-chat-troubleshooting",
            "https://support.riotgames.com/en-us/valorant/gameplay/valorant-voice-chat-troubleshooting",
        ),
        Resource::RiotVanguard => text(
            "https://support.riotgames.com/ru-ru/riot/performance/vanguard-error-codes",
            "https://support.riotgames.com/en-us/riot/performance/vanguard-error-codes",
        ),
        Resource::RiotVal => text(
            "https://support.riotgames.com/ru-ru/valorant/performance/error-codes-and-solutions-in-valorant",
            "https://support.riotgames.com/en-us/valorant/performance/error-codes-and-solutions-in-valorant",
        ),
        Resource::RiotVan5001 => text(
            "https://support.riotgames.com/ru-ru/riot/performance/error-van-5001",
            "https://support.riotgames.com/en-us/riot/performance/error-van-5001",
        ),
        Resource::SoundSettings => "ms-settings:sound",
        Resource::MicSettings => "ms-settings:privacy-microphone",
        Resource::AppReleases => crate::app_update::RELEASES,
    };
    crate::windows::open_uri(url)
}

#[cfg(windows)]
pub fn pick_folder() -> std::io::Result<Option<std::path::PathBuf>> {
    crate::windows::pick_profile_folder()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_completed_nonempty_https_response_has_narrow_meaning() {
        assert_eq!(classify(true, 200, 42), ConnectionResult::Reachable);
        for code in [204, 301, 401, 403, 429, 500, 503] {
            assert_eq!(classify(true, code, 16), ConnectionResult::HttpStatus(code));
        }
        assert_eq!(classify(true, 200, 0), ConnectionResult::Unavailable);
        assert_eq!(classify(false, 200, 42), ConnectionResult::Unavailable);
        assert_eq!(classify(false, 0, 0), ConnectionResult::Unavailable);
    }
}
