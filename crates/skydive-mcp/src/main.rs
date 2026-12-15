//! Standalone `skydive-mcp` binary speaking MCP JSON-RPC 2.0 over `stdio`.

use std::io::{self, BufRead as _, Write as _};

use serde_json::{Value, json};
use skydive_mcp::{
    ComputerAnnotateArgs, ComputerInspectArgs, ComputerSteerArgs, ComputerTaskArgs, JsonRpcRequest,
    McpBackend, McpDispatcher,
};

struct LocalDaemonBackend;

impl McpBackend for LocalDaemonBackend {
    fn run_task(&self, args: ComputerTaskArgs) -> Value {
        json!({
            "status": "queued",
            "goal": args.goal,
            "mode": args.mode,
            "speed": args.speed,
            "max_steps": args.max_steps
        })
    }

    fn steer_task(&self, args: ComputerSteerArgs) -> Value {
        json!({
            "status": "steered",
            "task_id": args.task_id,
            "instruction": args.instruction
        })
    }

    fn annotate(&self, args: ComputerAnnotateArgs) -> Value {
        json!({
            "status": "drawn",
            "count": args.drawings.len()
        })
    }

    fn clear_annotations(&self) -> Value {
        json!({ "status": "cleared" })
    }

    fn inspect(&self, args: ComputerInspectArgs) -> Value {
        json!({
            "include_screenshot": args.include_screenshot,
            "include_ax_tree": args.include_ax_tree,
            "status": "ready"
        })
    }
}

fn main() -> io::Result<()> {
    let dispatcher = McpDispatcher::new(LocalDaemonBackend);
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<JsonRpcRequest>(trimmed) else {
            continue;
        };
        if let Some(resp) = dispatcher.handle(req) {
            let out = serde_json::to_string(&resp)?;
            writeln!(stdout, "{out}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
