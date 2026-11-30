#![windows_subsystem = "windows"]
use codexresumer::{
    VERSION,
    automation::Uia,
    engine::Controller,
    storage::{Config, Journal},
    ui,
};
use std::path::PathBuf;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

fn main() {
    if let Err(error) = run() {
        if std::env::args()
            .any(|a| matches!(a.as_str(), "--probe" | "--exit" | "--version" | "--help"))
        {
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
            eprintln!("{error}");
        } else {
            ui::message(None, &error, true);
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    use codexresumer::cli::{self, Invocation};
    let args: Vec<String> = std::env::args().skip(1).collect();
    let invocation = cli::parse(&args)?;
    let (development, details, menu, preview_dpi, simulation) = match invocation {
        Invocation::Version => {
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
            println!("{VERSION}");
            return Ok(());
        }
        Invocation::Help => {
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
            println!(
                "{VERSION}\nUsage: codexresumer [--development [--preview-dpi 144] [--simulation no-limit]] [--details | --menu]\n       codexresumer --exit [--development]\n       codexresumer --probe [--output PATH]\n       codexresumer --version\nEvery launch starts unarmed. No Windows startup registration."
            );
            return Ok(());
        }
        Invocation::Exit { development } => return ui::exit_running(development),
        Invocation::Probe { output } => {
            let probe = Uia::new()?.diagnostic()?;
            if let Some(path) = output {
                std::fs::write(path, probe).map_err(|e| e.to_string())?;
            } else {
                let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
                println!("{probe}");
            }
            return Ok(());
        }
        Invocation::Launch {
            development,
            details,
            menu,
            dpi,
            simulation,
        } => (development, details, menu, dpi, simulation),
    };
    let _instance = ui::Instance::acquire(development)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let base = exe.parent().ok_or("Executable has no parent folder")?;
    let home: PathBuf = if development {
        base.join("development")
    } else {
        base.to_path_buf()
    };
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    let config = Config::load(&home)?;
    let journal = Journal::load(&home)?;
    let controller = Controller::start(home.clone(), config, journal, development);
    if let Some(scenario) = simulation {
        controller.send(codexresumer::engine::Command::Scenario(scenario));
    }
    ui::run(controller, home, development, details, menu, preview_dpi)
}
