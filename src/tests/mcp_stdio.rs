use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::Value;

fn temp_config_home(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("superpower-e2e-{label}-{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_mcp_session_args(
    xdg_config_home: &PathBuf,
    extra_args: &[&str],
    requests: &[&str],
) -> Vec<Value> {
    let bin = env!("CARGO_BIN_EXE_superpower-mcp");
    let mut child = Command::new(bin)
        .arg("serve")
        .args(extra_args)
        .env("XDG_CONFIG_HOME", xdg_config_home)
        .env("SUPERPOWER_NO_STATUS_BAR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn superpower-mcp serve");

    {
        let stdin = child.stdin.as_mut().expect("stdin pipe");
        for line in requests {
            writeln!(stdin, "{line}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait superpower-mcp");
    assert!(
        output.status.success(),
        "server exited with {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout)
        .expect("stdout must be valid UTF-8 JSON lines")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("every stdout line must be valid JSON"))
        .collect()
}

fn run_mcp_session(xdg_config_home: &PathBuf, requests: &[&str]) -> Vec<Value> {
    run_mcp_session_args(xdg_config_home, &[], requests)
}

#[test]
fn stdio_initialize_lists_29_tools_and_executes_health_and_batch() {
    let cfg = temp_config_home("smoke");

    let responses = run_mcp_session(
        &cfg,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"e2e","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"health_check","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"actions","arguments":{"steps":[{"tool":"sleep","arguments":{"ms":5}}]}}}"#,
        ],
    );

    assert_eq!(responses.len(), 4);
    assert!(responses[0]["result"]["instructions"].is_string());

    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 29);

    let health_text = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let health: Value = serde_json::from_str(health_text).unwrap();
    assert_eq!(health["server"], "superpower-mcp");
    assert_eq!(health["capabilities_pending"].as_array().unwrap().len(), 0);
    assert_eq!(health["read_only_policy"], false);

    assert_eq!(
        responses[3]["result"]["content"][0]["text"],
        "[1] Sleep: slept 5ms"
    );

    let _ = fs::remove_dir_all(&cfg);
}

#[test]
fn read_only_policy_blocks_mutating_tools_over_stdio() {
    let cfg = temp_config_home("readonly");
    let app_dir = cfg.join("superpower-mcp");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("policy.json"),
        r#"{"read_only":true,"block_password_fields":true,"pause_on_human_override":true,"blocked_apps":[]}"#,
    )
    .unwrap();

    let responses = run_mcp_session(
        &cfg,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"e2e","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"click","arguments":{"x":10,"y":10}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"open","arguments":{"target":"https://example.com"}}}"#,
        ],
    );

    assert_eq!(responses.len(), 3);
    for idx in [1, 2] {
        let err_msg = responses[idx]["error"]["message"].as_str().unwrap();
        assert!(
            err_msg.contains("read_only safety policy is enabled"),
            "unexpected error on response {idx}: {err_msg}"
        );
    }

    let _ = fs::remove_dir_all(&cfg);
}

#[test]
fn compact_profile_exposes_15_universal_tools_and_blocks_dangerous_chords() {
    let cfg = temp_config_home("compact");
    let app_dir = cfg.join("superpower-mcp");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("policy.json"),
        r#"{"block_clipboard_read":true}"#,
    )
    .unwrap();

    let responses = run_mcp_session_args(
        &cfg,
        &["--profile", "compact"],
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"e2e","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"press_keys","arguments":{"keys":"ctrl+alt+delete"}}}"#,
        ],
    );

    assert_eq!(responses.len(), 3);
    let instructions = responses[0]["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("compact universal profile"));

    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in ["click_element", "type_into", "list_windows", "wait_for"] {
        assert!(
            names.contains(&expected),
            "compact profile missing {expected}"
        );
    }

    let err_msg = responses[2]["error"]["message"].as_str().unwrap();
    assert!(
        err_msg.contains("blocked dangerous key chord"),
        "expected blocked chord error, got: {err_msg}"
    );

    let _ = fs::remove_dir_all(&cfg);
}
