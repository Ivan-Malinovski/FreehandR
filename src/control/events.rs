use super::Listener;
use crate::runtime::agent::{thousands, Observer};
use crate::{
    export, inputs, render,
    util::{s, truthy},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(crate) const OUTPUT_MAX: usize = 20_000;

pub(crate) fn clip(text: &str) -> String {
    let n = text.chars().count();
    if n <= OUTPUT_MAX {
        return text.to_string();
    }
    let start = text.chars().take(OUTPUT_MAX / 2).collect::<String>();
    let end = text.chars().skip(n - OUTPUT_MAX / 2).collect::<String>();
    format!("{start}\n… {} characters …\n{end}", thousands((n - OUTPUT_MAX) as i64))
}

fn edit(data: &Value, you: bool) -> Value {
    if let Some(viewed) = data["viewed"].as_array().filter(|v| !v.is_empty()) {
        return json!({"type":"context_edit","viewed":true,"note":render::viewed_note(viewed)});
    }
    json!({"type":"context_edit","you":you,"note":render::edit_note(data),
        "tokens_before":data["tokens_before"],"tokens_after":data["tokens_after_est"]})
}

fn tool(dir: &Path, e: &Value) -> Value {
    let result = &e["result"];
    let done = truthy(Some(result));
    let args = e["args"].get("_truncated").map_or_else(|| e["args"].clone(), |c| json!({"command":c}));
    let mut item = json!({"type":"tool","name":e["kind"],"args":args,"done":done,"ok":true,"status":"",
        "at":result["ts"]});
    if !done {
        item["ok"] = json!(false);
        item["status"] = json!(if e["stopped"] == true { "stopped" } else { "no result" });
    } else if e["kind"] == "bash" {
        let took = format!("{:.1}s", result["duration_s"].as_f64().unwrap_or_default());
        let killed = truthy(result.get("killed"));
        let ok = result["exit_code"] == 0 && !killed;
        item["output"] = json!(clip(export::bash_output(dir, e).trim_end_matches('\n')));
        item["ok"] = json!(ok);
        item["status"] = json!(if killed {
            format!("killed after {took}")
        } else if ok {
            took
        } else {
            format!("exit {} · {took}", result["exit_code"])
        });
    }
    item
}

/// Match pictures before filtering out rewound turns. A rewind preserves the old files for branch replay.
pub(crate) fn history(dir: &Path) -> Vec<Value> {
    let mut stored = export::stored_images(dir).into_iter();
    let mut pictures = HashMap::new();
    for e in export::journal(dir) {
        if e["kind"] == "user" {
            let n = e["images"].as_u64().unwrap_or_default() as usize;
            if n > 0 {
                let files = stored
                    .by_ref()
                    .take(n)
                    .filter_map(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
                    .collect::<Vec<_>>();
                pictures.insert(e["ts"].to_string(), files);
            }
        }
    }
    let mut out: Vec<Value> = vec![];
    let mut asked = 0;
    for e in export::timeline(dir) {
        let at = &e["ts"];
        let event = match s(&e, "kind") {
            "user" => {
                let pictures = pictures.get(&at.to_string()).map(Vec::as_slice).unwrap_or_default();
                let mut item = json!({"type":"user","text":e["text"],"queued":e["queued"],"at":at,
                    "images":e["images"],"pictures":pictures});
                if e["queued"] != true {
                    item["n"] = json!(asked);
                    asked += 1
                }
                item
            }
            "shared" => json!({"type":"shared","text":clip(s(&e,"text"))}),
            "assistant" | "reasoning" => {
                let kind = if e["kind"] == "reasoning" { "thought" } else { "assistant" };
                json!({"type":kind,"text":e["text"],"at":at})
            }
            "finish" => json!({"type":"finish","summary":e["summary"],"at":at}),
            "edit" => edit(&e, e["you"] == true),
            "compaction" | "compaction_failed" => json!({"type":"compaction","note":render::compaction_note(&e)}),
            "interrupt" => {
                if let Some(last) = out.last_mut().filter(|v| v["type"] == "assistant") {
                    last["cut"] = json!(true);
                }
                json!({"type":"interrupt","at":at})
            }
            "refusal" => json!({"type":"turn_end","status":"stopped_refusal","summary":""}),
            "turn_end" => json!({"type":"turn_end","status":e["status"],"summary":e["summary"],"at":at}),
            "changes" => json!({"type":"changes","files":e["files"],"commit":e["commit"],"to":e["to"]}),
            "bash" | "apply_patch" | "view_image" => tool(dir, &e),
            _ => continue,
        };
        out.push(event);
    }
    out
}

struct Tail(mpsc::Sender<()>, Option<JoinHandle<()>>);
impl Drop for Tail {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(handle) = self.1.take() {
            let _ = handle.join();
        }
    }
}

fn follow(path: PathBuf, command: &str, emit: Listener) -> Tail {
    let (stop, done) = mpsc::channel();
    let offset = command.len() + 3;
    let handle = thread::spawn(move || {
        let mut file = None;
        let mut n = 0;
        let mut pending = vec![];
        while n < OUTPUT_MAX && done.recv_timeout(Duration::from_millis(200)) == Err(mpsc::RecvTimeoutError::Timeout) {
            if file.is_none() {
                if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    continue;
                }
                let Ok(mut f) = std::fs::File::open(&path) else { continue };
                if std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(offset as u64)).is_err() {
                    break;
                }
                file = Some(f);
            }
            if file.as_mut().unwrap().take((OUTPUT_MAX * 4) as u64).read_to_end(&mut pending).is_err() {
                break;
            }
            let end = match std::str::from_utf8(&pending) {
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                _ => pending.len(),
            };
            if end == 0 {
                continue;
            }
            let delta = String::from_utf8_lossy(&pending[..end]).chars().take(OUTPUT_MAX - n).collect::<String>();
            n += delta.chars().count();
            emit(json!({"type":"tool_output","delta":delta}));
            pending.drain(..end);
        }
    });
    Tail(stop, Some(handle))
}

fn finished(data: &Value) -> Value {
    let result = s(data, "result");
    let (mut output, mut ok, mut status) = (result, true, String::new());
    if data["name"] == "bash" {
        let (body, tail) = result.rsplit_once('\n').unwrap_or(("", result));
        if tail.starts_with('[') {
            output = body;
            ok = tail.starts_with("[exit 0");
            status = tail.trim_matches(['[', ']']).split(", ").skip(usize::from(ok)).collect::<Vec<_>>().join(" · ");
        } else {
            ok = false;
            status = "not run".into();
        }
    }
    json!({"type":"tool_end","name":data["name"],"output":clip(output),"ok":ok,"status":status})
}

pub(super) fn observer(dir: PathBuf, emit: Listener) -> Observer {
    let mut tail = None;
    let mut retry = false;
    Box::new(move |kind, data| {
        let event = match kind {
            "model_call" => json!({"type":"model_call","turn":data["turn"]}),
            "stream" => {
                if retry {
                    retry = false;
                    emit(json!({"type":"retry_end"}));
                }
                match s(data, "event") {
                    "response.output_text.delta" => json!({"type":"text","delta":data["data"]["delta"]}),
                    "response.reasoning_summary_text.delta" => {
                        json!({"type":"reasoning","delta":data["data"]["delta"]})
                    }
                    "response.output_item.done" | "response.completed" | "response.reasoning_summary_part.done" => {
                        json!({"type":"block_end"})
                    }
                    _ => return,
                }
            }
            "tool_start" => {
                emit(json!({"type":"tool_start","name":data["name"],"args":data["args"]}));
                if data["name"] == "bash" {
                    tail = Some(follow(s(data, "output").into(), s(&data["args"], "command"), emit.clone()));
                }
                return;
            }
            "tool_end" => {
                tail.take();
                finished(data)
            }
            "compaction_start" => json!({"type":kind}),
            "compaction" | "compaction_failed" => json!({"type":"compaction","note":render::compaction_note(data)}),
            "transcript_edit" => edit(data, data["when"] == "between turns"),
            "delivered" => {
                let pictures = data["images"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|part| {
                        let (_, payload) = s(part, "image_url").split_once(',')?;
                        let p = inputs::store_image(&dir, &STANDARD.decode(payload).ok()?).ok()?;
                        Some(p.file_name()?.to_string_lossy().into_owned())
                    })
                    .collect::<Vec<_>>();
                json!({"type":"user","text":data["text"],"queued":true,"images":pictures.len(),"pictures":pictures})
            }
            "retry" | "transport_fallback" => {
                retry = kind == "retry";
                let mut ev = data.clone();
                ev["type"] = json!(kind);
                ev
            }
            _ => return,
        };
        emit(event)
    })
}
