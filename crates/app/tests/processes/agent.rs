//! The last messages from the backend can arrive while the agent checks that the file on disk is still the same.
//! Play the backend to choose their exact order, including messages that would usually arrive much earlier.

#[path = "../mcp/host.rs"]
mod host;

use crate::{empty_folder, roles};
use host::Agent;
use protocol::{Event, Request, Response, Stamp, ToBackend, ToUi, ToolState, frame};
use serde_json::json;
use std::io::{self, Stdin};
use std::process::Command;
use std::{env, fs};

pub fn test() {
    let folder = ui::real_folder(&empty_folder("agent"));
    let trust = json!({folder.to_str().unwrap():true});
    fs::write(folder.join("trusted-folders.json"), trust.to_string()).unwrap();
    let mut command = Command::new(env::current_exe().unwrap());
    command.arg("agent server").env(roles::TOOLS, "agent").env("HOME", &folder).current_dir(&folder);
    let mut agent = Agent::start(&mut command);
    let params = json!({"name":"problems","arguments":{"file":"a.py"}});
    let result = agent.ask("tools/call", params);
    let answer = result["content"][0]["text"].as_str().unwrap();
    assert!(answer.contains("ty unchecked. Still loading, ask again."), "{answer}");
    assert!(answer.contains("ruff reports no problems."), "{answer}");
    assert!(agent.end().is_empty());
}

pub fn serve() {
    let folder = env::current_dir().unwrap();
    superedit::serve_agent(&folder, &folder).unwrap();
}

pub fn backend(input: Stdin, mut output: superedit::Output) -> io::Result<()> {
    let mut input = input.lock();
    while let Some(message) = frame::read_frame(&mut input)? {
        match message {
            ToBackend::Request { id, body } => {
                let answer = match body {
                    Request::OpenAgentFolder { .. } => Response::Done,
                    Request::ReadSource { .. } => {
                        Response::File { text: String::new(), stamp: Stamp::of(b""), through_link: false }
                    }
                    _ => panic!("{body:?}"),
                };
                output(&ToUi::Response { id, result: Ok(answer) })?;
            }
            ToBackend::Sync(snapshot) => {
                let (path, version) = (snapshot.path, snapshot.version);
                for tool in ["ty", "ruff"] {
                    output(&ToUi::Event(Event::Diagnostics {
                        tool: tool.into(),
                        path: path.clone(),
                        version: Some(version),
                        items: vec![],
                        unchecked_types: None,
                    }))?;
                }
                // Both tools have answered. These events precede the reply to the verification read.
                output(&ToUi::Event(Event::Tool { name: "ty".into(), state: ToolState::Starting }))?;
                for (path, version) in [(path, version - 1), ("other.py".into(), version)] {
                    output(&ToUi::Event(Event::Diagnostics {
                        tool: "ty".into(),
                        path: path.clone(),
                        version: Some(version),
                        items: vec![],
                        unchecked_types: None,
                    }))?;
                    output(&ToUi::Event(Event::Rechecking { tool: "ruff".into(), path: path.clone(), version }))?;
                    output(&ToUi::Event(Event::Unchecked { tool: "ruff".into(), path, version, items: vec![] }))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
