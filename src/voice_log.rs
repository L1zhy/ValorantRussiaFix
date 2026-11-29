use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;

use crate::locale::text;

#[derive(Default)]
struct VoiceLog {
    device_errors: usize,
    session_errors: usize,
    team: Channel,
    party: Channel,
}

#[derive(Default, PartialEq)]
enum Channel {
    #[default]
    Unseen,
    Pending,
    Connected,
    Failed,
}

impl Channel {
    fn label(&self) -> &'static str {
        match self {
            Self::Unseen => text("Попыток входа нет", "No join attempts logged"),
            Self::Pending => text(
                "Вход начат, результат не записан",
                "Join started, no result logged",
            ),
            Self::Connected => text("Вход подтверждён", "Join confirmed"),
            Self::Failed => text("Ошибка подключения", "Connection failed"),
        }
    }
}

fn scan(reader: impl BufRead) -> io::Result<VoiceLog> {
    let mut log = VoiceLog::default();
    for line in reader.lines() {
        let line = line?;
        if line.contains("LogAresSettings: Error: SetStringSettingFromIndex")
            && ["microphone", "микрофон"]
                .iter()
                .any(|name| line.to_lowercase().contains(name))
        {
            log.device_errors += 1;
        }
        if line.contains("LogRiotGamesApiClient: Error:") && line.contains("voice-chat:") {
            log.session_errors += 1;
        }
        if let Some(event) = line
            .split_once("LogRNetVoiceManager:")
            .map(|(_, event)| event.trim())
        {
            let channel = if event.contains("(Team)") {
                &mut log.team
            } else if event.contains("(Party)") {
                &mut log.party
            } else {
                continue;
            };
            if event.starts_with("StartJoinRoom") {
                *channel = Channel::Pending;
            } else if event.starts_with("HandleConnectionSuccess") {
                *channel = Channel::Connected;
            } else if event.starts_with("HandleConnectionFailure") {
                *channel = Channel::Failed;
            }
        }
    }
    Ok(log)
}

pub fn check() -> u8 {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        eprintln!(
            "{}",
            text(
                "Переменная LOCALAPPDATA недоступна.",
                "LOCALAPPDATA is unavailable."
            )
        );
        return 1;
    };
    let path = PathBuf::from(local).join(r"VALORANT\Saved\Logs\ShooterGame.log");
    let result = File::open(&path).and_then(|file| {
        let size = file.metadata()?.len();
        scan(BufReader::new(file.take(size)))
    });
    let log = match result {
        Ok(log) => log,
        Err(error) => {
            eprintln!(
                "{}: {error}",
                text(
                    "Не удалось прочитать лог VALORANT",
                    "Could not read the VALORANT log"
                )
            );
            return 1;
        }
    };

    println!(
        "{}",
        text(
            "Последний лог VALORANT (ShooterGame.log)",
            "Latest VALORANT log (ShooterGame.log)"
        )
    );
    println!(
        "{}: {}",
        text("Ошибки выбора микрофона", "Microphone selection errors"),
        log.device_errors
    );
    println!(
        "{}: {}",
        text("Ошибки голосовых сессий", "Voice session errors"),
        log.session_errors
    );
    println!(
        "{}: {}",
        text("Командный чат", "Team voice"),
        log.team.label()
    );
    println!(
        "{}: {}",
        text("Чат группы", "Party voice"),
        log.party.label()
    );
    println!(
        "{}",
        text(
            "Проверка читает журнал. Слышимость проверьте в VALORANT через «Проверку микрофона».",
            "This check reads the log. Use the VALORANT Loopback Test to verify audio."
        )
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_recorded_device_error_and_latest_channel_attempt() {
        let log = scan(&b"LogRNetVoiceManager: HandleConnectionSuccess (Team)\n\
            LogRNetVoiceManager: StartJoinRoom (Team)\n\
            LogRNetVoiceManager: HandleConnectionSuccess (Party)\n\
            LogAresSettings: Error: SetStringSettingFromIndex: index, string: 0 fifine Microphone.\n\
            LogRiotGamesApiClient: Error: voice-chat: Session not found.\n"[..]).unwrap();
        assert!(log.team == Channel::Pending);
        assert!(log.party == Channel::Connected);
        assert_eq!(log.device_errors, 1);
        assert_eq!(log.session_errors, 1);
    }
}
