use std::fmt;

use crate::core::config::BackendSetting;

/// Error tipado al interpretar los argumentos CLI (salida en inglés).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    MissingBackendValue,
    InvalidBackend(String),
    UnknownOption(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingBackendValue => {
                f.write_str("Missing value for --backend (use: auto | touchpad | touch)")
            }
            Self::InvalidBackend(raw) => {
                write!(f, "Invalid backend '{raw}' (use: auto | touchpad | touch)")
            }
            Self::UnknownOption(opt) => write!(f, "Unrecognized option: '{opt}'"),
        }
    }
}

impl std::error::Error for CliError {}

/// Comando principal interpretado desde los argumentos de línea de comandos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Run(RunOptions),
    Diagnose,
    Help,
    Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunOptions {
    /// Arranca minimizado directamente en la bandeja del sistema (usado por autoinicio).
    pub minimized: bool,
    /// Muestra trazas detalladas de eventos del *worker* en consola.
    pub verbose: bool,
    /// Permite forzar un backend concreto desde CLI sin modificar `config.ini`.
    pub backend_override: Option<BackendSetting>,
}

/// Parsea argumentos CLI (sin incluir `argv[0]`) en Rust puro sin dependencias externas.
pub fn parse_args<I, S>(args: I) -> Result<CliCommand, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();

    if items.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(CliCommand::Help);
    }
    if items.iter().any(|a| a == "--version" || a == "-V") {
        return Ok(CliCommand::Version);
    }
    if items.iter().any(|a| a == "--diagnose") {
        return Ok(CliCommand::Diagnose);
    }

    let mut opts = RunOptions::default();
    let mut i = 0;
    while i < items.len() {
        match items[i].as_str() {
            "--minimized" => opts.minimized = true,
            "--verbose" | "-v" => opts.verbose = true,
            "--backend" => {
                let raw = items.get(i + 1).ok_or(CliError::MissingBackendValue)?;
                let parsed = BackendSetting::parse(raw)
                    .ok_or_else(|| CliError::InvalidBackend(raw.clone()))?;
                opts.backend_override = Some(parsed);
                i += 1;
            }
            opt if opt.starts_with("--backend=") => {
                let raw = &opt["--backend=".len()..];
                if raw.is_empty() {
                    return Err(CliError::MissingBackendValue);
                }
                let parsed = BackendSetting::parse(raw)
                    .ok_or_else(|| CliError::InvalidBackend(raw.to_string()))?;
                opts.backend_override = Some(parsed);
            }
            other => {
                return Err(CliError::UnknownOption(other.to_string()));
            }
        }
        i += 1;
    }

    Ok(CliCommand::Run(opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_args_runs_normally() {
        let cmd = parse_args::<[&str; 0], &str>([]).unwrap();
        assert_eq!(cmd, CliCommand::Run(RunOptions::default()));
    }

    #[test]
    fn parses_standard_flags() {
        assert_eq!(parse_args(["--help"]).unwrap(), CliCommand::Help);
        assert_eq!(parse_args(["-V"]).unwrap(), CliCommand::Version);
        assert_eq!(parse_args(["--diagnose"]).unwrap(), CliCommand::Diagnose);
        assert_eq!(
            parse_args(["--minimized", "--verbose", "--backend", "touchpad"]).unwrap(),
            CliCommand::Run(RunOptions {
                minimized: true,
                verbose: true,
                backend_override: Some(BackendSetting::Touchpad),
            })
        );
        assert_eq!(
            parse_args(["--backend=touchpad"]).unwrap(),
            CliCommand::Run(RunOptions {
                minimized: false,
                verbose: false,
                backend_override: Some(BackendSetting::Touchpad),
            })
        );
    }

    #[test]
    fn rejects_unknown_or_incomplete_flags_with_english_messages() {
        let err = parse_args(["--unknown"]).unwrap_err();
        assert_eq!(err, CliError::UnknownOption("--unknown".to_string()));
        assert_eq!(err.to_string(), "Unrecognized option: '--unknown'");

        let err = parse_args(["--backend"]).unwrap_err();
        assert_eq!(err, CliError::MissingBackendValue);
        assert!(err.to_string().contains("Missing value for --backend"));

        let err = parse_args(["--backend="]).unwrap_err();
        assert_eq!(err, CliError::MissingBackendValue);

        let err = parse_args(["--backend", "invalid"]).unwrap_err();
        assert_eq!(err, CliError::InvalidBackend("invalid".to_string()));
        assert!(err.to_string().contains("Invalid backend 'invalid'"));

        let err = parse_args(["--backend=invalid"]).unwrap_err();
        assert_eq!(err, CliError::InvalidBackend("invalid".to_string()));
    }
}
