use directories::BaseDirs;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

const LINUX_ICON: &[u8] = include_bytes!("../../../assets/flashmap-icon.png");
const WINDOWS_ICON: &[u8] = include_bytes!("../../../assets/flashmap-icon.ico");
const MACOS_ICON: &[u8] = include_bytes!("../../../macos/FlashMapHUD/AppIcon.icns");
const MACOS_DOCK_ICON: &[u8] = include_bytes!("../../../assets/flashmap-icon.png");
const MACOS_MENU_ICON: &[u8] =
    include_bytes!("../../../macos/FlashMapHUD/Sources/FlashMap/Resources/MenuBarIcon.png");

pub const AGENTS_TEMPLATE: &str = r#"<!-- FLASHMAP-MCP:START -->
## Codebase Navigation & Context Rules (FlashMap MCP)

You have access to **FlashMap MCP**, a sub-10ms AST and dependency-graph engine for this repository. **Always prefer FlashMap MCP tools over raw `grep`, `find`, `list_dir`, or full-file reads** when exploring, tracing dependencies, or planning edits.

### Mandatory Tool-Routing Workflow

1. **Orient First (`get_repo_architecture`)**
   - Before searching or opening files in an unfamiliar directory or starting a multi-file task, call `get_repo_architecture` (e.g., `token_budget: 8000`, optionally scoped with `focus_path`). Results are counted against the exact serialized JSON token count; module details are paged with `module_offset`/`module_limit`.
   - Do **not** run recursive directory listings or blind `grep` queries until you have inspected the architectural skeleton.

2. **Read Skeletons Before Full Files (`inspect_compressed_files`)**
   - When you need to understand multiple files at once, call `inspect_compressed_files` first to get stripped AST signatures, types, and imports without implementation noise.
   - Pass `include_bodies_for: ["symbol_name"]` *only* for the exact functions you intend to edit or debug.

3. **Check Blast Radius Before Refactoring (`get_symbol_blast_radius`)**
   - Before modifying, renaming, or changing the signature of any shared function, struct, class, interface, or module, **you must call `get_symbol_blast_radius`**. Treat Go AST-resolved callers separately from unverified interface candidates, reverse-import dependents, and low-confidence lexical-only matches.

4. **Trace Cross-Module Flows (`find_architectural_path`)**
   - To understand how two distant components interact, call `find_architectural_path(from_symbol, to_symbol)`. Prefer source-located Go call/registration edges; import paths are a separate fallback and never prove a call. Follow unresolved interface/wrapper boundaries with targeted source inspection.

5. **Identify High-Risk Files (`get_recent_hotspots`)**
   - When debugging regressions or assessing architectural risk, call `get_recent_hotspots`; check its status, analyzed commit count, base/head revisions, and centrality/churn score components before interpreting the ranking.

### CLI Fallback (If MCP Tools Are Unavailable)
If you are running in an environment without active MCP tool bindings, run `flashmap context --tokens 8000` via your terminal tool before reading files manually.
<!-- FLASHMAP-MCP:END -->"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    VsCode,
    Claude,
    Cursor,
    Windsurf,
    Codex,
    OpenCode,
    Cline,
    Roo,
    Zed,
    JetBrains,
    Goose,
    Aider,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Self::VsCode => "vscode",
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Windsurf => "windsurf",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Cline => "cline",
            Self::Roo => "roo",
            Self::Zed => "zed",
            Self::JetBrains => "jetbrains",
            Self::Goose => "goose",
            Self::Aider => "aider",
        }
    }

    pub fn parse_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "vscode" | "copilot" => Some(Self::VsCode),
            "claude" => Some(Self::Claude),
            "cursor" => Some(Self::Cursor),
            "windsurf" => Some(Self::Windsurf),
            "codex" => Some(Self::Codex),
            "opencode" => Some(Self::OpenCode),
            "cline" => Some(Self::Cline),
            "roo" => Some(Self::Roo),
            "zed" => Some(Self::Zed),
            "jetbrains" | "junie" => Some(Self::JetBrains),
            "goose" => Some(Self::Goose),
            "aider" | "generic" => Some(Self::Aider),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub root: PathBuf,
    pub flashmap_binary: String,
}

impl InstallOptions {
    pub fn current() -> io::Result<Self> {
        Ok(Self {
            root: std::env::current_dir()?,
            flashmap_binary: std::env::current_exe()?.to_string_lossy().into_owned(),
        })
    }
}

#[derive(Debug, Error)]
pub enum InstallError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML error: {0}")]
    Toml(#[from] toml_edit::TomlError),
    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("unknown agent: {0}")]
    UnknownAgent(String),
    #[error("desktop app installation failed: {0}")]
    DesktopInstall(String),
}

pub fn install_all(options: &InstallOptions) -> Result<Vec<Agent>, InstallError> {
    let agents = [
        Agent::VsCode,
        Agent::Claude,
        Agent::Cursor,
        Agent::Windsurf,
        Agent::Codex,
        Agent::OpenCode,
        Agent::Cline,
        Agent::Roo,
        Agent::Zed,
        Agent::JetBrains,
        Agent::Goose,
        Agent::Aider,
    ];
    for agent in agents {
        install_agent(options, agent)?;
    }
    Ok(agents.to_vec())
}

pub fn install_agent(options: &InstallOptions, agent: Agent) -> Result<(), InstallError> {
    match agent {
        Agent::VsCode => install_vscode(options)?,
        Agent::Claude => install_claude(options)?,
        Agent::Cursor => install_cursor(options)?,
        Agent::Windsurf => install_windsurf(options)?,
        Agent::Codex => install_codex(options)?,
        Agent::OpenCode => install_opencode(options)?,
        Agent::Cline => install_cline(options)?,
        Agent::Roo => install_roo(options)?,
        Agent::Zed => install_zed(options)?,
        Agent::JetBrains => install_jetbrains(options)?,
        Agent::Goose => install_goose(options)?,
        Agent::Aider => install_aider(options)?,
    }
    inject_markdown_files(options, agent)
}

pub fn install_desktop_app(options: &InstallOptions) -> Result<PathBuf, InstallError> {
    let home = BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_owned())
        .ok_or_else(|| io::Error::other("could not determine the user home directory"))?;
    let app_binary = if std::env::consts::OS == "macos" {
        std::env::var_os("FLASHMAP_MACOS_APP_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../macos/FlashMapHUD/.build/release/FlashMap")
            })
    } else {
        let cli_binary = PathBuf::from(&options.flashmap_binary);
        let app_name = if std::env::consts::OS == "windows" {
            "flashmap-app.exe"
        } else {
            "flashmap-app"
        };
        cli_binary.parent().unwrap_or(Path::new(".")).join(app_name)
    };
    if !app_binary.is_file() {
        return Err(InstallError::DesktopInstall(format!(
            "application executable not found: {}",
            app_binary.display()
        )));
    }

    match std::env::consts::OS {
        "macos" => install_macos_app(&home, &app_binary, Path::new(&options.flashmap_binary)),
        "windows" => install_windows_app(&home, &app_binary, Path::new(&options.flashmap_binary)),
        "linux" => install_linux_app(&home, &app_binary, Path::new(&options.flashmap_binary)),
        os => Err(InstallError::DesktopInstall(format!(
            "unsupported operating system: {os}"
        ))),
    }
}

fn install_macos_app(
    home: &Path,
    binary: &Path,
    cli_binary: &Path,
) -> Result<PathBuf, InstallError> {
    let app = home.join("Applications/FlashMap.app");
    let contents = app.join("Contents");
    let executable = contents.join("MacOS/FlashMap");
    let resource_bundle = contents.join("Resources/FlashMap_FlashMap.bundle/Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(resource_bundle.join("Resources"))?;
    fs::copy(binary, &executable)?;
    set_executable(&executable)?;
    let daemon_executable = contents.join("MacOS/FlashMapCLI");
    fs::copy(cli_binary, &daemon_executable)?;
    set_executable(&daemon_executable)?;
    fs::write(contents.join("Resources/AppIcon.icns"), MACOS_ICON)?;
    fs::write(contents.join("Resources/FlashMapIcon.png"), MACOS_DOCK_ICON)?;
    fs::write(
        contents.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>FlashMap</string>
<key>CFBundleIdentifier</key><string>com.flashmap.app</string>
<key>CFBundleName</key><string>FlashMap</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
</dict></plist>
"#,
    )?;
    fs::write(
        resource_bundle.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>flashmaphud.FlashMap.resources</string>
<key>CFBundleName</key><string>FlashMap_FlashMap</string>
<key>CFBundlePackageType</key><string>BNDL</string>
</dict></plist>
"#,
    )?;
    fs::write(
        resource_bundle.join("Resources/MenuBarIcon.png"),
        MACOS_MENU_ICON,
    )?;
    let signing = Command::new("/usr/bin/codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(&app)
        .output()?;
    if !signing.status.success() {
        return Err(InstallError::DesktopInstall(format!(
            "could not sign the app bundle: {}",
            String::from_utf8_lossy(&signing.stderr).trim()
        )));
    }
    Ok(app)
}

fn install_windows_app(
    home: &Path,
    binary: &Path,
    cli_binary: &Path,
) -> Result<PathBuf, InstallError> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"));
    let app_dir = local_app_data.join("Programs/FlashMap");
    fs::create_dir_all(&app_dir)?;
    let executable = app_dir.join("FlashMap.exe");
    fs::copy(binary, &executable)?;
    fs::copy(cli_binary, app_dir.join("flashmap-cli.exe"))?;
    fs::write(app_dir.join("FlashMap.ico"), WINDOWS_ICON)?;

    let start_menu = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Roaming"))
        .join("Microsoft/Windows/Start Menu/Programs");
    fs::create_dir_all(&start_menu)?;
    let shortcut = start_menu.join("FlashMap.lnk");
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$shell = New-Object -ComObject WScript.Shell; $link = $shell.CreateShortcut($env:FLASHMAP_SHORTCUT); $link.TargetPath = $env:FLASHMAP_EXE; $link.Arguments = 'app'; $link.WorkingDirectory = $env:LOCALAPPDATA; $link.IconLocation = $env:FLASHMAP_ICON; $link.Save()",
        ])
        .env("FLASHMAP_SHORTCUT", &shortcut)
        .env("FLASHMAP_EXE", &executable)
        .env("FLASHMAP_ICON", app_dir.join("FlashMap.ico"))
        .output()?;
    if !output.status.success() {
        return Err(InstallError::DesktopInstall(format!(
            "could not create the Start menu shortcut: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(app_dir)
}

fn install_linux_app(
    home: &Path,
    binary: &Path,
    cli_binary: &Path,
) -> Result<PathBuf, InstallError> {
    let app_dir = home.join(".local/opt/FlashMap");
    fs::create_dir_all(&app_dir)?;
    let executable = app_dir.join("FlashMap");
    fs::copy(binary, &executable)?;
    set_executable(&executable)?;
    let cli_executable = app_dir.join("flashmap-cli");
    fs::copy(cli_binary, &cli_executable)?;
    set_executable(&cli_executable)?;

    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let applications = data_home.join("applications");
    let icons = data_home.join("icons/hicolor/1024x1024/apps");
    fs::create_dir_all(&applications)?;
    fs::create_dir_all(&icons)?;
    fs::write(icons.join("flashmap.png"), LINUX_ICON)?;
    let desktop_exec = desktop_exec_argument(&executable);
    fs::write(
        applications.join("flashmap.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=FlashMap\nComment=Repository intelligence for coding agents\nExec={desktop_exec} app\nIcon=flashmap\nTerminal=false\nCategories=Development;Utility;\nStartupNotify=false\n"
        ),
    )?;
    Ok(app_dir)
}

fn desktop_exec_argument(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), InstallError> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<(), InstallError> {
    Ok(())
}

fn config_home() -> Option<PathBuf> {
    BaseDirs::new().map(|dirs| dirs.home_dir().to_owned())
}

fn flashmap_json_command(options: &InstallOptions) -> Value {
    json!({
        "type": "stdio",
        "command": options.flashmap_binary,
        "args": ["mcp"]
    })
}

fn flashmap_workspace_json_command(options: &InstallOptions) -> Value {
    let mut command = flashmap_json_command(options);
    command["cwd"] = json!(options.root.to_string_lossy());
    command
}

fn backup(path: &Path) -> io::Result<()> {
    if path.exists() {
        fs::copy(path, format!("{}.bak", path.to_string_lossy()))?;
    }
    Ok(())
}

fn merge_json_file(
    path: &Path,
    root_key: &str,
    options: &InstallOptions,
) -> Result<(), InstallError> {
    merge_json_file_entry(path, root_key, flashmap_json_command(options))
}

fn merge_json_file_entry(path: &Path, root_key: &str, entry: Value) -> Result<(), InstallError> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    backup(path)?;
    let original = fs::read_to_string(path).unwrap_or_else(|_| "{}\n".to_owned());
    let mut merged = parse_jsonc(&original);
    if let Some(root) = merged.as_object_mut() {
        let section = root.entry(root_key).or_insert_with(|| json!({}));
        if let Some(section) = section.as_object_mut() {
            section.insert("flashmap".to_owned(), entry);
        }
    }
    let rendered = serde_json::to_string_pretty(&merged)?;
    fs::write(path, format!("{rendered}\n"))?;
    Ok(())
}

fn parse_jsonc(text: &str) -> Value {
    let mut cleaned = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let chars = text.chars().peekable();
    let mut iterator = chars;
    while let Some(character) = iterator.next() {
        if in_line_comment {
            if character == '\n' {
                in_line_comment = false;
                cleaned.push(character);
            }
            continue;
        }
        if in_block_comment {
            if character == '*' && matches!(iterator.clone().next(), Some('/')) {
                in_block_comment = false;
                iterator.next();
            } else if character == '\n' {
                cleaned.push(character);
            }
            continue;
        }
        if in_string {
            cleaned.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        if character == '"' {
            in_string = true;
            cleaned.push(character);
        } else if character == '/' && matches!(iterator.clone().next(), Some('/')) {
            in_line_comment = true;
            iterator.next();
        } else if character == '/' && matches!(iterator.clone().next(), Some('*')) {
            in_block_comment = true;
            iterator.next();
        } else {
            cleaned.push(character);
        }
    }
    serde_json::from_str(&cleaned_with_trailing_commas(&cleaned)).unwrap_or_else(|_| json!({}))
}

fn cleaned_with_trailing_commas(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if in_string {
            result.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
        } else if character == '"' {
            in_string = true;
            result.push(character);
        } else if character == ',' {
            let mut lookahead = index + 1;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < chars.len() && matches!(chars[lookahead], ']' | '}') {
                // Skip the trailing comma.
            } else {
                result.push(character);
            }
        } else {
            result.push(character);
        }
        index += 1;
    }
    result
}

fn install_vscode(options: &InstallOptions) -> Result<(), InstallError> {
    let root = &options.root;
    fs::create_dir_all(root.join(".vscode"))?;
    merge_json_file_entry(
        &root.join(".vscode/mcp.json"),
        "servers",
        flashmap_workspace_json_command(options),
    )?;
    if let Some(home) = config_home() {
        merge_json_file(
            &home.join("Library/Application Support/Code/User/mcp.json"),
            "servers",
            options,
        )
        .or_else(|_| {
            merge_json_file(&home.join(".config/Code/User/mcp.json"), "servers", options)
        })?;
    }
    Ok(())
}

fn install_claude(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(&home.join(".claude.json"), "mcpServers", options)?;
    }
    merge_json_file(&options.root.join(".mcp.json"), "mcpServers", options)?;
    Ok(())
}

fn install_cursor(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(&home.join(".cursor/mcp.json"), "mcpServers", options)?;
    }
    merge_json_file(
        &options.root.join(".cursor/mcp.json"),
        "mcpServers",
        options,
    )?;
    Ok(())
}

fn install_windsurf(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(
            &home.join(".codeium/windsurf/mcp_config.json"),
            "mcpServers",
            options,
        )?;
    }
    inject_markdown_file(&options.root.join(".windsurfrules"))?;
    Ok(())
}

fn install_codex(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        let path = home.join(".codex/config.toml");
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        backup(&path)?;
        let original = fs::read_to_string(&path).unwrap_or_default();
        let mut document = original.parse::<toml_edit::DocumentMut>()?;
        document["mcp_servers"]["flashmap"]["command"] =
            toml_edit::value(options.flashmap_binary.as_str());
        document["mcp_servers"]["flashmap"]["args"] =
            toml_edit::value(toml_edit::Array::from_iter(["mcp"]));
        fs::write(path, document.to_string())?;
    }
    Ok(())
}

fn install_opencode(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(
            &home.join(".config/opencode/config.json"),
            "mcpServers",
            options,
        )?;
    }
    Ok(())
}

fn install_cline(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(&home.join("Library/Application Support/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json"), "mcpServers", options)
            .or_else(|_| merge_json_file(&home.join(".config/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json"), "mcpServers", options))?;
    }
    Ok(())
}

fn install_roo(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(&home.join("Library/Application Support/Code/User/globalStorage/rooveterinaryinc.roo-cline/settings/mcp_settings.json"), "mcpServers", options)
            .or_else(|_| merge_json_file(&home.join(".config/Code/User/globalStorage/rooveterinaryinc.roo-cline/settings/mcp_settings.json"), "mcpServers", options))?;
    }
    Ok(())
}

fn install_zed(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(
            &home.join(".config/zed/settings.json"),
            "context_servers",
            options,
        )?;
    }
    Ok(())
}

fn install_jetbrains(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        merge_json_file(
            &home.join(".config/JetBrains/mcp.json"),
            "mcpServers",
            options,
        )?;
    }
    Ok(())
}

fn install_goose(options: &InstallOptions) -> Result<(), InstallError> {
    if let Some(home) = config_home() {
        let path = home.join(".config/goose/config.yaml");
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        backup(&path)?;
        let mut value: Value = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_yaml::from_str(&text).ok())
            .unwrap_or_else(|| json!({}));
        if let Some(map) = value.as_object_mut() {
            map.entry("extensions").or_insert_with(|| json!({}));
            if let Some(extensions) = map["extensions"].as_object_mut() {
                extensions.entry("flashmap").or_insert_with(|| {
                    json!({
                        "type":"stdio",
                        "cmd": options.flashmap_binary,
                        "args":["mcp"]
                    })
                });
            }
        }
        fs::write(path, serde_yaml::to_string(&value)?)?;
    }
    Ok(())
}

fn install_aider(options: &InstallOptions) -> Result<(), InstallError> {
    let root = &options.root;
    fs::create_dir_all(root)?;
    inject_markdown_file(&root.join("AGENTS.md"))?;
    Ok(())
}

fn inject_markdown_files(options: &InstallOptions, agent: Agent) -> Result<(), InstallError> {
    inject_markdown_file(&options.root.join("AGENTS.md"))?;
    match agent {
        Agent::Claude => inject_markdown_file(&options.root.join("CLAUDE.md"))?,
        Agent::Cursor => inject_markdown_file(&options.root.join(".cursor/rules/flashmap.mdc"))?,
        Agent::VsCode => {
            inject_markdown_file(&options.root.join(".github/copilot-instructions.md"))?
        }
        Agent::Cline => inject_markdown_file(&options.root.join(".clinerules"))?,
        Agent::Roo => inject_markdown_file(&options.root.join(".roomodes"))?,
        Agent::Windsurf => inject_markdown_file(&options.root.join(".windsurfrules"))?,
        Agent::Codex | Agent::OpenCode => inject_markdown_file(&options.root.join("AGENTS.md"))?,
        Agent::Aider | Agent::Zed | Agent::JetBrains | Agent::Goose => {}
    }
    Ok(())
}

pub fn inject_markdown_file(path: &Path) -> Result<(), InstallError> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let original = fs::read_to_string(path).unwrap_or_default();
    let start = "<!-- FLASHMAP-MCP:START -->";
    let end = "<!-- FLASHMAP-MCP:END -->";
    let updated =
        if let (Some(start_index), Some(end_index)) = (original.find(start), original.find(end)) {
            let end_index = end_index + end.len();
            format!(
                "{}{}{}",
                &original[..start_index],
                AGENTS_TEMPLATE,
                &original[end_index..]
            )
        } else {
            let separator = if original.is_empty() { "" } else { "\n\n" };
            format!("{original}{separator}{AGENTS_TEMPLATE}\n")
        };
    fs::write(path, updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_linux_application_executable_paths() {
        assert_eq!(
            desktop_exec_argument(Path::new("/home/test user/FlashMap/flashmap")),
            "\"/home/test user/FlashMap/flashmap\""
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn installs_macos_app_bundle_into_user_applications() -> Result<(), InstallError> {
        let root =
            std::env::temp_dir().join(format!("flashmap-app-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let current_executable = std::env::current_exe()?;

        let app = install_macos_app(&root, &current_executable, &current_executable)?;
        assert_eq!(app, root.join("Applications/FlashMap.app"));
        assert!(
            app.join("Contents/MacOS/FlashMapCLI").is_file(),
            "the CLI helper must be bundled under a case-distinct name"
        );
        assert_eq!(
            fs::read(app.join("Contents/Resources/AppIcon.icns"))?,
            MACOS_ICON
        );
        assert_eq!(
            fs::read(app.join("Contents/Resources/FlashMapIcon.png"))?,
            MACOS_DOCK_ICON
        );
        assert!(
            app.join(
                "Contents/Resources/FlashMap_FlashMap.bundle/Contents/Resources/MenuBarIcon.png"
            )
            .is_file()
        );
        let signature = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app)
            .output()?;
        assert!(
            signature.status.success(),
            "installed app signature is invalid: {}",
            String::from_utf8_lossy(&signature.stderr).trim()
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn injects_markdown_idempotently() -> Result<(), InstallError> {
        let root = std::env::temp_dir().join(format!("flashmap-install-md-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let path = root.join("AGENTS.md");
        inject_markdown_file(&path)?;
        inject_markdown_file(&path)?;
        let text = fs::read_to_string(path)?;
        assert_eq!(text.matches("<!-- FLASHMAP-MCP:START -->").count(), 1);
        assert_eq!(text.matches("<!-- FLASHMAP-MCP:END -->").count(), 1);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn merges_json_and_toml_without_duplicates() -> Result<(), InstallError> {
        let root =
            std::env::temp_dir().join(format!("flashmap-install-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let options = InstallOptions {
            root: root.clone(),
            flashmap_binary: "flashmap".to_owned(),
        };
        let json_path = root.join("settings.json");
        fs::write(
            &json_path,
            "{\n  // keep this comment\n  \"known\": true\n}\n",
        )?;
        merge_json_file(&json_path, "servers", &options)?;
        merge_json_file(&json_path, "servers", &options)?;
        let json_text = fs::read_to_string(&json_path)?;
        assert_eq!(json_text.matches("\"flashmap\":").count(), 1);

        let toml_path = root.join("config.toml");
        fs::write(&toml_path, "theme = \"dark\"\n")?;
        backup(&toml_path)?;
        let document = fs::read_to_string(&toml_path)?.parse::<toml_edit::DocumentMut>()?;
        let mut document = document;
        document["mcp_servers"]["flashmap"]["command"] =
            toml_edit::value(options.flashmap_binary.as_str());
        fs::write(&toml_path, document.to_string())?;
        let rendered = fs::read_to_string(&toml_path)?;
        assert!(rendered.contains("theme = \"dark\""));
        assert!(rendered.contains("mcp_servers"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn vscode_install_replaces_http_entry_with_workspace_stdio() -> Result<(), InstallError> {
        let root = std::env::temp_dir().join(format!("flashmap-vscode-mcp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let options = InstallOptions {
            root: root.clone(),
            flashmap_binary: "/usr/local/bin/flashmap".to_owned(),
        };
        let path = root.join("mcp.json");
        fs::write(
            &path,
            r#"{"servers":{"flashmap":{"type":"http","url":"http://127.0.0.1:7432"}}}"#,
        )?;

        merge_json_file_entry(&path, "servers", flashmap_workspace_json_command(&options))?;

        let config: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
        assert_eq!(config["servers"]["flashmap"]["type"], "stdio");
        assert_eq!(
            config["servers"]["flashmap"]["command"],
            "/usr/local/bin/flashmap"
        );
        assert_eq!(config["servers"]["flashmap"]["args"], json!(["mcp"]));
        assert_eq!(
            config["servers"]["flashmap"]["cwd"],
            root.to_string_lossy().as_ref()
        );
        assert!(config["servers"]["flashmap"].get("url").is_none());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn maps_all_agent_names() {
        for name in [
            "vscode",
            "claude",
            "cursor",
            "windsurf",
            "codex",
            "opencode",
            "cline",
            "roo",
            "zed",
            "jetbrains",
            "goose",
            "aider",
        ] {
            assert!(Agent::parse_name(name).is_some());
        }
    }
}
