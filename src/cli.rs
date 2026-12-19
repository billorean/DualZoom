use crate::core::config::BackendSetting;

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
pub fn parse_args<I, S>(args: I) -> Result<CliCommand, String>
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
                let raw = items.get(i + 1).ok_or_else(|| {
                    "Falta valor para --backend (usa: auto | touchpad | touch)".to_string()
                })?;
                let parsed = BackendSetting::parse(raw).ok_or_else(|| {
                    format!("Backend no válido '{raw}' (usa: auto | touchpad | touch)")
                })?;
                opts.backend_override = Some(parsed);
                i += 1;
            }
            other => {
                return Err(format!("Opción no reconocida: '{other}'"));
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
    }

    #[test]
    fn rejects_unknown_or_incomplete_flags() {
        assert!(parse_args(["--unknown"]).is_err());
        assert!(parse_args(["--backend"]).is_err());
        assert!(parse_args(["--backend", "invalid"]).is_err());
    }
}
