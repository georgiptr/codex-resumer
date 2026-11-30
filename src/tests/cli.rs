use super::*;
fn parsed(args: &[&str]) -> Result<Invocation, String> {
    parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}
#[test]
fn development_cannot_be_combined_with_real_probe_or_production_overrides() {
    for args in [
        &["--development", "--probe"][..],
        &["--probe", "--exit"],
        &["--simulation", "limit"],
        &["--preview-dpi", "144"],
        &["--output", "file"],
        &["--exit", "--details"],
    ] {
        assert!(parsed(args).is_err(), "{args:?}");
    }
}
#[test]
fn validates_values_and_unknown_arguments() {
    for args in [
        &["--development", "--preview-dpi", "97"][..],
        &["--output"],
        &["--preview-dpi"],
        &["96"],
        &["--help", "--exit"],
        &["--development", "--simulation", "invalid"],
    ] {
        assert!(parsed(args).is_err(), "{args:?}");
    }
}
#[test]
fn supports_isolated_preview_and_read_only_probe() {
    assert!(matches!(
        parsed(&[
            "--development",
            "--details",
            "--preview-dpi",
            "144",
            "--simulation",
            "no-limit"
        ])
        .unwrap(),
        Invocation::Launch {
            development: true,
            simulation: Some(Scenario::NoLimit),
            ..
        }
    ));
    assert!(matches!(
        parsed(&["--probe", "--output", "probe.txt"]).unwrap(),
        Invocation::Probe { output: Some(_) }
    ));
    assert!(matches!(
        parsed(&["--exit", "--development"]).unwrap(),
        Invocation::Exit { development: true }
    ));
}
#[test]
fn inspection_flags_and_every_simulation_name_are_recognized() {
    assert!(matches!(parsed(&["--help"]).unwrap(), Invocation::Help));
    assert!(matches!(
        parsed(&["--version"]).unwrap(),
        Invocation::Version
    ));
    assert!(matches!(
        parsed(&["--menu"]).unwrap(),
        Invocation::Launch {
            menu: true,
            development: false,
            ..
        }
    ));
    for name in ["limit", "draft", "missing", "busy", "uncertain"] {
        assert!(
            matches!(
                parsed(&["--development", "--simulation", name]).unwrap(),
                Invocation::Launch {
                    simulation: Some(_),
                    ..
                }
            ),
            "{name}"
        );
    }
}
