use crate::McpServer;
use anyhow::Result;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::Path;

pub fn serve_stdio<R: BufRead, W: Write>(root: &Path, input: R, mut output: W) -> Result<()> {
    let server = McpServer::new(root);
    if let Err(error) = server.start_watching(root) {
        eprintln!("FlashMap file watcher unavailable: {error}");
    }
    let result = (|| {
        for line in input.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let request: Value = serde_json::from_str(trimmed)?;
            if let Some(response) = server.handle(&request) {
                serde_json::to_writer(&mut output, &response)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
        Ok(())
    })();
    server.stop_watching();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn stdio_returns_json_without_extra_framing() -> Result<(), anyhow::Error> {
        let root = std::env::temp_dir().join(format!("flashmap-stdio-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let input = Cursor::new(format!(
            "{}\n",
            json!({"jsonrpc":"2.0","id":7,"method":"ping","params":{}})
        ));
        let mut output = Vec::new();
        serve_stdio(&root, input, &mut output)?;
        let response: Value = serde_json::from_slice(&output)?;
        assert_eq!(response["id"], 7);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
