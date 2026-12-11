//! CLI modes of the TermPane binary, dispatched from `main` before any GUI
//! setup. Neither prints anything except protocol output.
//!
//! - `termpane hook`: Claude Code hook command. Reads the hook payload on stdin
//!   and forwards it to the TermPane instance that owns this shell. Always exits
//!   0 silently so it can never block or alter Claude.
//! - `termpane watch`: what TermPane asks of the Claude session in this shell,
//!   streamed to the plugin.
//! - `termpane mcp`: stdio MCP server exposing tab control across every running
//!   TermPane instance.

use crate::control::{self, ENV_PANE, ENV_SOCKET};
use serde_json::{json, Map, Value};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// `termpane tool --list` prints the tool specs as JSON; `termpane tool <name>
/// [<json args>]` runs one and prints its text. Used by the Claude Code plugin,
/// which registers the same tools the MCP server serves.
pub fn run_tool() {
    let mut args = std::env::args().skip(2);
    let name = args.next().unwrap_or_default();
    if name == "--list" {
        let specs: Vec<Value> = tools()
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut t| {
                let schema = t["inputSchema"].take();
                json!({ "name": t["name"], "description": t["description"], "inputSchema": schema })
            })
            .collect();
        println!("{}", Value::Array(specs));
        return;
    }
    let input = args
        .next()
        .and_then(|a| serde_json::from_str::<Value>(&a).ok())
        .unwrap_or_else(|| json!({}));
    match call_tool(&name, &input) {
        Ok(text) => println!("{text}"),
        Err(e) => {
            println!("{e}");
            std::process::exit(1);
        }
    }
}

/// `termpane fork --session <id> [--prompt <text>] [--name <label>]`: run by the
/// plugin's /fork inside a TermPane shell. Opens the fork in a sub-tab of this
/// shell's tab; exits non-zero (so the built-in /fork runs instead) on failure.
pub fn run_fork() {
    let (Ok(socket), Ok(pane)) = (std::env::var(ENV_SOCKET), std::env::var(ENV_PANE)) else {
        eprintln!("not inside a TermPane shell");
        std::process::exit(1);
    };
    let mut req = json!({ "op": "fork", "pane": pane });
    let mut args = std::env::args().skip(2);
    while let Some(flag) = args.next() {
        let value = args.next().unwrap_or_default();
        match flag.as_str() {
            "--session" => req["session"] = json!(value),
            "--prompt" => req["prompt"] = json!(value),
            "--name" => req["name"] = json!(value),
            _ => {}
        }
    }
    match control::request(&PathBuf::from(socket), &req, TIMEOUT) {
        Ok(v) => println!(
            "Forked into TermPane tab \"{}\", nested under this one.",
            v["label"].as_str().unwrap_or_default()
        ),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

/// `termpane watch`: run by the plugin for the life of a Claude session in a
/// TermPane shell. Prints one JSON line per thing TermPane asks of the session
/// (`{"rename": "<name>"}` when the user renames the tab) until TermPane
/// closes the connection.
pub fn run_watch() {
    let (Ok(socket), Ok(pane)) = (std::env::var(ENV_SOCKET), std::env::var(ENV_PANE)) else {
        std::process::exit(1);
    };
    let Ok(stream) = std::os::unix::net::UnixStream::connect(&socket) else {
        std::process::exit(1);
    };
    let mut w = &stream;
    if writeln!(w, "{}", json!({ "op": "watch", "pane": pane })).is_err() {
        std::process::exit(1);
    }
    let mut lines = std::io::BufReader::new(&stream).lines();
    match lines.next() {
        Some(Ok(first)) if serde_json::from_str::<Value>(&first).is_ok_and(|v| v["ok"] == true) => {}
        _ => std::process::exit(1),
    }
    let mut out = std::io::stdout();
    for line in lines.map_while(Result::ok) {
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}

pub fn run_hook() {
    let (Ok(socket), Ok(pane)) = (std::env::var(ENV_SOCKET), std::env::var(ENV_PANE)) else {
        return;
    };
    let mut raw = String::new();
    if std::io::stdin().take(8 * 1024 * 1024).read_to_string(&mut raw).is_err() {
        return;
    }
    let Ok(payload) = serde_json::from_str::<Value>(&raw) else { return };
    let req = json!({ "op": "hook", "pane": pane, "payload": slim_payload(&payload) });
    let _ = control::request(&PathBuf::from(socket), &req, Duration::from_secs(1));
}

/// Keeps only what TermPane reads; tool inputs and responses can be megabytes.
fn slim_payload(p: &Value) -> Value {
    let mut out = Map::new();
    for key in [
        "hook_event_name",
        "session_id",
        "cwd",
        "tool_name",
        "message",
        "notification_type",
        "task",
        "artifact",
        "forced",
        "title",
    ] {
        if let Some(v) = p.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    let mut input = Map::new();
    for key in ["file_path", "notebook_path", "pattern", "description", "url", "query"] {
        if let Some(v) = p["tool_input"].get(key) {
            input.insert(key.to_string(), v.clone());
        }
    }
    if let Some(cmd) = p["tool_input"]["command"].as_str() {
        input.insert("command".into(), json!(cmd.chars().take(200).collect::<String>()));
    }
    out.insert("tool_input".into(), Value::Object(input));
    Value::Object(out)
}

// --- MCP ---------------------------------------------------------------------

const TAB_REF: &str = "Tab id or exact tab label (case-insensitive), as returned by list_tabs.";

fn tools() -> Value {
    json!([
        {
            "name": "list_tabs",
            "description": "List every TermPane tab across all open TermPane windows on this machine: id, label, parent tab (sub-tabs), and for each pane its working directory, the command running in it, and — when Claude Code runs there — its status (thinking, tool, permission, waiting, done) and the files that session changed. A suspended tab (`suspended: true`) runs nothing until the user opens it; read_output and send_input refuse it. Call this first to find a tab.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "read_output",
            "description": "Read the most recent output of a TermPane tab (its active pane) or a specific pane, as plain text with colors stripped. Use it to check a dev server, test run or build in another tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Pane id (overrides tab)." },
                    "lines": { "type": "integer", "description": "How many trailing lines to return (default 100, max 2000)." }
                }
            }
        },
        {
            "name": "send_input",
            "description": "Type text into a TermPane tab (its active pane) or a specific pane, as if the user typed it. By default presses Enter afterwards, so the text runs as a command.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Pane id (overrides tab)." },
                    "text": { "type": "string", "description": "Text to type." },
                    "press_enter": { "type": "boolean", "description": "Press Enter after the text (default true)." }
                },
                "required": ["text"]
            }
        },
        {
            "name": "open_tab",
            "description": "Open a new TermPane tab running an interactive shell, optionally in a directory, with a startup command and a name. With parent_tab it opens as a sub-tab nested under that tab. Opens in the TermPane window you are running in, or the one that owns parent_tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cwd": { "type": "string", "description": "Working directory (absolute or ~/...)." },
                    "command": { "type": "string", "description": "Command typed into the shell after it starts; the tab stays open when it exits." },
                    "name": { "type": "string", "description": "Tab label." },
                    "parent_tab": { "type": "string", "description": TAB_REF }
                }
            }
        },
        {
            "name": "open_browser",
            "description": "Open a TermPane browser tab (a WebKit web view, like Safari) on a URL, optionally named and nested under parent_tab. The page loads right away, even before the user looks at the tab, so you can inspect it with browser_read, browser_console and browser_eval: e.g. open the dev server you just started and check it renders without errors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "URL, e.g. http://localhost:5173 (a bare localhost:5173 or example.com works too)." },
                    "name": { "type": "string", "description": "Tab label (default: the page title)." },
                    "parent_tab": { "type": "string", "description": TAB_REF }
                }
            }
        },
        {
            "name": "browser_read",
            "description": "Read a TermPane browser tab: current URL, title, load state and the page's visible text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "max_chars": { "type": "integer", "description": "Maximum characters of text (default 20000)." }
                }
            }
        },
        {
            "name": "browser_console",
            "description": "Console messages (log, info, warn, error, debug), uncaught errors, unhandled promise rejections and failed resource loads of the page in a TermPane browser tab, oldest first. Needs debug mode (browser_debug) on: capture starts when it is turned on and keeps going across reloads.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "limit": { "type": "integer", "description": "How many recent entries (default 100, max 500)." },
                    "clear": { "type": "boolean", "description": "Empty the buffer after reading, to see only what comes next." }
                }
            }
        },
        {
            "name": "browser_eval",
            "description": "Run JavaScript in the page of a TermPane browser tab and get its result as JSON. Give an expression (`document.querySelectorAll('li').length`) or a function body that uses `return`; promises are awaited (e.g. `return await (await fetch('/api/health')).json()`). Runs as the page itself, with its cookies and session. Times out after 8 s.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "script": { "type": "string", "description": "JavaScript expression, or function body with `return`." }
                },
                "required": ["script"]
            }
        },
        {
            "name": "browser_debug",
            "description": "Turn debug mode on or off for a TermPane browser tab. On: the page's console output, errors and fetch/XHR requests are captured (browser_console, browser_network), from now on and across reloads; the tab shows a red recording dot (the user can switch it too). Off (the default): nothing of ours runs in the page. Turn it on when you start investigating and off when you're done.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "enabled": { "type": "boolean" }
                },
                "required": ["enabled"]
            }
        },
        {
            "name": "browser_network",
            "description": "Network activity of the page in a TermPane browser tab: fetch/XHR calls (method, URL, status, timing, errors) captured while debug mode is on, and optionally every resource the page loaded (scripts, styles, images…, from the Resource Timing API, available even with debug mode off).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "limit": { "type": "integer", "description": "How many recent entries (default 100, max 300)." },
                    "clear": { "type": "boolean", "description": "Empty the request buffer after reading." },
                    "include_resources": { "type": "boolean", "description": "Also list resource loads (default false)." }
                }
            }
        },
        {
            "name": "browser_screenshot",
            "description": "Screenshot of what the page in a TermPane browser tab shows (its viewport), saved as a PNG; returns the file path — open it with your file-reading tool to look at it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." }
                }
            }
        },
        {
            "name": "browser_snapshot",
            "description": "The visible interactive elements (links, buttons, inputs, selects, checkboxes…) and headings of the page in a TermPane browser tab, one per line, indented by nesting, each with a [ref] number. Pass a ref to browser_click / browser_fill / browser_press_key. Refs last until the next snapshot or navigation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "max_elements": { "type": "integer", "description": "Maximum elements listed (default 400)." }
                }
            }
        },
        {
            "name": "browser_click",
            "description": "Click an element of the page in a TermPane browser tab, by snapshot ref or CSS selector (scrolls it into view, sends pointer and mouse events, then click()). Events are synthetic: fine for app logic, but the page can tell them from a real user's.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "ref": { "type": "integer", "description": "Element ref from browser_snapshot." },
                    "selector": { "type": "string", "description": "CSS selector (instead of ref)." }
                }
            }
        },
        {
            "name": "browser_fill",
            "description": "Set the value of an input, textarea, select (by option value or text), checkbox/radio (\"true\"/\"false\") or contenteditable in a TermPane browser tab, firing input and change events (works with React/Vue controlled inputs). With submit, submits its form (or presses Enter).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "ref": { "type": "integer", "description": "Element ref from browser_snapshot." },
                    "selector": { "type": "string", "description": "CSS selector (instead of ref)." },
                    "value": { "type": "string" },
                    "submit": { "type": "boolean", "description": "Submit afterwards (default false)." }
                },
                "required": ["value"]
            }
        },
        {
            "name": "browser_press_key",
            "description": "Send a key (Enter, Escape, Tab, ArrowDown, a letter…) to an element of the page in a TermPane browser tab (by ref or selector), or to the focused element. Enter in a form input submits the form.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "key": { "type": "string" },
                    "ref": { "type": "integer", "description": "Element ref from browser_snapshot." },
                    "selector": { "type": "string", "description": "CSS selector (instead of ref)." }
                },
                "required": ["key"]
            }
        },
        {
            "name": "browser_wait_for",
            "description": "Wait until some text appears on the page of a TermPane browser tab and/or a CSS selector matches (or, with gone, until it disappears). Up to timeout_ms (default 5000, max 7000).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "text": { "type": "string" },
                    "selector": { "type": "string" },
                    "gone": { "type": "boolean" },
                    "timeout_ms": { "type": "integer" }
                }
            }
        },
        {
            "name": "browser_navigate",
            "description": "Load a URL in a TermPane browser tab, or go back / forward / reload, and wait (up to 8 s) for the page to finish loading. Returns the new URL and title.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "description": TAB_REF },
                    "pane": { "type": "string", "description": "Browser pane id (overrides tab)." },
                    "url": { "type": "string", "description": "URL to load." },
                    "action": { "type": "string", "enum": ["back", "forward", "reload"], "description": "Instead of url." }
                }
            }
        },
        {
            "name": "focus_tab",
            "description": "Bring a TermPane tab to the front so the user sees it.",
            "inputSchema": {
                "type": "object",
                "properties": { "tab": { "type": "string", "description": TAB_REF } },
                "required": ["tab"]
            }
        },
        {
            "name": "close_tab",
            "description": "Close a TermPane tab, killing every process running in it. Its sub-tabs stay open and move up a level.",
            "inputSchema": {
                "type": "object",
                "properties": { "tab": { "type": "string", "description": TAB_REF } },
                "required": ["tab"]
            }
        }
    ])
}

pub fn run_mcp() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = msg.get("id").cloned() else { continue };
        let reply = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "termpane", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Controls tabs of the TermPane terminal manager. Use list_tabs to discover tabs, read_output to watch another tab (dev server, tests), send_input to run commands there, open_tab with parent_tab to start helper tabs nested under the user's tab, and open_browser plus the browser_* tools to load, inspect and drive a web page in a browser tab (turn browser_debug on to capture console and network, off when done)."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or_default();
                let args = &msg["params"]["arguments"];
                Ok(match call_tool(name, args) {
                    Ok(text) if name == "browser_screenshot" => {
                        let mut content = vec![json!({ "type": "text", "text": text })];
                        if let Some(png) = screenshot_png(&text) {
                            use base64::Engine;
                            let data = base64::engine::general_purpose::STANDARD.encode(png);
                            content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
                        }
                        json!({ "content": content })
                    }
                    Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                    Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                })
            }
            other => Err(json!({ "code": -32601, "message": format!("method not found: {other}") })),
        };
        let out = match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        };
        if writeln!(stdout, "{out}").is_err() || stdout.flush().is_err() {
            break;
        }
    }
}

/// The PNG a `browser_screenshot` result names.
fn screenshot_png(text: &str) -> Option<Vec<u8>> {
    let path = text.strip_prefix("Screenshot saved to ")?.split(" (").next()?;
    std::fs::read(path).ok()
}

const TIMEOUT: Duration = Duration::from_secs(10);

fn call_tool(name: &str, args: &Value) -> Result<String, String> {
    let instances = control::instances();
    if instances.is_empty() {
        return Err("TermPane is not running.".into());
    }
    let s = |k: &str| args[k].as_str().map(str::to_string);
    match name {
        "list_tabs" => {
            let mut windows = Vec::new();
            for sock in &instances {
                if let Ok(v) = control::request(sock, &json!({ "op": "list" }), TIMEOUT) {
                    windows.push(json!({ "window": v["instance"], "tabs": v["tabs"] }));
                }
            }
            Ok(serde_json::to_string_pretty(&windows).unwrap_or_default())
        }
        "read_output" => {
            let v = first_success(&instances, &json!({
                "op": "read", "tab": s("tab"), "pane": s("pane"), "lines": args["lines"],
            }))?;
            Ok(v["text"].as_str().unwrap_or_default().to_string())
        }
        "send_input" => {
            first_success(&instances, &json!({
                "op": "send", "tab": s("tab"), "pane": s("pane"),
                "text": s("text").unwrap_or_default(),
                "enter": args["press_enter"].as_bool().unwrap_or(true),
            }))?;
            Ok("Sent.".into())
        }
        "open_tab" => {
            let req = json!({
                "op": "open", "cwd": s("cwd"), "command": s("command"), "name": s("name"),
                "parent": s("parent_tab"),
            });
            let v = if s("parent_tab").is_some() {
                first_success(&instances, &req)?
            } else {
                let own = std::env::var(ENV_SOCKET).ok().map(PathBuf::from);
                let target = own.filter(|p| instances.contains(p)).unwrap_or_else(|| instances[0].clone());
                control::request(&target, &req, TIMEOUT)?
            };
            Ok(format!(
                "Opened tab \"{}\" (id {}, pane {}).",
                v["label"].as_str().unwrap_or_default(),
                v["tab"].as_str().unwrap_or_default(),
                v["pane"].as_str().unwrap_or_default()
            ))
        }
        "open_browser" => {
            let req = json!({
                "op": "open_browser", "url": s("url"), "name": s("name"), "parent": s("parent_tab"),
            });
            let v = if s("parent_tab").is_some() {
                first_success(&instances, &req)?
            } else {
                let own = std::env::var(ENV_SOCKET).ok().map(PathBuf::from);
                let target = own.filter(|p| instances.contains(p)).unwrap_or_else(|| instances[0].clone());
                control::request(&target, &req, TIMEOUT)?
            };
            Ok(format!(
                "Opened browser tab \"{}\" (id {}, pane {}).",
                v["label"].as_str().unwrap_or_default(),
                v["tab"].as_str().unwrap_or_default(),
                v["pane"].as_str().unwrap_or_default()
            ))
        }
        "browser_read" | "browser_console" | "browser_eval" | "browser_navigate" | "browser_debug"
        | "browser_network" | "browser_screenshot" | "browser_snapshot" | "browser_click" | "browser_fill"
        | "browser_press_key" | "browser_wait_for" => {
            let mut req = args.clone();
            if !req.is_object() {
                req = json!({});
            }
            req["op"] = json!(name);
            let v = first_success(&instances, &req)?;
            let out = v.get("page").or_else(|| v.get("entries")).or_else(|| v.get("value")).cloned();
            Ok(match out {
                Some(Value::String(text)) => text,
                Some(Value::Object(o)) if name == "browser_snapshot" => format!(
                    "{} — {}{}\n{}",
                    o["title"].as_str().unwrap_or_default(),
                    o["url"].as_str().unwrap_or_default(),
                    if o["truncated"].as_bool() == Some(true) { " (truncated)" } else { "" },
                    o["elements"].as_str().unwrap_or_default()
                ),
                Some(Value::Object(o)) if name == "browser_screenshot" => format!(
                    "Screenshot saved to {} ({}x{} pt).",
                    o["path"].as_str().unwrap_or_default(),
                    o["width"],
                    o["height"]
                ),
                other => serde_json::to_string_pretty(&other.unwrap_or(Value::Null)).unwrap_or_default(),
            })
        }
        "focus_tab" => {
            first_success(&instances, &json!({ "op": "focus", "tab": s("tab") }))?;
            Ok("Focused.".into())
        }
        "close_tab" => {
            first_success(&instances, &json!({ "op": "close", "tab": s("tab") }))?;
            Ok("Closed.".into())
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

/// Tabs and panes are unique across instances, so ask each until one owns it.
fn first_success(instances: &[PathBuf], req: &Value) -> Result<Value, String> {
    let mut last = String::from("not found");
    for sock in instances {
        match control::request(sock, req, TIMEOUT) {
            Ok(v) => return Ok(v),
            // The instance that owns the tab answered with a real failure.
            Err(e) if !e.contains("not found") && !e.contains("unknown op") => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}
