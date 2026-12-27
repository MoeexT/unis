//! Opt-in, read-only local Model Context Protocol (MCP) server over stdio (`unis mcp`).
//!
//! Never opens a network socket, never runs as a background daemon, and exposes strictly
//! read-only inspection tools (`list_installed_apps`, `get_app_details`,
//! `list_operation_history`, `lookup_owner`, `scan_leftovers_preview`, `list_backups`).

use std::io::{BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unis_app::AppError;
use unis_core::{
    AppEnrichment, BackupSummary, InstalledApp, LeftoverPreview, OperationHistory, OwnershipLookup,
    build_info,
};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Read-only backend queried by the stdio MCP server (mockable in contract tests).
pub trait McpBackend {
    fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError>;
    fn enrich_app(&self, app: &InstalledApp, compute_footprint: bool) -> AppEnrichment;
    fn history(&self) -> Result<OperationHistory, AppError>;
    fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, AppError>;
    fn scan_leftovers_preview(&self, target: &str) -> Result<LeftoverPreview, AppError>;
    fn list_backups(&self) -> Result<Vec<BackupSummary>, AppError>;
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

/// Serve newline-delimited JSON-RPC 2.0 MCP requests from `reader` to `writer` until EOF.
pub fn serve_stdio<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    backend: &dyn McpBackend,
) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            Ok(req) => handle_request(req, backend),
            Err(err) => Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: format!("parse error: {err}"),
                }),
            }),
        };
        if let Some(resp) = response {
            serde_json::to_writer(&mut writer, &resp)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn handle_request(req: JsonRpcRequest, backend: &dyn McpBackend) -> Option<JsonRpcResponse> {
    if req.jsonrpc != "2.0" {
        return req
            .id
            .map(|id| error_resp(id, -32600, "jsonrpc must be 2.0"));
    }
    // Notifications have no `id` and expect no response.
    let id = req.id?;

    let resp = match req.method.as_str() {
        "initialize" => ok_resp(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "unis",
                    "version": build_info::VERSION,
                    "readOnly": true
                }
            }),
        ),
        "ping" => ok_resp(id, json!({})),
        "tools/list" => ok_resp(id, json!({ "tools": tool_definitions() })),
        "tools/call" => handle_tool_call(id, &req.params, backend),
        other => error_resp(id, -32601, &format!("method not found: {other}")),
    };
    Some(resp)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_installed_apps",
            "description": "Read-only list of installed Windows applications (optionally filtered by search query or system/update visibility).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_system_and_updates": { "type": "boolean", "default": false },
                    "query": { "type": "string" }
                }
            }
        },
        {
            "name": "get_app_details",
            "description": "Read-only rich metadata for a single app (Authenticode signature status, broken entry status, silent hint, optional disk footprint breakdown).",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string" },
                    "include_footprint": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "list_operation_history",
            "description": "Read-only local history of uninstall receipts, cleanup runs, and backup restores.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }
        },
        {
            "name": "lookup_owner",
            "description": "Read-only ownership lookup resolving which installed app owns a file, shortcut (.lnk), or folder path.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" }
                }
            }
        },
        {
            "name": "scan_leftovers_preview",
            "description": "Read-only leftover scan preview for an app id or exact name (never deletes or modifies anything).",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string" }
                }
            }
        },
        {
            "name": "list_backups",
            "description": "Read-only summary of quarantine backups stored on this PC.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }
    ])
}

fn handle_tool_call(id: Value, params: &Value, backend: &dyn McpBackend) -> JsonRpcResponse {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_resp(id, -32602, "missing tool name");
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match name {
        "list_installed_apps" => {
            let include_all = args
                .get("include_system_and_updates")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase);
            match backend.list_installed() {
                Ok(mut apps) => {
                    if !include_all {
                        apps.retain(|a| !a.system_component && !a.is_update);
                    }
                    if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
                        apps.retain(|a| {
                            a.name.to_ascii_lowercase().contains(&q)
                                || a.id.to_ascii_lowercase().contains(&q)
                                || a.publisher
                                    .as_deref()
                                    .is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                        });
                    }
                    tool_json_result(id, &json!({ "count": apps.len(), "apps": apps }))
                }
                Err(err) => tool_error_result(id, &err.to_string()),
            }
        }
        "get_app_details" => {
            let Some(target) = args.get("target").and_then(Value::as_str) else {
                return error_resp(id, -32602, "missing required argument 'target'");
            };
            let include_footprint = args
                .get("include_footprint")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match backend.list_installed() {
                Ok(apps) => match unis_app::resolve_target(&apps, target) {
                    Ok(app) => {
                        let enrichment = backend.enrich_app(app, include_footprint);
                        tool_json_result(id, &json!({ "app": app, "enrichment": enrichment }))
                    }
                    Err(err) => tool_error_result(id, &err.to_string()),
                },
                Err(err) => tool_error_result(id, &err.to_string()),
            }
        }
        "list_operation_history" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as usize).min(500));
            match backend.history() {
                Ok(mut history) => {
                    if let Some(max) = limit {
                        history.entries.truncate(max);
                    }
                    tool_json_result(id, &history)
                }
                Err(err) => tool_error_result(id, &err.to_string()),
            }
        }
        "lookup_owner" => {
            let Some(path) = args.get("path").and_then(Value::as_str) else {
                return error_resp(id, -32602, "missing required argument 'path'");
            };
            match backend.lookup_owner_path(path) {
                Ok(lookup) => tool_json_result(id, &lookup),
                Err(err) => tool_error_result(id, &err.to_string()),
            }
        }
        "scan_leftovers_preview" => {
            let Some(target) = args.get("target").and_then(Value::as_str) else {
                return error_resp(id, -32602, "missing required argument 'target'");
            };
            match backend.scan_leftovers_preview(target) {
                Ok(preview) => tool_json_result(id, &preview),
                Err(err) => tool_error_result(id, &err.to_string()),
            }
        }
        "list_backups" => match backend.list_backups() {
            Ok(backups) => tool_json_result(id, &json!({ "backups": backups })),
            Err(err) => tool_error_result(id, &err.to_string()),
        },
        other => error_resp(
            id,
            -32601,
            &format!("unknown or disallowed (write) tool: {other}"),
        ),
    }
}

fn ok_resp(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    }
}

fn error_resp(id: Value, code: i32, message: &str) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: message.to_string(),
        }),
    }
}

fn tool_json_result<T: Serialize>(id: Value, payload: &T) -> JsonRpcResponse {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| "{}".to_string());
    ok_resp(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        }),
    )
}

fn tool_error_result(id: Value, message: &str) -> JsonRpcResponse {
    ok_resp(
        id,
        json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true
        }),
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::path::PathBuf;

    use unis_core::{AppSource, InstallScope, RegistryHive, RegistryView};
    use unis_platform::PlatformError;

    use super::*;

    struct FakeMcpBackend {
        apps: Vec<InstalledApp>,
    }

    impl McpBackend for FakeMcpBackend {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Ok(self.apps.clone())
        }

        fn enrich_app(&self, app: &InstalledApp, _compute_footprint: bool) -> AppEnrichment {
            AppEnrichment {
                app_id: app.id.clone(),
                ..AppEnrichment::default()
            }
        }

        fn history(&self) -> Result<OperationHistory, AppError> {
            Ok(OperationHistory::default())
        }

        fn lookup_owner_path(&self, _path: &str) -> Result<OwnershipLookup, AppError> {
            Err(AppError::Platform(PlatformError::OwnerLookupPath))
        }

        fn scan_leftovers_preview(&self, _target: &str) -> Result<LeftoverPreview, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn list_backups(&self) -> Result<Vec<BackupSummary>, AppError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn stdio_mcp_handles_initialize_tools_list_readonly_queries_and_rejects_unknown_tools() {
        let app = InstalledApp {
            id: "hkcu:64:Contoso".to_string(),
            name: "Contoso Studio".to_string(),
            version: Some("2.0.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: Some(1024),
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        };
        let backend = FakeMcpBackend { apps: vec![app] };
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_installed_apps","arguments":{"query":"contoso"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_app_details","arguments":{"target":"Contoso Studio"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"uninstall_app","arguments":{"target":"Contoso Studio"}}}"#,
            "\n",
        );

        let mut out = Vec::new();
        serve_stdio(Cursor::new(input.as_bytes()), &mut out, &backend).expect("serve stdio");
        let lines: Vec<Value> = String::from_utf8(out)
            .expect("utf8")
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid json line"))
            .collect();

        // Notification produces no response, so 5 responses for ids 1..=5.
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["result"]["serverInfo"]["readOnly"], true);
        let tools = lines[1]["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 6);
        let list_text = lines[2]["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        assert!(list_text.contains("Contoso Studio"));
        let details_text = lines[3]["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        assert!(details_text.contains("hkcu:64:Contoso"));
        // Mutating / unknown tool is rejected with JSON-RPC -32601.
        assert_eq!(lines[4]["error"]["code"], -32601);
    }
}
