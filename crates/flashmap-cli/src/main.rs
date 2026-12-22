use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use flashmap_cli::hud;
#[cfg(feature = "desktop")]
use flashmap_cli::tray;
use flashmap_install::{
    Agent, InstallOptions, inject_markdown_file, install_agent, install_all, install_desktop_app,
};
use flashmap_mcp::{http, ipc, stdio};
use std::fs;
use std::io;
use std::time::Instant;

const FLASHMAP_BANNER: &str = r#"
  _____  _              _     __  __
 |  ___|| |  __ _  ___ | |__ |  \/  |  __ _  _ __
 | |_   | | / _` |/ __|| '_ \| |\/| | / _` || '_ \
 |  _|  | || (_| |\__ \| | | | |  | || (_| || |_) |
 |_|    |_| \__,_||___/|_| |_|_|  |_|\__,_|| .__/
                                           |_|
"#;

#[derive(Parser)]
#[command(
    name = "flashmap",
    about = "FlashMap MCP",
    long_about = "FlashMap MCP - sub-second repository intelligence",
    before_help = FLASHMAP_BANNER,
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Mcp,
    Daemon {
        #[arg(long, default_value_t = 7432)]
        port: u16,
    },
    Install {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, conflicts_with_all = ["all", "agent"])]
        app: bool,
    },
    Top,
    #[cfg(feature = "desktop")]
    App,
    Context {
        #[arg(long, default_value_t = 8000)]
        tokens: usize,
    },
    Bench {
        #[arg(long, default_value_t = 50000)]
        synthetic_files: usize,
        #[arg(long)]
        current_checkout: bool,
        #[arg(long)]
        source_graph: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Mcp => {
            let root = std::env::current_dir()?;
            stdio::serve_stdio(&root, io::stdin().lock(), io::stdout().lock())?;
        }
        Commands::Daemon { port } => {
            let root = std::env::current_dir()?;
            let server = flashmap_mcp::McpServer::new(&root);
            if let Err(error) = server.start_watching(&root) {
                eprintln!("FlashMap file watcher unavailable: {error}");
            }
            ipc::start_ipc(server.telemetry_handle())?;
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(http::serve_http(server, port))?;
        }
        Commands::Install { all, agent, app } => {
            let options = InstallOptions::current()?;
            if app {
                let destination = install_desktop_app(&options)?;
                println!(
                    "Installed FlashMap desktop app to {}",
                    destination.display()
                );
            } else if all {
                inject_markdown_file(&options.root.join("AGENTS.md"))?;
                install_all(&options)?;
            } else if let Some(name) = agent {
                inject_markdown_file(&options.root.join("AGENTS.md"))?;
                let agent = Agent::parse_name(&name)
                    .ok_or_else(|| anyhow::anyhow!("unknown agent: {name}"))?;
                install_agent(&options, agent)?;
            } else {
                inject_markdown_file(&options.root.join("AGENTS.md"))?;
                install_all(&options)?;
            }
        }
        Commands::Top => hud::run_top()?,
        #[cfg(feature = "desktop")]
        Commands::App => tray::run()?,
        Commands::Context { tokens } => {
            let root = std::env::current_dir()?;
            let index = flashmap_core::RepositoryIndex::build(&root);
            let architecture = index.get_repo_architecture(None, tokens)?;
            let text = serde_json::to_string_pretty(&architecture)?;
            let packer = flashmap_core::ContextPacker::new(tokens);
            print!("{}", packer.pack(&[("FlashMap architecture", &text)]));
        }
        Commands::Bench {
            synthetic_files,
            current_checkout,
            source_graph,
        } => {
            let root = if current_checkout {
                std::env::current_dir()?
            } else {
                let root =
                    std::env::temp_dir().join(format!("flashmap-bench-{}", std::process::id()));
                let _ = fs::remove_dir_all(&root);
                fs::create_dir_all(&root)?;
                for index in 0..synthetic_files {
                    let (extension, source) = if source_graph {
                        match index % 4 {
                            0 => ("rs", format!("pub fn synthetic_{index}() {{}}\n")),
                            1 => ("py", format!("def synthetic_{index}():\n    pass\n")),
                            2 => ("ts", format!("export function synthetic_{index}() {{}}\n")),
                            _ => (
                                "go",
                                format!("package synthetic\n\nfunc Synthetic{index}() {{}}\n"),
                            ),
                        }
                    } else {
                        let (extension, source) = match index % 4 {
                            0 => ("rs", "pub struct Synthetic;\n"),
                            1 => ("py", "class Synthetic:\n    pass\n"),
                            2 => ("ts", "export interface Synthetic { value: number }\n"),
                            _ => ("go", "package synthetic\n\ntype Synthetic struct{}\n"),
                        };
                        (extension, source.to_owned())
                    };
                    fs::write(root.join(format!("synthetic_{index}.{extension}")), source)?;
                }
                root
            };
            let started = Instant::now();
            let index = flashmap_core::RepositoryIndex::build(&root);
            let elapsed = started.elapsed();
            println!(
                "FlashMap {} index: {} files in {:.3} ms",
                if current_checkout {
                    "current-checkout"
                } else {
                    "synthetic"
                },
                index.get_repo_architecture(None, 8000)?.file_count,
                elapsed.as_secs_f64() * 1000.0
            );
            if !current_checkout
                && !source_graph
                && elapsed >= std::time::Duration::from_millis(800)
            {
                bail!(
                    "FlashMap cold-index SLA failed: {:.3} ms exceeds 800 ms",
                    elapsed.as_secs_f64() * 1000.0
                );
            }
            if source_graph {
                let graph_started = Instant::now();
                let mut diagnostics = index.get_source_graph_status();
                while matches!(
                    diagnostics.status.as_str(),
                    "queued" | "building" | "resolving"
                ) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    diagnostics = index.get_source_graph_status();
                }
                println!(
                    "Source graph: status={} elapsed={:.3} ms coverage={}/{} source files",
                    diagnostics.status,
                    graph_started.elapsed().as_secs_f64() * 1000.0,
                    diagnostics.indexed_source_files,
                    diagnostics.total_source_files
                );
                if let Some(reason) = diagnostics.partial_reason {
                    println!("Source graph limitation: {reason}");
                }
            }
            if !current_checkout {
                fs::remove_dir_all(root)?;
            }
        }
    }
    Ok(())
}
