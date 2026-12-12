#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod app_update;
mod diagnostics;
#[cfg(windows)]
mod gui;
mod locale;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod net_repair;
#[cfg(any(windows, test))]
mod vanguard;
mod voice_log;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod zapret_profile;

use std::ffi::OsString;
use std::process::ExitCode;

const HELP_RU: &str = "Riot Fix — диагностика и подтверждаемый ремонт VALORANT

  riot-fix.exe                  Открыть утилиту
  riot-fix.exe --check          Проверить HTTPS-ответ Riot Client Config
  riot-fix.exe --voice-log      Посмотреть сводку из локального журнала
  riot-fix.exe --help           Показать справку
  --lang ru|en                  Выбрать язык

Ремонт сети и голоса подтверждается отдельно в окне Riot Fix.";
const HELP_EN: &str = "Riot Fix — VALORANT diagnostics and confirmed repairs

  riot-fix.exe                  Open the app
  riot-fix.exe --check          Check the Riot Client Config HTTPS response
  riot-fix.exe --voice-log      Summarize the local VALORANT log
  riot-fix.exe --help           Show this help
  --lang ru|en                  Choose language

Connection and voice repairs require separate confirmation in Riot Fix.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Gui,
    Check,
    VoiceLog,
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArgError {
    Multiple,
    Language,
    Removed,
    Unknown,
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Mode, ArgError> {
    let mut mode = None;
    let mut language_seen = false;
    while let Some(arg) = args.next() {
        let selection = match arg.to_str() {
            Some("--gui") => Mode::Gui,
            Some("--check") => Mode::Check,
            Some("--voice-log") => Mode::VoiceLog,
            Some("--help" | "-h") => Mode::Help,
            Some("--no-pause") => continue, // harmless compatibility with existing shortcuts
            Some("--lang") => {
                if language_seen
                    || !matches!(
                        args.next().as_deref().and_then(|v| v.to_str()),
                        Some("ru" | "en")
                    )
                {
                    return Err(ArgError::Language);
                }
                language_seen = true;
                continue;
            }
            Some(
                "--apply" | "--dry-run" | "--voice-check" | "--voice-fix" | "--voice-reset"
                | "--restart-client" | "--fix-download" | "--zapret-dir",
            ) => return Err(ArgError::Removed),
            _ => return Err(ArgError::Unknown),
        };
        if mode.replace(selection).is_some() {
            return Err(ArgError::Multiple);
        }
    }
    Ok(mode.unwrap_or(Mode::Gui))
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if let Some(code) = net_repair::dispatch_helper() {
        return ExitCode::from(code);
    }

    use diagnostics::ConnectionResult;
    use locale::text;
    let mode = parse(std::env::args_os().skip(1));
    #[cfg(windows)]
    if mode != Ok(Mode::Gui) {
        windows::attach_parent_console();
    }
    let code = match mode {
        Ok(Mode::Gui) => run_gui(),
        Ok(Mode::Check) => match diagnostics::check_connection() {
            ConnectionResult::Reachable => {
                println!(
                    "{}",
                    text(
                        "Riot Client Config ответил HTTP 200. Это не проверка входа или игрового сервера.",
                        "Riot Client Config returned HTTP 200. Sign-in and game servers were not tested."
                    )
                );
                0
            }
            ConnectionResult::HttpStatus(status) => {
                eprintln!(
                    "{} {status}.",
                    text(
                        "Riot Client Config ответил HTTP",
                        "Riot Client Config returned HTTP"
                    )
                );
                2
            }
            ConnectionResult::Unavailable => {
                eprintln!(
                    "{}",
                    text(
                        "Нет проверенного HTTPS-ответа от Riot Client Config.",
                        "No verified HTTPS response from Riot Client Config."
                    )
                );
                2
            }
        },
        Ok(Mode::VoiceLog) => match voice_log::summary() {
            Ok(summary) => {
                println!("{summary}");
                0
            }
            Err(error) => {
                eprintln!(
                    "{}: {:?}.",
                    text(
                        "Локальный журнал недоступен",
                        "The local log is unavailable"
                    ),
                    error.kind()
                );
                1
            }
        },
        Ok(Mode::Help) => {
            println!("{}", text(HELP_RU, HELP_EN));
            0
        }
        Err(error) => {
            let message = match error {
                ArgError::Multiple => text("Выбери один режим.", "Choose one mode."),
                ArgError::Language => text(
                    "Укажи --lang ru или --lang en один раз.",
                    "Use --lang ru or --lang en once.",
                ),
                ArgError::Removed => text(
                    "Эта команда убрана. Для ремонта используй окно Riot Fix: там видны изменения до применения.",
                    "This command was removed. Open Riot Fix to preview and confirm supported repairs.",
                ),
                ArgError::Unknown => text(
                    "Неизвестный параметр. Справка: --help.",
                    "Unknown argument. See --help.",
                ),
            };
            eprintln!("{message}");
            1
        }
    };
    ExitCode::from(code)
}

#[cfg(windows)]
fn run_gui() -> u8 {
    match gui::run(locale::explicit()) {
        Ok(()) => 0,
        Err(error) => {
            windows::error_dialog(&error.to_string());
            1
        }
    }
}

#[cfg(not(windows))]
fn run_gui() -> u8 {
    eprintln!("Riot Fix desktop requires Windows.");
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mode(args: &[&str]) -> Result<Mode, ArgError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn default_and_modifiers_only_are_read_only() {
        assert_eq!(mode(&[]), Ok(Mode::Gui));
        assert_eq!(mode(&["--no-pause"]), Ok(Mode::Gui));
        assert_eq!(mode(&["--no-pause", "--lang", "ru"]), Ok(Mode::Gui));
        assert_eq!(mode(&["--check", "--lang", "en"]), Ok(Mode::Check));
        assert_eq!(mode(&["--lang", "ru", "--voice-log"]), Ok(Mode::VoiceLog));
    }

    #[test]
    fn retired_and_ambiguous_commands_do_not_dispatch() {
        for arg in [
            "--apply",
            "--dry-run",
            "--voice-check",
            "--voice-fix",
            "--voice-reset",
            "--restart-client",
            "--fix-download",
            "--zapret-dir",
        ] {
            assert_eq!(mode(&[arg]), Err(ArgError::Removed), "{arg}");
            assert_eq!(mode(&["--check", arg]), Err(ArgError::Removed), "{arg}");
        }
        assert_eq!(mode(&["--check", "--voice-log"]), Err(ArgError::Multiple));
        assert_eq!(
            mode(&["--lang", "en", "--lang", "ru"]),
            Err(ArgError::Language)
        );
        assert_eq!(mode(&["--lang", "--check"]), Err(ArgError::Language));
        assert_eq!(mode(&["--admin"]), Err(ArgError::Unknown));
    }
}
