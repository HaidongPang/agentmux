"""Deterministic ACP stdio peer for exercising delivery and disconnect windows."""

import json
import os
import select
import subprocess
import sys
import uuid

VERSION = int(sys.argv[1])
LOG = sys.argv[2]
native = None
held = None
pending = {}
servers = []


def write(**fields):
    print(json.dumps({"jsonrpc": "2.0", **fields}), flush=True)


def record(method, params):
    if params.get("mcpServers"):
        params = dict(params, mcpServers=[
            {key: value for key, value in server.items() if key != "env"}
            for server in params["mcpServers"]
        ])
    entry = {
        "method": method,
        "params": params,
        "version": VERSION,
        "cwd": os.getcwd(),
    }
    with open(LOG, "a", encoding="utf-8") as log:
        print(json.dumps(entry), file=log)


def update(kind, **data):
    write(
        method="session/update",
        params={"sessionId": native, "update": {"sessionUpdate": kind, **data}},
    )


def finishing(reason):
    global held
    if held is None:
        return
    request, message = held
    if VERSION == 1:
        update("agent_message_chunk", content={"type": "text", "text": "done"})
        write(id=request, result={"stopReason": reason})
    else:
        update("state_update", state="idle", stopReason=reason)
    held = None


def exercise_member_tools(input):
    [server] = servers
    env = dict(os.environ, **{item["name"]: item["value"] for item in server.get("env", [])})
    with subprocess.Popen(
        [server["command"], *server["args"]], env=env, text=True,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as relay:
        counter = 0

        def request(method, params, notify=False):
            nonlocal counter
            counter += 1
            frame = {"jsonrpc":"2.0", "method":method, "params":params}
            if not notify:
                frame["id"] = counter
            relay.stdin.write(json.dumps(frame) + "\n")
            relay.stdin.flush()
            if notify:
                return None
            if not select.select([relay.stdout], [], [], 5)[0]:
                raise RuntimeError("membership relay timed out")
            raw = relay.stdout.readline()
            if not raw:
                return None
            outcome = json.loads(raw)
            if "error" in outcome:
                raise RuntimeError(outcome["error"]["message"])
            return outcome["result"]

        def call(tool, **arguments):
            result = request("tools/call", {"name":"agentmux_" + tool, "arguments":arguments})
            return result["structuredContent"]

        try:
            if request("initialize", {
                "protocolVersion":"2025-11-25", "capabilities":{},
                "clientInfo":{"name":"member-fixture","version":"1"},
            }) is None:
                return {"membershipInactive":True}
            request("notifications/initialized", {}, notify=True)
            tools = {tool["name"] for tool in request("tools/list", {})["tools"]}
            context = call("get_work_member_context")
            work = context["workId"]
            outcome = {"context":context, "tools":sorted(tools)}
            action = input["action"]
            if action == "send":
                directory = call("list_tree_nodes", workId=work)
                peer = next(peer for peer in directory["nodes"] if peer["name"] == input["recipient"])
                args = dict(workId=work,recipientId=peer["agentInstanceId"],
                            requestKey=input["key"],text=input["text"])
                outcome["peer"] = peer
                outcome["message"] = call("create_work_message", **args)
                outcome["retry"] = call("create_work_message", **args)
                outcome["changed"] = call("create_work_message", **dict(args,text="Different text"))
                outcome["foreign"] = call("create_work_message", **dict(args,workId=input["foreignWork"]))
                outcome["ownerOnly"] = call("list_projects")
            elif action == "inbox":
                outcome["inbox"] = call("list_work_messages", workId=work)
                outcome["foreignInbox"] = call("list_work_messages", workId=work, recipientId=input["other"])
                outcome["publish"] = call("update_work_result", workId=work, requestKey=input["key"],
                                          result={"text":"Unauthorized result"})
            elif action == "result":
                snapshot = call("get_work", workId=work)
                outcome["result"] = call(
                    "update_work_result", workId=work, expectedRevision=snapshot["revision"],
                    requestKey=input["key"], result={"text":input["text"]},
                )
            return outcome
        finally:
            relay.terminate()


for line in sys.stdin:
    frame = json.loads(line)
    method, params, req = frame.get("method"), frame.get("params", {}), frame.get("id")
    if method is None:
        record("callback_reply", frame)
        if req in pending:
            if req == "login" and pending[req] is not True:
                write(id=pending.pop(req), result={})
            else:
                finishing("end_turn")
        continue
    record(method, params)
    if method == "initialize":
        info = {"name": "agentmux-fixture", "version": "1"}
        result = (
            {
                "protocolVersion": 2,
                "info": info,
                "capabilities": {"session": {"mcp": {"stdio": {}}}},
                "authMethods": [
                    {"type": "agent", "methodId": "login", "name": "test login"}
                ],
            }
            if VERSION == 2
            else {
                "protocolVersion": 1,
                "agentInfo": info,
                "agentCapabilities": {"loadSession": True},
            }
        )
        write(id=req, result=result)
    elif method == "auth/login":
        pending["login"] = req
        write(
            id="login",
            method="elicitation/create",
            params={
                "mode": "url",
                "requestId": req,
                "url": "https://example.invalid/login",
                "message": "Confirm test login",
                "elicitationId": "login",
            },
        )
    elif method == "session/new":
        servers = params["mcpServers"]
        native = str(uuid.uuid4())
        write(id=req, result={"sessionId": native})
    elif method in ("session/resume", "session/load"):
        servers = params["mcpServers"]
        native = params["sessionId"]
        if params.get("replayFrom") and VERSION == 2:
            update(
                "agent_message",
                messageId="historical",
                content=[{"type": "text", "text": "retained"}],
            )
            update("replay_complete")
        if VERSION == 2:
            update("state_update", state="idle")
        write(id=req, result={})
    elif method == "session/prompt":
        native = params["sessionId"]
        text = params["prompt"][0]["text"]
        if text == "lose-reply":
            os._exit(0)
        mid = str(uuid.uuid4())
        held = (req, text)
        if VERSION == 2:
            update("user_message", messageId=mid, content=params["prompt"])
            update("state_update", state="running")
            write(id=req, result={"messageId": mid})
        if text.startswith("fixture-collaborate "):
            scenario = json.loads(text.split(" ", 1)[1])
            try:
                outcome = exercise_member_tools(scenario)
            except Exception as error:
                outcome = {"fixtureError": str(error)}
            record("member_outcome", {"scenario":scenario["scenario"],"outcome":outcome})
            finishing("end_turn")
        elif text in ("ask", "withdraw"):
            permission = {
                "sessionId": native,
                "title": "Permit read?",
                "options": [
                    {"optionId": "once", "name": "Allow once", "kind": "allow_once"}
                ],
            }
            pending["77"] = True
            write(id="77", method="session/request_permission", params=permission)
            if text == "withdraw":
                write(method="$/cancel_request", params={"requestId": "77"})
        elif text == "form":
            pending["form"] = True
            write(
                id="form",
                method="elicitation/create",
                params={
                    "mode": "form",
                    "sessionId": native,
                    "message": "Pick a label",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {"label": {"type": "string"}},
                        "required": ["label"],
                    },
                },
            )
        elif text == "child":
            child = native + "-child"
            update(
                "subagent_update",
                sessionId=child,
                title="worker",
                capabilities={"cancel": {}},
            )
            write(
                method="session/update",
                params={
                    "sessionId": child,
                    "update": {"sessionUpdate": "state_update", "state": "running"},
                },
            )
        elif text not in ("hold", "natural"):
            finishing("end_turn")
    elif method == "session/cancel":
        assert "id" not in frame
        if params["sessionId"] != native:
            write(
                method="session/update",
                params={
                    "sessionId": params["sessionId"],
                    "update": {
                        "sessionUpdate": "state_update",
                        "state": "idle",
                        "stopReason": "cancelled",
                    },
                },
            )
        else:
            finishing("end_turn" if held and held[1] == "natural" else "cancelled")
    elif method == "session/close":
        write(id=req, result={})
    else:
        write(id=req, error={"code": -32601, "message": "unknown method"})
