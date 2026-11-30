use crate::automation::Scenario;
use std::path::PathBuf;

#[derive(Debug)]
pub enum Invocation {
    Help,
    Version,
    Exit {
        development: bool,
    },
    Probe {
        output: Option<PathBuf>,
    },
    Launch {
        development: bool,
        details: bool,
        menu: bool,
        dpi: Option<u32>,
        simulation: Option<Scenario>,
    },
}

pub fn parse(args: &[String]) -> Result<Invocation, String> {
    if args == ["--help"] {
        return Ok(Invocation::Help);
    }
    if args == ["--version"] {
        return Ok(Invocation::Version);
    }
    let (mut development, mut details, mut menu, mut exit, mut probe) =
        (false, false, false, false, false);
    let (mut output, mut dpi, mut simulation) = (None, None, None);
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--development" => development = true,
            "--details" => details = true,
            "--menu" => menu = true,
            "--exit" => exit = true,
            "--probe" => probe = true,
            "--output" | "--preview-dpi" | "--simulation" => {
                let option = &args[index];
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| format!("{option} requires a value"))?;
                match option.as_str() {
                    "--output" => output = Some(PathBuf::from(value)),
                    "--preview-dpi" => {
                        let value = value.parse().map_err(|_| "Invalid preview DPI")?;
                        if ![96, 144, 192].contains(&value) {
                            return Err("Preview DPI must be 96, 144 or 192".into());
                        }
                        dpi = Some(value);
                    }
                    _ => simulation = Some(match value.as_str() {
                        "limit" => Scenario::Limit,
                        "no-limit" => Scenario::NoLimit,
                        "draft" => Scenario::Draft,
                        "missing" => Scenario::Missing,
                        "busy" => Scenario::Busy,
                        "uncertain" => Scenario::Uncertain,
                        _ => return Err(
                            "Simulation must be limit, no-limit, draft, missing, busy or uncertain"
                                .into(),
                        ),
                    }),
                }
            }
            other => return Err(format!("Unknown option: {other}")),
        }
        index += 1;
    }
    if probe {
        if development || details || menu || exit || dpi.is_some() || simulation.is_some() {
            return Err(
                "--probe can only be combined with --output; development never accesses real Codex"
                    .into(),
            );
        }
        return Ok(Invocation::Probe { output });
    }
    if output.is_some() {
        return Err("--output requires --probe".into());
    }
    if exit {
        if details || menu || dpi.is_some() || simulation.is_some() {
            return Err("--exit can only be combined with --development".into());
        }
        return Ok(Invocation::Exit { development });
    }
    if !development && (dpi.is_some() || simulation.is_some()) {
        return Err("Preview DPI and simulation require --development".into());
    }
    Ok(Invocation::Launch {
        development,
        details,
        menu,
        dpi,
        simulation,
    })
}

#[cfg(test)]
#[path = "tests/cli.rs"]
mod tests;
