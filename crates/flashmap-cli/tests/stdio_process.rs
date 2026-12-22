use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn spawned_flashmap_mcp_handles_real_json_rpc() -> Result<(), Box<dyn std::error::Error>> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_flashmap"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let started = Instant::now();
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {}
    });
    let mut stdin = child.stdin.take().ok_or(std::io::Error::new(
        std::io::ErrorKind::BrokenPipe,
        "missing flashmap stdin",
    ))?;
    writeln!(stdin, "{request}")?;
    drop(stdin);

    let output = child.wait_with_output()?;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(output.status.success());

    let text = String::from_utf8(output.stdout)?;
    let response: Value = serde_json::from_str(text.trim())?;
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], 1);
    assert_eq!(
        response["result"]["tools"].as_array().map(Vec::len),
        Some(8)
    );
    Ok(())
}
