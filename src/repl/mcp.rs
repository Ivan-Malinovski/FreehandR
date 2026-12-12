//! Look up configured servers without starting any of them until the person chooses one.
use super::Repl;
use crate::mcp::{self, Client};
use crate::tui::{self, Choices};
use crate::{session, util};

impl Repl {
    pub(super) fn mcp(&self, arg: &str) {
        let known = mcp::servers(&session::load_settings());
        if known.is_empty() {
            return self.report(
                "No MCP servers. Add one from a shell: `freehand mcp add NAME -- COMMAND [ARGS...]` or \
                `freehand mcp add NAME --url URL`.",
                "dim",
            );
        }
        let names: Vec<_> = known.keys().cloned().collect();
        let name = if arg.is_empty() {
            let Some(log) = &self.log else {
                for (n, v) in &known {
                    self.report(&format!("{n}  {}", mcp::describe(v)), "dim");
                }
                return;
            };
            let rows = known.iter().map(|(k, v)| (k.clone(), mcp::describe(v))).collect();
            let picker = Choices::new("MCP servers", rows).subtitle(
                "Enter asks a server for its tools. The model reaches them from bash (freehand mcp tools, \
                 freehand mcp call).",
            );
            let Some(i) = picker.pick(log) else { return };
            &names[i]
        } else {
            arg
        };
        let Some(spec) = known.get(name).cloned() else {
            return self.report(&format!("No MCP server is called '{name}'; there are: {}.", names.join(", ")), "err");
        };
        let label = mcp::describe(&spec);
        let n = name.to_owned();
        let ask = move |cancel| Client::open(&n, &spec, 30., cancel)?.tools();
        let result = if let Some(log) = &self.log {
            let title = crate::render::clean(&format!("Asking {name} for its tools"));
            let Some(reply) = tui::wait(log, &title, move |cancel, _| ask(cancel)) else { return };
            reply
        } else {
            ask(Default::default())
        };
        match result {
            Ok(tools) => {
                let suffix = if tools.len() == 1 { "" } else { "s" };
                let line = format!("{name} · {label} · {} tool{suffix}", tools.len());
                self.report(&line, "title");
                let rows = tools
                    .iter()
                    .map(|t| {
                        let first = util::s(t, "description").trim().lines().next().unwrap_or("");
                        (crate::render::clean(util::s(t, "name")), crate::render::clean(first))
                    })
                    .collect();
                self.renderer.lock().unwrap().tool_directory(rows);
            }
            Err(e) => self.report(&format!("{name}: {e}"), "err"),
        }
    }
}
