//! A plain-text front end. Scripts needing retry tokens or portable previews
//! should use the versioned JSON operations directly.
use super::{Result, Store, dispatch};
use serde_json::{Value, json};
use std::io::Read;
use std::process::ExitCode;

const HELP: &str =
    "prospector decide \"What are you trying to figure out?\" [--provider codex|claude|pi|mock]
    [--workspace ID] [--revision N] [--decision NAME] [--temporary]
    [--intent advise|challenge|investigate] [--model NAME] [--max-words N]
Pass - to read a multiline brief from stdin. Use --workspace ID alone to resume.";

pub(crate) fn command(args: &[String]) -> ExitCode {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match request(args).and_then(dispatch) {
        Ok(out) => {
            println!("{}", out["answer"].as_str().unwrap_or_default());
            if out["workspace_id"] == "temporary" {
                eprintln!("Temporary decision. Nothing was saved.");
            } else if let (Some(id), Some(rev)) =
                (out["workspace_id"].as_str(), out["revision"].as_u64())
            {
                eprintln!(
                    "Workspace {id} · revision {rev} · resume with prospector decide --workspace {id}"
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "{}",
                e.0["error"]
                    .as_str()
                    .unwrap_or("Decision could not be saved.")
            );
            ExitCode::FAILURE
        }
    }
}

fn request(args: &[String]) -> Result<Value> {
    let mut args = args.iter();
    let mut body = json!({"version":1});
    let mut parts = Vec::new();
    while let Some(item) = args.next() {
        let field = match item.as_str() {
            "--temporary" => {
                body["temporary"] = json!(true);
                continue;
            }
            "--provider" => "provider",
            "--model" => "model",
            "--workspace" => "workspace_id",
            "--decision" => "decision_id",
            "--max-words" => "max_words",
            "--intent" => "intent",
            "--revision" => "revision",
            "--" => {
                parts.extend(args.cloned());
                break;
            }
            k if k.starts_with("--") => {
                return Err(format!("Unknown option {k}. See prospector decide --help.").into());
            }
            _ => {
                parts.push(item.clone());
                continue;
            }
        };
        if body.get(field).is_some() {
            return Err(format!("Duplicate {item}.").into());
        }
        let arg = args
            .next()
            .ok_or_else(|| format!("Supply a value for {item}."))?;
        if matches!(field, "max_words" | "revision") {
            body[field] = json!(
                arg.parse::<u64>()
                    .map_err(|_| format!("Use a nonnegative integer for {item}."))?
            )
        } else {
            body[field] = json!(arg)
        }
    }
    if parts.is_empty() && body["workspace_id"].is_string() {
        body["action"] = json!("get");
        return Ok(body);
    }
    let mut text = parts.join(" ");
    if text == "-" {
        text.clear();
        std::io::stdin()
            .lock()
            .take(32769)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
    }
    if text.trim().is_empty() || text.len() > 32768 {
        return Err("Supply a brief of 1 to 32768 bytes.".into());
    }
    if let Some(id) = body["workspace_id"].as_str()
        && body["revision"].is_null()
    {
        body["revision"] = json!(Store::local()?.read(id)?.revision);
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    body["operation_id"] = json!(format!("terminal-{}-{stamp}", std::process::id()));
    body["action"] = json!("decide");
    body["text"] = json!(text);
    Ok(body)
}
