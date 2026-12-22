use anyhow::{Context, Result, anyhow};
use directories::{BaseDirs, ProjectDirs};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

const APP_ICON: &[u8] = include_bytes!("../../../assets/flashmap-icon.png");

enum UserEvent {
    Menu(MenuEvent),
}

pub fn run() -> Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    }));

    let menu = Menu::new();
    let status_item = MenuItem::new("Status: Stopped", false, None);
    let repository_item = MenuItem::new("Repository: loading", false, None);
    let choose_repository_item = MenuItem::new("Choose Repository...", true, None);
    let start_item = MenuItem::new("Start FlashMap", true, None);
    let stop_item = MenuItem::new("Stop Daemon", false, None);
    let quit_item = MenuItem::new("Quit FlashMap", true, None);
    menu.append_items(&[
        &status_item,
        &repository_item,
        &choose_repository_item,
        &PredefinedMenuItem::separator(),
        &start_item,
        &stop_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])?;

    let mut repository = load_repository()?;
    repository_item.set_text(&format!("Repository: {}", repository.display()));
    let mut daemon: Option<Child> = None;
    let mut tray = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_secs(1));
        match event {
            Event::NewEvents(StartCause::Init) => {
                match decode_icon(APP_ICON).and_then(|icon| {
                    TrayIconBuilder::new()
                        .with_tooltip("FlashMap")
                        .with_menu(Box::new(menu.clone()))
                        .with_icon(icon)
                        .build()
                        .map_err(|error| anyhow!(error))
                }) {
                    Ok(icon) => tray = Some(icon),
                    Err(error) => {
                        eprintln!("Could not create FlashMap tray icon: {error:#}");
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) if event.id == choose_repository_item.id() => {
                if let Some(selected) = rfd::FileDialog::new()
                    .set_title("Choose FlashMap Repository")
                    .set_directory(&repository)
                    .pick_folder()
                {
                    repository = selected;
                    repository_item.set_text(&format!("Repository: {}", repository.display()));
                    if let Err(error) = save_repository(&repository) {
                        eprintln!("Could not save FlashMap repository: {error:#}");
                        status_item.set_text("Status: Could not save repository");
                    } else if daemon.is_some()
                        && let Err(error) = restart_daemon(&mut daemon, &repository)
                    {
                        eprintln!("Could not restart FlashMap daemon: {error:#}");
                        status_item.set_text("Status: Daemon failed to start");
                    } else if daemon.is_some() {
                        status_item.set_text("Status: Running");
                    }
                    stop_item.set_enabled(daemon.is_some());
                    start_item.set_text(if daemon.is_some() {
                        "Restart FlashMap"
                    } else {
                        "Start FlashMap"
                    });
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) if event.id == start_item.id() => {
                match restart_daemon(&mut daemon, &repository) {
                    Ok(()) => {
                        status_item.set_text("Status: Running");
                        start_item.set_text("Restart FlashMap");
                        stop_item.set_enabled(true);
                    }
                    Err(error) => {
                        eprintln!("Could not start FlashMap daemon: {error:#}");
                        status_item.set_text("Status: Daemon failed to start");
                    }
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) if event.id == stop_item.id() => {
                stop_daemon(&mut daemon);
                status_item.set_text("Status: Stopped");
                start_item.set_text("Start FlashMap");
                stop_item.set_enabled(false);
            }
            Event::UserEvent(UserEvent::Menu(event)) if event.id == quit_item.id() => {
                stop_daemon(&mut daemon);
                tray.take();
                *control_flow = ControlFlow::Exit;
            }
            Event::MainEventsCleared => {
                if let Some(child) = daemon.as_mut() {
                    match child.try_wait() {
                        Ok(Some(_)) => {
                            daemon = None;
                            status_item.set_text("Status: Daemon stopped");
                            start_item.set_text("Start FlashMap");
                            stop_item.set_enabled(false);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            eprintln!("Could not check FlashMap daemon status: {error}");
                            status_item.set_text("Status: Unable to check daemon");
                        }
                    }
                }
            }
            _ => {}
        }
    });
}

fn decode_icon(bytes: &[u8]) -> Result<Icon> {
    let image = image::load_from_memory(bytes)
        .context("Could not decode the bundled FlashMap icon")?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height)
        .map_err(|error| anyhow!("Could not create FlashMap tray icon: {error}"))
}

fn repository_preferences_path() -> Result<PathBuf> {
    let project_dirs = ProjectDirs::from("com", "FlashMap", "FlashMap")
        .ok_or_else(|| anyhow!("Could not determine the FlashMap preferences directory"))?;
    Ok(project_dirs.config_dir().join("repository.txt"))
}

fn load_repository() -> Result<PathBuf> {
    let preferences_path = repository_preferences_path()?;
    match fs::read_to_string(preferences_path) {
        Ok(path) => {
            let path = PathBuf::from(path.trim());
            if path.is_dir() {
                Ok(path)
            } else {
                anyhow::bail!(
                    "Saved FlashMap repository does not exist: {}",
                    path.display()
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BaseDirs::new()
            .map(|dirs| dirs.home_dir().to_owned())
            .ok_or_else(|| anyhow!("Could not determine the user's home directory")),
        Err(error) => Err(error).context("Could not read FlashMap repository preferences"),
    }
}

fn save_repository(repository: &Path) -> Result<()> {
    let path = repository_preferences_path()?;
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow!("Invalid FlashMap preferences path"))?,
    )
    .context("Could not create the FlashMap preferences directory")?;
    fs::write(path, repository.to_string_lossy().as_bytes())
        .context("Could not save the selected FlashMap repository")
}

fn restart_daemon(daemon: &mut Option<Child>, repository: &Path) -> Result<()> {
    if let Some(mut child) = daemon.take() {
        child.kill().context("Could not stop the previous daemon")?;
        child
            .wait()
            .context("Could not wait for the previous daemon")?;
    }
    if !repository.is_dir() {
        anyhow::bail!(
            "Repository directory does not exist: {}",
            repository.display()
        );
    }
    let running_executable =
        std::env::current_exe().context("Could not locate the FlashMap executable")?;
    let cli_names = if cfg!(target_os = "windows") {
        ["flashmap-cli.exe", "flashmap.exe"]
    } else {
        ["flashmap-cli", "flashmap"]
    };
    let executable = cli_names
        .iter()
        .map(|name| {
            running_executable
                .parent()
                .unwrap_or(Path::new("."))
                .join(name)
        })
        .find(|path| path.is_file())
        .ok_or_else(|| anyhow!("Could not find the FlashMap CLI beside the tray app"))?;
    let mut child = Command::new(executable)
        .args(["daemon", "--port", "7432"])
        .current_dir(repository)
        .spawn()
        .context("Could not launch the FlashMap daemon")?;
    std::thread::sleep(Duration::from_millis(150));
    if let Some(status) = child
        .try_wait()
        .context("Could not verify the FlashMap daemon startup")?
    {
        anyhow::bail!("FlashMap daemon exited during startup with {status}");
    }
    *daemon = Some(child);
    Ok(())
}

fn stop_daemon(daemon: &mut Option<Child>) {
    if let Some(mut child) = daemon.take() {
        if let Err(error) = child.kill() {
            eprintln!("Could not stop FlashMap daemon: {error}");
        } else if let Err(error) = child.wait() {
            eprintln!("Could not wait for FlashMap daemon: {error}");
        }
    }
}
