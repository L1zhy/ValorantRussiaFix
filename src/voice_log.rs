use crate::locale::text;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

const WINDOW: usize = 2 * 1024 * 1024;
const MAX_LINE: usize = 32 * 1024;
const DAY: Duration = Duration::from_secs(86_400);

#[derive(Default, Debug, PartialEq)]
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
            Self::Unseen => text("нет записи", "no record"),
            Self::Pending => text("нет результата входа", "join result unknown"),
            Self::Connected => text("вход подтверждён", "join confirmed"),
            Self::Failed => text("ошибка входа", "join failed"),
        }
    }
}

#[derive(Default)]
struct VoiceLog {
    device_errors: usize,
    session_errors: usize,
    team: Channel,
    party: Channel,
    partial: bool,
}

// Only parse a known logger at the start of the line, optionally after
// Unreal's [timestamp][frame] fields. A marker quoted in chat is not an event.
fn message(mut line: &str) -> &str {
    line = line.trim_start_matches('\u{feff}').trim_start();
    for _ in 0..2 {
        let Some((field, rest)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            break;
        };
        if !field
            .bytes()
            .all(|b| b.is_ascii_digit() || b" .:-".contains(&b))
        {
            break;
        }
        line = rest.trim_start();
    }
    line
}

impl VoiceLog {
    fn observe(&mut self, line: &str) {
        let line = message(line);
        if line.starts_with("LogAresSettings: Error: SetStringSettingFromIndex") {
            let lower = line.to_lowercase();
            if lower.contains("microphone") || lower.contains("микрофон") {
                self.device_errors += 1;
            }
        } else if line.starts_with("LogRiotGamesApiClient: Error:") && line.contains("voice-chat:")
        {
            self.session_errors += 1;
        } else if let Some(event) = line.strip_prefix("LogRNetVoiceManager:") {
            let channel = match (event.contains("(Team)"), event.contains("(Party)")) {
                (true, false) => &mut self.team,
                (false, true) => &mut self.party,
                _ => return,
            };
            let kind = event
                .trim_start()
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next();
            *channel = match kind {
                Some("StartJoinRoom") => Channel::Pending,
                Some("HandleConnectionSuccess") => Channel::Connected,
                Some("HandleConnectionFailure") => Channel::Failed,
                _ => return,
            };
        }
    }

    // Build the result exclusively from known labels and counts. No raw lines,
    // paths, URLs, session identifiers or device names leave the parser.
    fn report(&self, age: Option<Duration>) -> String {
        let mut lines = Vec::new();
        match age {
            Some(d) if d >= DAY => lines.push(
                text(
                    "Журнал не менялся сутки или дольше. Это прошлые события.",
                    "Log unchanged for at least 24 hours. Historical events only.",
                )
                .to_owned(),
            ),
            None => lines.push(text("Возраст журнала неизвестен.", "Log age unknown.").to_owned()),
            _ => {}
        }
        if self.partial {
            lines.push(text("Учтена только часть журнала.", "Partial log only.").to_owned());
        }
        if self.team == Channel::Unseen
            && self.party == Channel::Unseen
            && self.device_errors == 0
            && self.session_errors == 0
        {
            lines.push(
                text(
                    "События голосового чата не найдены. Статус неизвестен.",
                    "No recognised voice events. Status unknown.",
                )
                .to_owned(),
            );
        } else {
            lines.push(format!(
                "{}: {}. {}: {}.",
                text("Команда", "Team"),
                self.team.label(),
                text("Группа", "Party"),
                self.party.label()
            ));
            if self.device_errors != 0 || self.session_errors != 0 {
                lines.push(format!(
                    "{}: {}. {}: {}.",
                    text("Ошибки выбора микрофона", "Microphone selection errors"),
                    self.device_errors,
                    text("Ошибки сессии", "Session errors"),
                    self.session_errors
                ));
            }
        }
        lines.push(
            text(
                "Журнал не проверяет звук. Проверь микрофон в VALORANT.",
                "Logs cannot verify audio. Test the microphone in VALORANT.",
            )
            .to_owned(),
        );
        lines.join("\n")
    }
}

// Read a fixed snapshot of the tail, even while the game is appending. The
// extra boundary byte tells us if the first line starts inside the window.
fn scan(mut source: impl Read + Seek, size: u64) -> io::Result<VoiceLog> {
    let offset = size.saturating_sub(WINDOW as u64);
    let start = offset.saturating_sub(1);
    source.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; (size - start) as usize];
    source.read_exact(&mut bytes)?;
    let mut log = VoiceLog {
        partial: offset != 0,
        ..Default::default()
    };
    let mut lines = bytes.split_inclusive(|&b| b == b'\n');
    if offset != 0 {
        // Skip either just the leading newline or the entire clipped record.
        lines.next();
    }
    for line in lines {
        if line.len() > MAX_LINE || !line.ends_with(b"\n") || line.contains(&0) {
            log.partial = true;
            continue;
        }
        if let Ok(line) = std::str::from_utf8(line) {
            log.observe(line);
        } else {
            log.partial = true;
        }
    }
    Ok(log)
}

fn read_local() -> io::Result<String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    let file = File::open(
        root.join("VALORANT")
            .join("Saved")
            .join("Logs")
            .join("ShooterGame.log"),
    )?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let age = metadata.modified().ok().and_then(|t| t.elapsed().ok());
    Ok(scan(file, metadata.len())?.report(age))
}

/// Ok means the log was read, not that voice works. Even I/O errors are
/// stripped of any path or other environment-dependent detail before display.
pub fn summary() -> io::Result<String> {
    read_local().map_err(|error| error.kind().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn parse(bytes: &[u8]) -> VoiceLog {
        scan(Cursor::new(bytes), bytes.len() as u64).unwrap()
    }

    #[test]
    fn separate_channels_and_latest_attempt() {
        let log = parse(
            b"LogRNetVoiceManager: HandleConnectionSuccess (Team)\n\
            [2026.01.01-00.01.02:345][  4]LogRNetVoiceManager: StartJoinRoom (Team)\r\n\
            LogRNetVoiceManager: HandleConnectionSuccess (Party)\n\
            LogRNetVoiceManager: HandleConnectionFailure (Party)\n",
        );
        assert_eq!(log.team, Channel::Pending);
        assert_eq!(log.party, Channel::Failed);
        assert!(!log.partial);
    }

    #[test]
    fn summary_does_not_repeat_private_values_or_raw_lines() {
        let log = parse(
            "LogAresSettings: Error: SetStringSettingFromIndex: МИКРОФОН device_secret\n\
            LogAresSettings: Error: SetStringSettingFromIndex: Microphone device_secret\n\
            LogRiotGamesApiClient: Error: voice-chat: https://secret.invalid?session=secret\n\
            LogRNetVoiceManager: HandleConnectionSuccess room_secret (Team)\n"
                .as_bytes(),
        );
        assert_eq!((log.device_errors, log.session_errors), (2, 1));
        assert_eq!(log.team, Channel::Connected);
        assert!(!log.report(Some(DAY)).contains("secret"));
    }

    #[test]
    fn ignored_quoted_ambiguous_and_unknown_events() {
        let log = parse(
            b"LogChat: LogRNetVoiceManager: HandleConnectionSuccess (Team)\n\
            LogRNetVoiceManager: HandleConnectionFailure (Party) (Team)\n\
            LogRNetVoiceManager: HandleConnectionSuccessExtra (Team)\n",
        );
        assert_eq!(log.team, Channel::Unseen);
        assert_eq!(log.party, Channel::Unseen);
    }

    #[test]
    fn empty_stale_or_unknown_never_claims_voice_works() {
        let log = parse(b"");
        let s = log.report(Some(Duration::ZERO));
        assert!(s.contains(text("Статус неизвестен", "Status unknown")));
        assert!(!s.contains(Channel::Connected.label()));
        assert!(log.report(Some(DAY)).contains(text("сутки", "24 hours")));
        assert!(log.report(None).contains(text("Возраст", "age unknown")));
    }

    #[test]
    fn malformed_and_incomplete_records_do_not_override_complete_events() {
        let mut bytes = vec![b'x'; MAX_LINE + 1];
        bytes.extend_from_slice(
            b"\n\xff\nLogRNetVoiceManager: HandleConnectionSuccess (Party)\n\
            LogRNetVoiceManager: HandleConnectionFailure (Party)",
        );
        let log = parse(&bytes);
        assert!(log.partial);
        assert_eq!(log.party, Channel::Connected);
    }

    #[test]
    fn clipped_first_record_is_not_a_valid_attempt() {
        let mut bytes = vec![b'x'; 200];
        bytes.extend_from_slice(b"LogRNetVoiceManager: HandleConnectionSuccess (Team)\n");
        bytes.resize(200 + WINDOW, b' ');
        let log = parse(&bytes);
        assert!(log.partial);
        assert_eq!(log.team, Channel::Unseen);
        bytes[199] = b'\n';
        assert_eq!(parse(&bytes).team, Channel::Connected);
    }

    #[test]
    fn snapshot_excludes_appends_and_fails_on_truncation() {
        let bytes = b"LogRNetVoiceManager: HandleConnectionSuccess (Team)\n";
        let log = scan(Cursor::new(bytes), 0).unwrap();
        assert_eq!(log.team, Channel::Unseen);
        assert!(matches!(scan(Cursor::new(bytes), bytes.len() as u64 + 1),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof));
    }
}
