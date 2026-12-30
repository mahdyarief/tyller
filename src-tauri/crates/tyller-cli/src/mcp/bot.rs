use super::*;
use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
};
use tyller_control_protocol::bot;

/// Starting a worker may first make its worktree. A slow start is no refusal.
const WAIT: u64 = 45;

fn no_answer(error: &io::Error) -> Error {
    let late = matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    );
    let (code, message) = if late {
        ("no_answer", "Tyller did not answer in time. This is no refusal and the call may still work, so do not repeat it. The tools of this turn stop here. Tell the owner that this step needs a check in the next message.")
    } else {
        ("turn_ended", "The connection of this turn to Tyller ended, for example because its Space or rights changed. Tell the owner which step is left. Their next message starts a new turn.")
    };
    Error {
        code: code.into(),
        message: message.into(),
    }
}

pub(super) struct Bridge {
    socket: BufReader<UnixStream>,
    tools: Vec<String>,
    lost: Option<Error>,
}

impl Bridge {
    pub(super) fn open() -> io::Result<Self> {
        let socket = UnixStream::from(io::stderr().as_fd().try_clone_to_owned()?);
        socket.peer_addr()?;
        socket.set_read_timeout(Some(Duration::from_secs(7)))?;
        socket.set_write_timeout(Some(Duration::from_secs(7)))?;
        let mut socket = BufReader::new(socket);
        let mut proof = [0; 32];
        io::stdin().lock().read_exact(&mut proof)?;
        socket.get_mut().write_all(&proof)?;
        proof.fill(0);
        let tools: Vec<String> = bot::receive(&mut socket)?;
        if tools.is_empty() || tools.iter().any(|t| !bot::TOOLS.contains(&t.as_str())) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            socket,
            tools,
            lost: None,
        })
    }
}

impl Backend for Bridge {
    const BOT: bool = true;
    fn operations(&mut self) -> Result<Vec<String>, Error> {
        Ok(self.tools.clone())
    }

    fn call(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        if !self.tools.iter().any(|t| t == op) {
            return Err(Error {
                code: "not_offered".into(),
                message: "This turn does not have this tool. Use one of the tools it lists.".into(),
            });
        }
        // A late answer would be read as the answer to the next call.
        if let Some(lost) = &self.lost {
            return Err(lost.clone());
        }
        let call = bot::Call {
            name: op.into(),
            arguments: args,
        };
        let wait = if bot::DIRECT.contains(&op) { 160 } else { WAIT };
        let socket = self.socket.get_mut();
        let sent = socket
            .set_read_timeout(Some(Duration::from_secs(wait)))
            .and_then(|()| bot::send(socket, &call));
        let answer = sent.and_then(|()| bot::receive::<Result<Value, String>>(&mut self.socket));
        answer
            .map_err(|error| self.lost.insert(no_answer(&error)).clone())?
            .map_err(|reason| {
                let (code, message) = reason
                    .split_once(':')
                    .unwrap_or((&reason, "request refused"));
                Error {
                    code: code.into(),
                    message: message.into(),
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_answer_is_no_refusal_and_never_answers_the_next_call() {
        let (socket, mut host) = UnixStream::pair().unwrap();
        let mut bridge = Bridge {
            socket: BufReader::new(socket),
            tools: vec!["task_list".into()],
            lost: None,
        };
        let code = |r: Result<Value, Error>| r.unwrap_err().code;
        assert_eq!(code(bridge.call("agent_stop", json!({}))), "not_offered");
        host.write_all(b"{\"Err\":\"task_held: a reminder is set\"}\n")
            .unwrap();
        let held = bridge.call("task_list", json!({})).unwrap_err();
        assert_eq!(
            (held.code.as_str(), held.message.trim()),
            ("task_held", "a reminder is set")
        );
        let late = no_answer(&io::ErrorKind::WouldBlock.into());
        assert_eq!(late.code, "no_answer");
        bridge.lost = Some(late);
        host.write_all(b"{\"Ok\":{}}\n").unwrap();
        assert_eq!(code(bridge.call("task_list", json!({}))), "no_answer");
        bridge.lost = None;
        bridge.call("task_list", json!({})).unwrap();
        drop(host);
        assert_eq!(code(bridge.call("task_list", json!({}))), "turn_ended");
    }

    #[test]
    fn a_report_review_sees_the_question_and_completion_fields() {
        // What the host offers a review: ask_owner shares the grant of task_update.
        let review = [
            "task_list",
            "ask_owner",
            "task_update",
            "task_send",
            "agent_spawn",
            "agent_assign",
        ];
        let mut bridge = Bridge {
            socket: BufReader::new(UnixStream::pair().unwrap().0),
            tools: review.map(String::from).to_vec(),
            lost: None,
        };
        let mut server = Server {
            backend: &mut bridge,
            state: State::Ready,
            incoming: mpsc::channel().1,
            deferred: VecDeque::new(),
            closed: false,
        };
        let list = request(&mut server, "tools/list", json!({}), &json!(1))
            .unwrap()
            .unwrap();
        let tool = |name: &str| {
            let tools = list["tools"].as_array().unwrap();
            tools.iter().find(|t| t["name"] == name).cloned()
        };
        let has = |name: &str, field: &str| {
            tool(name).unwrap()["inputSchema"]["properties"][field].is_object()
        };
        assert!(["question", "choices", "recommended"]
            .iter()
            .all(|f| has("ask_owner", f)));
        assert!(["nextSteps", "why"].iter().all(|f| has("task_update", f)));
        assert!(tool("coordinator_guide").is_none());
    }
    #[test]
    fn granted_writes_offer_neither_wait_nor_approval() {
        let (socket, peer) = UnixStream::pair().unwrap();
        let mut bridge = Bridge {
            socket: BufReader::new(socket),
            tools: bot::TOOLS.iter().map(|s| s.to_string()).collect(),
            lost: None,
        };
        let mut server = Server {
            backend: &mut bridge,
            state: State::Ready,
            incoming: mpsc::channel().1,
            deferred: VecDeque::new(),
            closed: false,
        };
        let list = request(&mut server, "tools/list", json!({}), &json!(1))
            .unwrap()
            .unwrap();
        let map = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == bot::MINDMAP)
            .unwrap();
        assert_eq!(map["inputSchema"]["required"], json!(["title", "outline"]));
        let history = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "history_read")
            .unwrap();
        let wait = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "task_wait")
            .unwrap();
        assert_eq!(
            wait["inputSchema"]["properties"]["trigger"]["enum"],
            json!(["taskChanged", "pull"])
        );
        assert_eq!(wait["inputSchema"]["additionalProperties"], false);
        assert_eq!(history["annotations"]["readOnlyHint"], true);
        assert_eq!(history["inputSchema"]["additionalProperties"], false);
        assert!(!list.to_string().contains("agent_wait"));
        assert!(list.to_string().contains("Never poll"));
        assert!(agent_wait_call(&mut server, json!({}), &json!(2)).is_err());
        let mut peer = BufReader::new(peer);
        assert!(list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "ask_owner"));
        let status = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "request_status")
            .unwrap();
        assert_eq!(status["annotations"]["readOnlyHint"], true);
        assert_eq!(status["inputSchema"]["additionalProperties"], false);
        for (name, args) in [
            (
                "request_status",
                json!({"operation":"agent_assign","requestId":"retry"}),
            ),
            ("history_read", json!({"query":"decision","before":64})),
            ("coordinator_guide", json!({"name":"tasks"})),
            ("ask_owner", json!({"context":"Export","question":"Which?"})),
            (
                "ask_owner",
                json!({"context":"Export","question":"Settings?","questions":[
                    {"id":"a","question":"Format?","choices":["PDF","CSV"],"multiple":true},
                    {"id":"b","question":"Name?","allowText":true}
                ]}),
            ),
            (
                "task_update",
                json!({"task":1,"revision":2,"status":"needs_you","note":"Export","question":"Which?"}),
            ),
        ] {
            bot::send(
                peer.get_mut(),
                &Ok::<_, String>(json!({"task":1,"revision":3})),
            )
            .unwrap();
            let call = json!({"name":name,"arguments":args});
            tools_call(&mut server, call, &json!(2)).unwrap().unwrap();
            let request: bot::Call = bot::receive(&mut peer).unwrap();
            assert_eq!(request.name, name);
            assert_eq!(request.arguments, args);
        }
        for status in ["pending_review", "starting", "claimed"] {
            let reply = json!({"status":status,"proposalId":"one"});
            bot::send(peer.get_mut(), &Ok::<_, String>(&reply)).unwrap();
            let call = json!({"name":"agent_spawn","arguments":{
                "name":"oak","provider":"claude","brief":"check","kind":"question","requestId":"q"
            }});
            let response = tools_call(&mut server, call, &json!(3)).unwrap().unwrap();
            let text = response["content"][0]["text"].as_str().unwrap();
            assert_eq!(serde_json::from_str::<Value>(text).unwrap(), reply);
            let request: bot::Call = bot::receive(&mut peer).unwrap();
            assert_eq!(request.name, "agent_spawn");
        }
        for op in [
            "approve",
            "allow",
            "takeover",
            "select_engine",
            "agent_stop",
        ] {
            assert!(bridge.call(op, json!({})).is_err());
        }
        bot::send(
            peer.get_mut(),
            &Err::<Value, _>(r#"stale_context:{"revision":4}"#),
        )
        .unwrap();
        let err = bridge
            .call("task_update", json!({"task":1,"revision":3,"title":"Next"}))
            .unwrap_err();
        assert_eq!(err.code, "stale_context");
        assert_eq!(err.message, r#"{"revision":4}"#);
        let call: bot::Call = bot::receive(&mut peer).unwrap();
        assert_eq!(call.name, "task_update");
    }
    #[test]
    fn read_only_backend_never_reconnects_or_forwards_writes() {
        let (socket, peer) = UnixStream::pair().unwrap();
        let mut bridge = Bridge {
            socket: BufReader::new(socket),
            tools: bot::READS.iter().map(|s| s.to_string()).collect(),
            lost: None,
        };
        assert!(!coordinates(&bridge.operations().unwrap()));
        assert!(bridge.call("agent_spawn", json!({})).is_err());
        let mut peer = BufReader::new(peer);
        bot::send(peer.get_mut(), &Ok::<_, String>(json!([]))).unwrap();
        assert_eq!(bridge.call("agent_list", json!({})).unwrap(), json!([]));
        let call: bot::Call = bot::receive(&mut peer).unwrap();
        assert_eq!(call.name, "agent_list");
        drop(peer);
        assert!(bridge.call("task_list", json!({})).is_err());
        assert!(bridge.call("agent_list", json!({})).is_err());
    }
}

#[cfg(test)]
mod isolation {
    use super::*;

    #[test]
    fn public_backend_cannot_list_or_call_history_even_if_offered() {
        struct Public;
        impl Backend for Public {
            fn operations(&mut self) -> Result<Vec<String>, Error> {
                Ok(vec![HISTORY.into()])
            }
            fn call(&mut self, _: &str, _: Value) -> Result<Value, Error> {
                panic!("private call")
            }
        }
        let mut server = Server {
            backend: &mut Public,
            state: State::Ready,
            incoming: mpsc::channel().1,
            deferred: VecDeque::new(),
            closed: false,
        };
        let list = request(&mut server, "tools/list", json!({}), &json!(1))
            .unwrap()
            .unwrap();
        assert_eq!(list["tools"], json!([]));
        assert!(tools_call(&mut server, json!({"name":HISTORY}), &json!(2)).is_err());
    }
}
