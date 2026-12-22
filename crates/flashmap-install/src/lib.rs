pub mod installer;

pub use installer::{
    AGENTS_TEMPLATE, Agent, InstallOptions, inject_markdown_file, install_agent, install_all,
    install_desktop_app,
};
