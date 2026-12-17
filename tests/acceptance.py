"""Run against the built executable. Only the ACP backend is a test double."""

import concurrent.futures
from contextlib import closing
import http.client
import json
import os
from pathlib import Path
import select
import socket
import ssl
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request

BIN = sys.argv.pop(1)
FIXTURES = Path(__file__).resolve().parent / "fixtures"
PEER = FIXTURES / "agent.py"
RELEASE = subprocess.check_output([BIN, "--version"], text=True).split()[1]
INIT = {
    "protocolVersion": "2025-11-25",
    "capabilities": {},
    "clientInfo": {"name": "acceptance", "version": "1"},
}
# Test repositories ignore the configuration of the machine that runs them.
GIT = {
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_SYSTEM": os.devnull,
    "GIT_AUTHOR_NAME": "AgentMux Test",
    "GIT_AUTHOR_EMAIL": "test@example.invalid",
    "GIT_COMMITTER_NAME": "AgentMux Test",
    "GIT_COMMITTER_EMAIL": "test@example.invalid",
}


# An agent that starts, reports where it runs and never answers `initialize`.
STALLED = """import json, os, sys, time
with open(sys.argv[1] + ".tmp", "w") as marker:
    json.dump([os.getpid(), os.getcwd()], marker)
os.replace(sys.argv[1] + ".tmp", sys.argv[1])
time.sleep(600)
"""


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def git(directory, *args):
    done = subprocess.run(
        ["git", "-C", str(directory), *args],
        env=dict(os.environ, **GIT),
        check=True,
        capture_output=True,
        text=True,
    )
    return done.stdout.strip()


def wait_for(fn, seconds=12):
    deadline = time.monotonic() + seconds
    last = None
    while time.monotonic() < deadline:
        last = fn()
        if last:
            return last
        time.sleep(0.035)
    raise AssertionError(f"timed out, last observation {last!r}")


def close(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
    for stream in [proc.stdin, proc.stdout, proc.stderr]:
        if stream:
            stream.close()


class Mcp:
    def __init__(self, *, url=None, token=None, options=(), env=None):
        self.url, self.token, self.session, self.number = url, token, None, 0
        self.process = (
            None
            if url
            else subprocess.Popen(
                [BIN, *options, "mcp", "--stdio"],
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1,
            )
        )
        self.request("initialize", INIT)
        self.request("notifications/initialized", {}, notify=True)

    def request(self, method, params, notify=False):
        self.number += 1
        frame = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            frame["id"] = self.number
        if self.process:
            self.process.stdin.write(json.dumps(frame) + "\n")
            self.process.stdin.flush()
            if notify:
                return
            assert select.select([self.process.stdout], [], [], 5)[0], method
            reply = json.loads(self.process.stdout.readline())
        else:
            headers = {
                "Content-Type": "application/json",
                "Accept": "application/json, text/event-stream",
                "Authorization": "Bearer " + self.token,
            }
            if method != "initialize":
                headers["MCP-Protocol-Version"] = INIT["protocolVersion"]
            if self.session:
                headers["Mcp-Session-Id"] = self.session
            req = urllib.request.Request(self.url, json.dumps(frame).encode(), headers)
            with urllib.request.urlopen(req, timeout=6) as response:
                self.session = response.headers.get("Mcp-Session-Id", self.session)
                if notify:
                    return
                if "text/event-stream" in response.headers["Content-Type"]:
                    while True:
                        line = response.readline()
                        if not line:
                            raise AssertionError("SSE ended before JSON-RPC response")
                        if line.startswith(b"data:") and line[5:].strip():
                            reply = json.loads(line[5:])
                            if reply.get("id") == self.number:
                                break
                else:
                    reply = json.load(response)
        assert "error" not in reply, reply
        return reply["result"]

    def call(self, name, **args):
        result = self.request(
            "tools/call", {"name": "agentmux_" + name, "arguments": args}
        )
        assert not result.get("isError"), result
        return result["structuredContent"]

    def close(self):
        if self.process:
            close(self.process)


class Acceptance(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="amx-")
        cls.addClassCleanup(cls.temp.cleanup)
        cls.root = Path(cls.temp.name)
        cls.data = cls.root / "a" / ".agentmux"
        cls.data.mkdir(mode=0o700, parents=True)
        cls.client = cls.root / "b"
        (cls.client / ".agentmux").mkdir(mode=0o700, parents=True)
        cls.env = dict(
            os.environ,
            HOME=str(cls.data.parent),
            AMX_TEST_MCP="endpoint-test-token",
            AMX_TEST_RELAY="relay-test-token",
        )
        cls.sock = cls.root / "a.sock"
        cls.port, cls.tlsport = port(), port()
        cls.http = f"http://127.0.0.1:{cls.port}"
        cls.https = f"https://127.0.0.1:{cls.tlsport}"
        cls.log = cls.root / "peer.jsonl"
        cls.daemon_log = cls.root / "daemon.log"
        subprocess.run(
            [
                "openssl",
                "req",
                "-config",
                str(FIXTURES / "openssl.cnf"),
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-extensions",
                "localhost_server",
                "-keyout",
                str(cls.root / "key.pem"),
                "-out",
                str(cls.root / "cert.pem"),
            ],
            check=True,
            capture_output=True,
        )
        # A Git project for Works. They run in its checkout or in one the daemon prepares.
        cls.repo = cls.root.resolve() / "repo"
        cls.managed = cls.root.resolve() / "managed"
        cls.repo.mkdir()
        cls.managed.mkdir()
        git(cls.repo, "init", "-q")
        cls.stalled = cls.root.resolve() / "stalled.json"
        cls.subscription_spec = cls.root / "subscription.json"
        cls.subscription_spec.write_text(json.dumps({
            "nodes": [{"key": "review", "agentId": "reviewer"}, {"key": "test", "agentId": "legacy"}],
            "roots": ["review", "test"],
            "adjacency": {"review": [], "test": []},
        }))
        cls.collaboration_spec = cls.root / "collaboration.json"
        cls.collaboration_spec.write_text(json.dumps({
            "nodes": [{"key":"lead","agentId":"reviewer","name":"Lead","responsibility":"Publish finding"}],
            "roots": ["lead"],
            "adjacency": {"lead":[]},
            "resultMemberKey": "lead",
        }))
        (cls.repo / "README.md").write_text("demo\n")
        (cls.repo / ".gitignore").write_text("output.log\n")
        git(cls.repo, "add", "README.md", ".gitignore")
        git(cls.repo, "commit", "-q", "-m", "initial")

        def agents(*versions):
            text = ""
            for profile, version in versions:
                text += f'''
[[projects.profiles]]
id = "p{profile}"
executable = {json.dumps(sys.executable)}
argv = {json.dumps([str(PEER), str(version), str(cls.log)])}
{('auth_method = "login"' if profile == "login" else "")}
[[projects.agents]]
id = "{profile}"
name = "agent"
profile_id = "p{profile}"
'''
            return text

        profiles = agents(("a1", 1), ("a2", 2), ("login", 2))
        (cls.data / "daemon.toml").write_text(f'''
[server]
socket_path = {json.dumps(str(cls.sock))}
listen = ["{cls.http}", "{cls.https}"]
[tls]
cert_file = {json.dumps(str(cls.root / "cert.pem"))}
key_file = {json.dumps(str(cls.root / "key.pem"))}
[mcp]
inbound_credential_ref = "env:AMX_TEST_MCP"
[[projects]]
id = "project"
name = "test"
root = {json.dumps(str(cls.root))}
{profiles}
[[projects]]
id = "work"
name = "work"
root = {json.dumps(str(cls.repo))}
[projects.workspace]
managed_root = {json.dumps(str(cls.managed))}
{agents(("reviewer", 2), ("legacy", 1))}
[[projects.profiles]]
id = "pstalled"
executable = {json.dumps(sys.executable)}
argv = {json.dumps(["-c", STALLED, str(cls.stalled)])}
[[projects.agents]]
id = "stalled"
name = "agent"
profile_id = "pstalled"

[[subscriptions]]
id = "pr-review"
project = "work"
source = "fixture"
type = "pr.changed"
tree_spec = {json.dumps(str(cls.subscription_spec))}
correlation_key = "pr-review:{{subject}}"

[[subscriptions]]
id = "ticket-review"
project = "work"
source = "fixture"
type = "ticket.updated"
tree_spec = {json.dumps(str(cls.collaboration_spec))}
correlation_key = "ticket-review:{{subject}}"
''')
        cls.start()
        cls.addClassCleanup(lambda: close(cls.daemon))
        token = cls.cli("device", "create", "--name", "b")["token"]
        cls.remote_env = dict(cls.env, HOME=str(cls.client), AMX_TEST_DEVICE=token)
        (cls.client / ".agentmux" / "client.toml").write_text(f'''
[daemon]
host = "{cls.http}"
credential_ref = "env:AMX_TEST_DEVICE"
[mcp]
inbound_credential_ref = "env:AMX_TEST_RELAY"
''')
        (cls.root / "tls.toml").write_text(
            f'[daemon]\nhost="{cls.https}"\nca_file={json.dumps(str(cls.root / "cert.pem"))}\ncredential_ref="env:AMX_TEST_DEVICE"\n'
        )

    @classmethod
    def start(cls):
        with cls.daemon_log.open("ab") as log:
            cls.daemon = subprocess.Popen([BIN, "daemon"], env=cls.env, stderr=log)

        def ready():
            if cls.daemon.poll() is not None:
                raise AssertionError(cls.daemon_log.read_text(errors="replace"))
            return cls.sock.exists() and cls.invoke("project", "list").returncode == 0

        wait_for(ready)

    @classmethod
    def invoke(cls, *args, remote=False, cwd=None):
        base = [] if remote else ["--socket", str(cls.sock)]
        env = cls.remote_env if remote else cls.env
        return subprocess.run(
            [BIN, *base, "--json", *args],
            env=env,
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=12,
        )

    @classmethod
    def cli(cls, *args, remote=False, cwd=None):
        res = cls.invoke(*args, remote=remote, cwd=cwd)
        assert res.returncode == 0, (
            res.stderr + cls.daemon_log.read_text(errors="replace")[-2400:]
        )
        return json.loads(res.stdout)

    def calls(self, **fields):
        """Requests the fixture agents recorded, selected by their recorded fields."""
        if not self.log.exists():
            return []
        entries = [json.loads(line) for line in self.log.read_text().splitlines()]
        return [e for e in entries if all(e.get(k) == v for k, v in fields.items())]

    def run_work(self, key, *args, agent="reviewer", remote=False, cwd=None):
        command = ["work", "create", "--project", "work", "--agent", agent, "--request-key", key]
        return self.cli(*command, *args, remote=remote, cwd=cwd)

    def settled(self, work):
        """Wait until the member is active and its first input, if any, was accepted."""

        def ready():
            state = self.cli("work", "get", work)
            if state["member"]["lifecycle"] == "disconnected":
                raise AssertionError(state)
            first = state["initialInput"]
            delivered = first is None or first["status"] == "accepted"
            return state["member"]["lifecycle"] == "active" and delivered and state

        return wait_for(ready)

    def decided(self, work):
        """Repeat the explicit close until the cleanup leaves its waiting states."""

        def closed():
            state = self.cli("work", "close", work)
            return state["workspace"]["cleanup"]["state"] != "pending" and state

        return wait_for(closed)

    def restart(self, graceful):
        daemon = type(self).daemon
        if not graceful:
            # A killed daemon records nothing about the agents it leaves behind.
            daemon.kill()
            daemon.wait()
        close(daemon)
        type(self).start()

    def session(self, version, key):
        op = self.cli(
            "session", "create",
            "--project",
            "project",
            "--agent",
            f"a{version}",
            "--request-key",
            key,
        )
        s = op["sessionId"]

        def active():
            state = self.cli("session", "get", s)
            if state["lifecycle"] == "disconnected":
                raise AssertionError(
                    self.cli(
                        "session", "create",
                        "--project",
                        "project",
                        "--agent",
                        f"a{version}",
                        "--request-key",
                        key,
                    )
                )
            return state["lifecycle"] == "active"

        wait_for(active)
        return s

    def send(self, s, text, key):
        return self.cli("submission", "create", s, "--text", text, "--request-key", key)

    def test_directory_versions_tls_and_revocation(self):
        self.assertEqual(self.cli("project", "list"), self.cli("project", "list", remote=True))
        self.assertEqual(
            self.cli("--config", str(self.root / "tls.toml"), "project", "list", remote=True),
            self.cli("project", "list"),
        )
        self.assertFalse((self.client / ".agentmux" / "agentmux.db").exists())
        device = self.cli("device", "create", "--name", "temporary")

        def request(path, method="GET", expected=None):
            headers = {"Authorization": "Bearer " + device["token"]}
            if expected:
                headers["AgentMux-Expected-Server-Version"] = expected
            req = urllib.request.Request(
                self.http + path, method=method, headers=headers
            )
            try:
                response = urllib.request.urlopen(req, timeout=3)
            except urllib.error.HTTPError as e:
                response = e
            with response:
                self.assertEqual(
                    response.headers.get("AgentMux-Server-Version"), RELEASE
                )
                return response.status

        self.assertEqual(request("/api/v1/server-info"), 200)
        self.assertEqual(request("/api/v1/sessions", "POST"), 428)
        self.assertEqual(request("/api/v1/sessions", "POST", "different"), 412)
        self.assertEqual(request("/unknown"), 404)
        self.cli("device", "revoke", device["deviceId"])
        self.assertEqual(request("/api/v1/server-info"), 401)

    def test_mcp_publications_and_shared_operation(self):
        s = self.session(2, "mcp")
        reference = self.send(s, "hello", "same")
        candidates = [
            dict(url=self.http + "/mcp", token=self.env["AMX_TEST_MCP"]),
            dict(options=["--socket", str(self.sock)], env=self.env),
            dict(env=self.remote_env),
        ]
        relays = []
        for options, env in [
            (["--socket", str(self.sock)], self.env),
            ([], self.remote_env),
        ]:
            address = f"127.0.0.1:{port()}"
            if options:
                local = self.root / "relay.toml"
                local.write_text('[mcp]\ninbound_credential_ref="env:AMX_TEST_RELAY"\n')
                options = ["--config", str(local), *options]
            process = subprocess.Popen(
                [BIN, *options, "mcp", "--listen", address],
                env=env,
                stderr=subprocess.PIPE,
                text=True,
            )
            relays.append(process)
            self.addCleanup(close, process)

            def ready():
                try:
                    with socket.create_connection(
                        ("127.0.0.1", int(address.split(":")[1])), 0.1
                    ):
                        return True
                except OSError:
                    return False

            wait_for(ready)
            candidates.append(
                dict(url="http://" + address + "/mcp", token=self.env["AMX_TEST_RELAY"])
            )
        tools, resources = [], []
        for candidate in candidates:
            m = Mcp(**candidate)
            try:
                tools.append(m.request("tools/list", {})["tools"])
                resources.append({
                    resource["uri"]: m.request("resources/read", {"uri": resource["uri"]})["contents"][0]["text"]
                    for resource in m.request("resources/list", {})["resources"]
                })
                again = m.call(
                    "create_session_submission",
                    sessionId=s,
                    requestKey="same",
                    content=[{"type": "text", "text": "hello"}],
                )
                self.assertEqual(again["submissionId"], reference["submissionId"])
                self.assertEqual(m.call("get_session", sessionId=s)["sessionId"], s)
            finally:
                m.close()
        self.assertTrue({"agentmux_create_work", "agentmux_get_tree", "agentmux_create_project_event"}
                        <= {tool["name"] for tool in tools[0]})
        self.assertTrue(all(t == tools[0] for t in tools))
        self.assertTrue(all(r == resources[0] for r in resources))
        session_ui, work_ui = "ui://agentmux/session.html", "ui://agentmux/work.html"
        self.assertEqual(set(resources[0]), {session_ui, work_ui})
        by_tool = {tool["name"]: tool for tool in tools[0]}
        self.assertEqual(by_tool["agentmux_get_session"]["_meta"]["ui"]["resourceUri"], session_ui)
        self.assertEqual(by_tool["agentmux_get_work"]["_meta"]["ui"]["resourceUri"], work_ui)
        self.assertIn("ui/initialize", resources[0][session_ui])
        self.assertIn("AgentMux Work", resources[0][work_ui])
        self.assertIn("agentmux_list_tree_nodes", resources[0][work_ui])
        self.assertIn("agentmux_get_work_entry", resources[0][work_ui])
        with self.assertRaises(urllib.error.HTTPError) as error:
            Mcp(url=self.http + "/mcp", token=self.remote_env["AMX_TEST_DEVICE"])
        self.assertEqual(error.exception.code, 401)

    def test_v2_callbacks_cancel_and_replay(self):
        s = self.session(2, "v2")
        self.send(s, "ask", "approve")

        def questions():
            return self.cli("interaction", "list", "--project", "project")[
                "interactions"
            ]

        q = wait_for(questions)[0]["interactionId"]
        invalid = self.invoke("interaction", "answer", q, "--option", "invalid")
        self.assertNotEqual(invalid.returncode, 0)
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            results = list(
                pool.map(
                    lambda _: (
                        self.invoke(
                            "interaction", "answer", q, "--option", "once"
                        ).returncode
                    ),
                    range(2),
                )
            )
        self.assertEqual(sum(r == 0 for r in results), 1)
        receipts = [
            e["body"] for e in self.cli("session", "list-events", s, remote=True)["events"]
            if e["kind"] == "interaction_result" and e["body"]["interactionId"] == q
        ]
        self.assertEqual(receipts, [{"interactionId": q, "state": "written", "responseWritten": True}])
        self.send(s, "withdraw", "withdraw")
        wait_for(
            lambda: any(
                e["kind"] == "interaction_withdrawn"
                for e in self.cli("session", "list-events", s)["events"]
            )
        )
        self.assertEqual(questions(), [])
        self.send(s, "form", "form")
        q = wait_for(questions)[0]["interactionId"]
        self.assertNotEqual(
            self.invoke("interaction", "answer", q, "--data", '{"label":4}').returncode,
            0,
        )
        self.cli("interaction", "answer", q, "--data", '{"label":"ok"}')
        self.send(s, "hold", "c")
        wait_for(
            lambda: (
                self.cli("session", "get", s)["foreground"].get("state") == "running"
            )
        )
        self.assertEqual(self.cli("session", "cancel", s)["status"], "sent")
        wait_for(
            lambda: (
                self.cli("session", "get", s)["foreground"].get("stopReason")
                == "cancelled"
            )
        )
        old = self.cli("session", "get", s)
        new = self.cli("session", "resume", s, "--full-history")
        self.assertGreater(new["viewGeneration"], old["viewGeneration"])
        events = self.cli("session", "list-events", s, "--after", json.dumps(old["cursor"]))
        self.assertEqual(events["events"][-1]["kind"], "view_replaced")
        self.assertEqual(self.cli("session", "close", s)["status"], "accepted")
        self.assertEqual(self.cli("session", "get", s)["lifecycle"], "closed")

    def test_v1_queue_survives_disconnect(self):
        s = self.session(1, "legacy")
        self.send(s, "hold", "first")
        self.send(s, "next", "second")

        def dispatched():
            return [
                json.loads(line)["params"]["prompt"][0]["text"]
                for line in self.log.read_text().splitlines()
                if json.loads(line)["method"] == "session/prompt"
                and json.loads(line)["version"] == 1
            ]

        wait_for(lambda: "hold" in dispatched())
        self.assertNotIn("next", dispatched())
        self.assertEqual(self.cli("session", "cancel", s)["status"], "sent")
        wait_for(
            lambda: self.cli("session", "get", s)["foreground"].get("state") == "idle"
        )
        self.send(s, "lose-reply", "lost")
        wait_for(lambda: self.cli("session", "get", s)["lifecycle"] == "disconnected")
        self.cli("session", "resume", s)
        self.send(s, "blocked", "blocked")
        self.assertNotIn("blocked", dispatched())
        database = (self.data / "agentmux.db").as_uri()
        with closing(sqlite3.connect(f"{database}?mode=ro", uri=True)) as db:
            self.assertEqual(
                [
                    x[0]
                    for x in db.execute(
                        "SELECT state FROM compat_dispatch WHERE session_id=? ORDER BY input_ordinal",
                        (s,),
                    )
                ],
                ["finished", "cancelled", "unknown", "queued"],
            )

    def test_natural_finish_and_child_controls(self):
        s = self.session(2, "children")
        self.send(s, "natural", "natural")
        wait_for(
            lambda: (
                self.cli("session", "get", s)["foreground"].get("state") == "running"
            )
        )
        self.assertEqual(self.cli("session", "cancel", s)["status"], "sent")
        wait_for(
            lambda: (
                self.cli("session", "get", s)["foreground"].get("stopReason")
                == "end_turn"
            )
        )
        self.send(s, "child", "child")
        child = wait_for(
            lambda: next(
                (
                    e["value"]["platformSessionId"]
                    for e in self.cli("session", "get", s)["entities"]
                    if e["kind"] == "child"
                ),
                None,
            )
        )
        self.assertEqual(self.cli("session", "get", child)["parentId"], s)
        self.assertNotEqual(
            self.invoke(
                "submission", "create", child, "--text", "no", "--request-key", "no"
            ).returncode,
            0,
        )
        self.assertEqual(self.cli("session", "cancel", child)["status"], "sent")
        wait_for(
            lambda: (
                self.cli("session", "get", child)["foreground"].get("stopReason")
                == "cancelled"
            )
        )
        self.assertEqual(
            self.cli("session", "get", s)["foreground"]["state"], "running"
        )

    def test_login_before_session_and_scoped_stream(self):
        op = self.cli(
            "session", "create",
            "--project",
            "project",
            "--agent",
            "login",
            "--request-key",
            "login",
        )
        pending = wait_for(
            lambda: self.cli("interaction", "list", "--project", "project")[
                "interactions"
            ]
        )
        item = next(q for q in pending if q["question"].get("mode") == "url")
        self.assertIsNone(item["sessionId"])
        self.cli(
            "interaction",
            "answer",
            item["interactionId"],
            "--option",
            "accept",
            remote=True,
        )
        s = op["sessionId"]
        wait_for(lambda: self.cli("session", "get", s)["lifecycle"] == "active")
        import urllib.parse

        prior = self.cli("session", "get", s)["cursor"]
        self.send(s, "hello", "watch")
        url = (
            self.http
            + "/api/v1/sessions/"
            + s
            + "/events?after="
            + urllib.parse.quote(json.dumps(prior))
        )
        headers = {
            "Accept": "text/event-stream",
            "Authorization": "Bearer " + self.remote_env["AMX_TEST_DEVICE"],
        }
        with urllib.request.urlopen(
            urllib.request.Request(url, headers=headers), timeout=4
        ) as response:
            self.assertEqual(response.headers["AgentMux-Server-Version"], RELEASE)
            while True:
                line = response.readline()
                self.assertTrue(line)
                if line.startswith(b"id:"):
                    cursor = json.loads(line[3:])
                    break
        rows = self.cli("session", "list-events", s, "--after", json.dumps(prior))["events"]
        self.assertEqual(rows[0]["seq"], cursor["seq"])
        other = self.session(2, "other")
        self.assertNotEqual(
            self.invoke(
                "session", "list-events", other, "--after", json.dumps(cursor)
            ).returncode,
            0,
        )

    def test_config_errors_leave_client_state_untouched(self):
        cfg = self.root / "bad-client.toml"
        cfg.write_text("[daemon]\nunknown=1\n")
        self.assertNotEqual(
            self.invoke("--config", str(cfg), "project", "list", remote=True).returncode, 0
        )
        explicit = self.invoke(
            "--config", str(self.root / "missing.toml"), "project", "list", remote=True
        )
        self.assertNotEqual(explicit.returncode, 0)
        self.assertIn("missing.toml", explicit.stderr)
        self.assertFalse((self.client / ".agentmux" / "agentmux.db").exists())
        self.assertNotEqual(self.invoke("--host", self.http, "project", "list").returncode, 0)
        self.assertEqual(
            self.cli("project", "list", remote=True)["projects"][0]["projectId"], "project"
        )

    def test_oauth_resource_and_owner_binding(self):
        sys.dont_write_bytecode = True
        from fixtures.issuer import Issuer

        issuer = Issuer(self.root)
        self.addCleanup(issuer.close)
        local = self.root / "oauth"
        data = local / ".agentmux"
        data.mkdir(parents=True, mode=0o700)
        base = f"http://127.0.0.1:{port()}"
        (data / "daemon.toml").write_text(
            f'[server]\nlisten=["{base}"]\n[mcp.oauth]\nissuer="{issuer.url}"\nowner_subject="owner"\naudience="{base}/mcp"\n'
        )
        env = dict(
            self.env,
            HOME=str(local),
            RUST_LOG="agentmux=warn",
            SSL_CERT_FILE=str(issuer.ca),
            NO_PROXY="127.0.0.1,localhost",
            no_proxy="127.0.0.1,localhost",
        )
        process = subprocess.Popen([BIN, "daemon"], env=env, stderr=subprocess.PIPE)
        self.addCleanup(close, process)
        wait_for(lambda: (data / "agentmux.sock").exists())
        with urllib.request.urlopen(
            base + "/.well-known/oauth-protected-resource/mcp"
        ) as response:
            self.assertEqual(json.load(response)["authorization_servers"], [issuer.url])
        target = base + "/mcp"
        auth = issuer.token(target)
        try:
            client = Mcp(url=target, token=auth)
        except urllib.error.HTTPError as e:
            process.terminate()
            _, diagnostic = process.communicate(timeout=3)
            self.fail(
                f"authenticated MCP returned {e.code} {e.read()!r}, daemon: {diagnostic.decode()}"
            )
        self.assertIn("agentmux_get_tree", {tool["name"] for tool in client.request("tools/list", {})["tools"]})
        for token in (
            issuer.token("other"),
            issuer.token(target, sub="another-owner"),
            issuer.token(target, iss=issuer.url + "/"),
            issuer.token(target, exp=1),
        ):
            with self.assertRaises(urllib.error.HTTPError) as error:
                Mcp(url=target, token=token)
            self.assertEqual(error.exception.code, 401)
            self.assertIn(
                "resource_metadata", error.exception.headers["WWW-Authenticate"]
            )

    def test_terminal_watch_refreshes_the_actual_snapshot(self):
        from queue import Queue
        from threading import Thread

        s = self.session(2, "watch-terminal")
        human = subprocess.check_output(
            [BIN, "--socket", str(self.sock), "session", "get", s],
            env=self.env,
            text=True,
        )
        self.assertIn(s, human)
        self.assertIn("Foreground", human)
        watch = subprocess.Popen(
            [BIN, "--socket", str(self.sock), "--json", "session", "watch", s],
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(close, watch)
        received = Queue()

        def relay():
            for line in watch.stdout:
                received.put(json.loads(line))

        reader = Thread(target=relay, daemon=True)
        reader.start()
        initial = received.get(timeout=6)
        self.assertEqual(initial["sessionId"], s)
        rebuilt = self.cli("session", "resume", s, "--full-history")
        deadline = time.monotonic() + 6
        while True:
            item = received.get(timeout=max(0.01, deadline - time.monotonic()))
            if "entities" in item:
                break
        self.assertEqual(rebuilt["viewGeneration"], item["viewGeneration"])
        self.assertEqual(rebuilt["entities"], item["entities"])

        # Leave the listener unavailable for more than one reconnect interval.
        type(self).daemon.kill()
        type(self).daemon.wait()
        close(type(self).daemon)
        time.sleep(1.2)
        self.assertIsNone(watch.poll())
        type(self).start()
        self.cli("session", "resume", s)
        sent = self.send(s, "after-watch-reconnected", "watch-reconnected")
        deadline = time.monotonic() + 6
        while True:
            entry = received.get(timeout=max(0.01, deadline - time.monotonic()))
            if entry.get("body", {}).get("operationId") == sent["submissionId"]:
                self.assertGreater(entry["seq"], item["cursor"]["seq"])
                break

        import signal

        watch.send_signal(signal.SIGINT)
        self.assertEqual(watch.wait(3), 0)
        self.assertEqual(self.cli("session", "get", s)["lifecycle"], "active")

    def test_v1_crash_and_independent_worker(self):
        s = self.session(1, "crash-v1")
        first = self.send(s, "hold", "inflight")["submissionId"]
        wait_for(
            lambda: (
                self.cli("submission", "get", first).get("execution", {}).get("state")
                == "dispatching"
            )
        )
        queued = self.send(s, "after-crash", "after")["submissionId"]
        other = self.session(1, "parallel-v1")
        independent = self.send(other, "independent", "independent")["submissionId"]
        wait_for(
            lambda: (
                self.cli("submission", "get", independent)["execution"]["state"]
                == "finished"
            )
        )
        type(self).daemon.kill()
        type(self).daemon.wait()
        close(type(self).daemon)
        type(self).start()
        self.cli("session", "resume", s)
        self.assertEqual(
            self.cli("submission", "get", first)["execution"]["state"], "unknown"
        )
        self.assertEqual(
            self.cli("submission", "get", queued)["execution"]["state"], "queued"
        )
        self.assertFalse(
            any(
                json.loads(x)["params"].get("prompt")
                == [{"type": "text", "text": "after-crash"}]
                for x in self.log.read_text().splitlines()
            )
        )

    def test_client_checks_headers_before_decoding_error_or_success(self):
        import http.server
        import threading

        class WrongServer(http.server.BaseHTTPRequestHandler):
            versions = []
            status = 503

            def do_GET(self):
                self.send_response(self.status)
                for v in self.versions:
                    self.send_header("AgentMux-Server-Version", v)
                self.end_headers()
                self.wfile.write(b"cannot parse as JSON")

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), WrongServer)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            cfg = self.root / "wrong-version.toml"
            cfg.write_text(
                '[daemon]\nhost="http://127.0.0.1:%s"\ncredential_ref="env:AMX_TEST_DEVICE"\n'
                % server.server_port
            )
            for status in (200, 503):
                WrongServer.status = status
                for versions in ([], ["bad"], [RELEASE, RELEASE]):
                    WrongServer.versions = versions
                    result = self.invoke("--config", str(cfg), "project", "list", remote=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("server versions", result.stderr)
                    self.assertIn(str(status), result.stderr)
        finally:
            server.shutdown()
            server.server_close()
            thread.join()

    def test_restart_preserves_unknown_and_identity(self):
        s = self.session(2, "restart")
        submission = self.send(s, "lose-reply", "one")
        wait_for(
            lambda: (
                self.cli("submission", "get", submission["submissionId"])["status"]
                == "unknown"
            )
        )
        old = self.cli("session", "get", s)["cursor"]
        close(type(self).daemon)
        type(self).start()
        self.cli("session", "resume", s)
        self.assertEqual(self.send(s, "lose-reply", "one")["status"], "unknown")
        self.assertEqual(
            self.cli("session", "get", s)["cursor"]["epoch"], old["epoch"]
        )

    def test_work_runs_in_the_callers_checkout(self):
        checkout = self.repo / "checkout"
        checkout.mkdir()
        (checkout / "notes.txt").write_text("uncommitted")
        text = ("--cwd", ".", "--text", "Review my changes")
        # The local socket shares this filesystem, so `.` is the directory the command runs in.
        created = self.run_work("review", *text, cwd=checkout)
        self.assertEqual(created["state"], "active")
        self.assertEqual(created["workspace"]["mode"], "existing")
        self.assertEqual(created["workspace"]["state"], "ready")
        self.assertEqual(created["workspace"]["path"], str(checkout))
        self.assertEqual(created["createdBy"]["actor"], "local_owner")
        work = self.settled(created["workId"])
        s = work["member"]["sessionId"]
        self.assertNotEqual(s, work["workId"])
        # The agent process and its ACP session use that directory and get the text once.
        calls = self.calls(cwd=str(checkout))
        self.assertEqual(
            [c["method"] for c in calls],
            ["initialize", "session/new", "session/prompt"],
        )
        self.assertEqual(calls[1]["params"]["cwd"], str(checkout))
        self.assertEqual(
            calls[2]["params"]["prompt"],
            [{"type": "text", "text": "Review my changes"}],
        )
        self.assertEqual(calls[2]["params"]["idempotencyKey"], "review")
        # The member is an ordinary session, and the first input an ordinary submission.
        self.assertEqual(self.cli("session", "get", s)["lifecycle"], "active")
        receipt = self.cli("submission", "get", work["initialInput"]["submissionId"])
        self.assertEqual((receipt["sessionId"], receipt["status"]), (s, "accepted"))
        self.assertIsNotNone(work["initialInput"]["messageId"])
        human = subprocess.check_output(
            [BIN, "--socket", str(self.sock), "work", "get", work["workId"]],
            env=self.env,
            text=True,
        )
        for shown in (work["workId"], str(checkout), s, "accepted"):
            self.assertIn(shown, human)

        # An identical retry observes the same Work. Other arguments under the key conflict.
        self.assertEqual(self.run_work("review", *text, cwd=checkout), work)
        changed = self.invoke(
            "work", "create",
            "--project",
            "work",
            "--agent",
            "reviewer",
            "--request-key",
            "review",
            "--cwd",
            ".",
            "--text",
            "Something else",
            cwd=checkout,
        )
        self.assertNotEqual(changed.returncode, 0)
        self.assertEqual(len(self.calls(cwd=str(checkout))), 3)

        # A v1 agent has no prompt idempotency. The input joins its ordered queue once.
        legacy = self.run_work(
            "legacy", "--cwd", str(checkout), "--text", "hello v1", agent="legacy"
        )

        def finished():
            first = self.cli("work", "get", legacy["workId"])["initialInput"]
            return (first.get("execution") or {}).get("state") == "finished"

        wait_for(finished)
        prompts = self.calls(cwd=str(checkout), method="session/prompt", version=1)
        self.assertEqual(
            [p["params"]["prompt"][0]["text"] for p in prompts], ["hello v1"]
        )

        # Closing ends intake and leaves the caller's directory, files and session alone.
        closed = self.cli("work", "close", work["workId"])
        self.assertEqual(closed["state"], "closed")
        self.assertEqual(closed["workspace"]["cleanup"]["state"], "retained")
        self.assertEqual(closed["workspace"]["cleanup"]["reason"], "user_owned")
        self.assertEqual(closed["initialInput"]["status"], "accepted")
        self.assertEqual(self.cli("work", "close", work["workId"]), closed)
        self.assertEqual((checkout / "notes.txt").read_text(), "uncommitted")
        self.assertEqual(self.cli("session", "get", s)["lifecycle"], "active")

    def test_work_paths_are_checked_on_the_daemon_host(self):
        inside = self.repo / "remote"
        inside.mkdir()
        outside = self.root.resolve() / "outside"
        outside.mkdir()
        (self.repo / "escape").symlink_to(outside)
        (self.repo / "file.txt").write_text("not a directory")

        def refused(directory, message, key, remote=True, cwd=None):
            result = self.invoke(
                "work", "create",
                "--project",
                "work",
                "--agent",
                "reviewer",
                "--request-key",
                key,
                "--cwd",
                str(directory),
                "--text",
                "never delivered",
                remote=remote,
                cwd=cwd,
            )
            self.assertNotEqual(result.returncode, 0, directory)
            self.assertIn(message, result.stderr)

        # A remote daemon cannot see the caller's directory, so only its own absolute paths count.
        refused(".", "absolute path on the daemon host", "refused-0", cwd=inside)
        refused(outside, "outside the project root", "refused-1")
        refused(self.repo / "escape", "outside the project root", "refused-2")
        refused(inside / ".." / ".." / "outside", "outside the project root", "refused-3")
        refused(self.repo / "missing", "not an existing directory", "refused-4")
        refused(self.repo / "file.txt", "not an existing directory", "refused-5")
        # The local socket resolves `.` first and then applies the same boundary.
        refused(".", "outside the project root", "refused-6", remote=False, cwd=outside)
        # A managed root is never bound as an existing directory, whichever project contains it.
        borrowed = self.invoke(
            "work", "create",
            "--project",
            "project",
            "--agent",
            "a2",
            "--request-key",
            "refused-7",
            "--cwd",
            str(self.managed),
        )
        self.assertNotEqual(borrowed.returncode, 0)
        self.assertIn("belongs to a managed workspace root", borrowed.stderr)
        # Nothing was recorded and no agent started for a refused request.
        database = (self.data / "agentmux.db").as_uri()
        with closing(sqlite3.connect(f"{database}?mode=ro", uri=True)) as db:
            self.assertEqual(
                db.execute(
                    "SELECT count(*) FROM works WHERE request_key LIKE 'refused-%'"
                ).fetchone()[0],
                0,
            )
        self.assertEqual(self.calls(cwd=str(outside)), [])

        created = self.run_work(
            "remote-review", "--cwd", str(inside), "--text", "remote", remote=True
        )
        self.assertEqual(created["workspace"]["path"], str(inside))
        self.assertEqual(created["createdBy"]["actor"], "device")
        self.assertIsNotNone(created["createdBy"]["credentialId"])
        work = self.settled(created["workId"])
        calls = self.calls(cwd=str(inside))
        self.assertEqual(
            [c["method"] for c in calls],
            ["initialize", "session/new", "session/prompt"],
        )
        self.assertEqual(calls[1]["params"]["cwd"], str(inside))
        # Every transport reads the same Work.
        for options in ([], ["--config", str(self.root / "tls.toml")]):
            shown = self.cli(*options, "work", "get", work["workId"], remote=True)
            self.assertEqual(shown, work)
        # A link that resolves into the project is recorded as its real directory.
        (self.root.resolve() / "shortcut").symlink_to(inside)
        linked = self.run_work(
            "linked", "--cwd", str(self.root.resolve() / "shortcut"), remote=True
        )
        self.assertEqual(linked["workspace"]["path"], str(inside))
        self.assertIsNone(linked["initialInput"])
        # Without a selection the Work uses the project root, as a direct session does.
        rooted = self.run_work("rooted", remote=True)
        self.assertEqual(rooted["workspace"]["path"], str(self.repo))
        # A project without a managed root offers no managed workspace.
        unmanaged = self.invoke(
            "work", "create", "--project", "project", "--agent", "a2", "--managed"
        )
        self.assertNotEqual(unmanaged.returncode, 0)
        self.assertIn("does not configure managed workspaces", unmanaged.stderr)
        self.assertEqual(
            self.cli("project", "list", "--project", "work")["projects"][0]["workspace"],
            {"defaultMode": "existing", "modes": ["existing", "managed"]},
        )

    def test_work_rest_routes_and_mcp_tools(self):
        directory = self.repo / "rest"
        directory.mkdir()
        device = self.remote_env["AMX_TEST_DEVICE"]

        def rest(method, path, body=None, expected=RELEASE, bearer=device):
            headers = {"Content-Type": "application/json"}
            if bearer:
                headers["Authorization"] = "Bearer " + bearer
            if expected:
                headers["AgentMux-Expected-Server-Version"] = expected
            data = None if body is None else json.dumps(body).encode()
            req = urllib.request.Request(
                self.http + path, data=data, method=method, headers=headers
            )
            try:
                response = urllib.request.urlopen(req, timeout=6)
            except urllib.error.HTTPError as e:
                response = e
            with response:
                self.assertEqual(
                    response.headers.get("AgentMux-Server-Version"), RELEASE
                )
                text = response.read()
                return response.status, json.loads(text) if text else None

        request = {
            "projectId": "work",
            "agentId": "reviewer",
            "requestKey": "rest",
            "workspace": {"mode": "existing", "path": str(directory)},
            "content": [{"type": "text", "text": "Review over REST"}],
        }
        # A Work write passes the same credential and version checks as every management write.
        self.assertEqual(rest("POST", "/api/works", request, bearer=None)[0], 401)
        self.assertEqual(rest("POST", "/api/works", request, expected=None)[0], 428)
        self.assertEqual(rest("POST", "/api/works", request, expected="other")[0], 412)
        self.assertEqual(self.calls(cwd=str(directory)), [])
        status, created = rest("POST", "/api/works", request)
        self.assertEqual(status, 200)
        self.assertEqual(created["workspace"]["path"], str(directory))
        work = created["workId"]
        ready = self.settled(work)
        self.assertEqual(rest("GET", "/api/works/" + work), (200, ready))
        self.assertEqual(rest("POST", "/api/works", request), (200, ready))
        different = dict(request, content=[{"type": "text", "text": "Something else"}])
        self.assertEqual(rest("POST", "/api/works", different)[0], 409)
        # REST callers name daemon paths. Relative and escaping ones are refused.
        for path, status in (("rest", 400), (".", 400), (str(self.root.resolve()), 403)):
            selection = {"mode": "existing", "path": path}
            body = dict(request, requestKey="rest-refused", workspace=selection)
            self.assertEqual(rest("POST", "/api/works", body)[0], status, path)
        # Work routes exist under `/api` only and need a credential like the session routes.
        self.assertEqual(rest("GET", "/api/v1/works/" + work)[0], 404)
        self.assertEqual(rest("GET", "/api/works/" + work, bearer=None)[0], 401)
        self.assertEqual(rest("GET", "/api/works/missing")[0], 404)

        # The MCP tools run the same operations on the daemon endpoint and on client relays.
        clients = [
            Mcp(url=self.http + "/mcp", token=self.env["AMX_TEST_MCP"]),
            Mcp(options=["--socket", str(self.sock)], env=self.env),
            Mcp(env=self.remote_env),
        ]
        for m in clients:
            self.addCleanup(m.close)
        for m in clients:
            names = {t["name"] for t in m.request("tools/list", {})["tools"]}
            self.assertLessEqual(
                {"agentmux_create_work", "agentmux_get_work", "agentmux_close_work"},
                names,
            )
            self.assertEqual(m.call("get_work", workId=work), ready)
            self.assertEqual(m.call("create_work", **request), ready)
        prompts = self.calls(cwd=str(directory), method="session/prompt")
        self.assertEqual(len(prompts), 1)
        self.assertEqual(prompts[0]["params"]["prompt"], request["content"])

        # A managed Work started over MCP is closed over MCP once its member ended.
        owned = clients[0].call(
            "create_work",
            projectId="work",
            agentId="reviewer",
            requestKey="mcp-managed",
            workspace={"mode": "managed"},
        )
        checkout = self.managed / owned["workId"]
        self.assertEqual(owned["workspace"]["path"], str(checkout))
        owned = self.settled(owned["workId"])
        self.assertEqual(
            self.calls(cwd=str(checkout), method="session/new")[0]["params"]["cwd"],
            str(checkout),
        )
        self.cli("session", "close", owned["member"]["sessionId"])

        def reclaimed():
            state = clients[2].call("close_work", workId=owned["workId"])
            return state["workspace"]["cleanup"]["state"] == "removed" and state

        self.assertEqual(wait_for(reclaimed)["state"], "closed")
        self.assertFalse(checkout.exists())

        status, closed = rest("POST", f"/api/works/{work}/close")
        self.assertEqual((status, closed["state"]), (200, "closed"))
        self.assertEqual(closed["workspace"]["cleanup"]["state"], "retained")
        # The closing device is recorded, and a later close reports the original closure.
        self.assertEqual(closed["closedBy"]["actor"], "device")
        again = clients[0].call("close_work", workId=work)
        self.assertEqual(
            (again["closedAt"], again["closedBy"]),
            (closed["closedAt"], closed["closedBy"]),
        )
        self.assertTrue(directory.is_dir())

    def test_work_binding_survives_restart(self):
        directory = self.repo / "restart"
        directory.mkdir()
        (directory / "notes.txt").write_text("uncommitted")
        existing = ("--cwd", str(directory), "--text", "before restart")
        kept = self.settled(self.run_work("kept", *existing)["workId"])
        owned = self.settled(self.run_work("owned", "--managed")["workId"])
        checkout = Path(owned["workspace"]["path"])

        # A graceful stop waits for every agent process.
        self.restart(graceful=True)
        for before in (kept, owned):
            after = self.cli("work", "get", before["workId"])
            self.assertEqual(after["workspace"], before["workspace"])
            self.assertEqual(after["initialInput"], before["initialInput"])
            self.assertEqual(
                after["member"]["sessionId"], before["member"]["sessionId"]
            )
            self.assertEqual(after["member"]["lifecycle"], "disconnected")
        # The retry after a restart still finds the Work and resubmits nothing.
        self.assertEqual(self.run_work("kept", *existing)["workId"], kept["workId"])
        self.assertEqual(len(self.calls(cwd=str(directory), method="session/new")), 1)
        self.assertEqual(
            len(self.calls(cwd=str(directory), method="session/prompt")), 1
        )
        # Resuming a member uses the stored binding again.
        for work in (kept, owned):
            path = work["workspace"]["path"]
            resumed = self.cli("session", "resume", work["member"]["sessionId"])
            self.assertEqual(resumed["lifecycle"], "active")
            resumes = self.calls(cwd=path, method="session/resume")
            self.assertEqual([r["params"]["cwd"] for r in resumes], [path])

        # This daemon is lost without recording that its agents exited.
        self.restart(graceful=False)
        closed = self.cli("work", "close", kept["workId"])
        self.assertEqual(closed["workspace"]["cleanup"]["state"], "retained")
        self.assertEqual((directory / "notes.txt").read_text(), "uncommitted")
        # No exit was observed for the managed member, so its checkout is not touched.
        unverified = self.cli("work", "close", owned["workId"])
        self.assertEqual(unverified["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(unverified["workspace"]["cleanup"]["reason"], "unverified")
        self.assertTrue((checkout / "README.md").exists())
        # The member can still be resumed there. Seeing that new process exit proves
        # nothing about the one the killed daemon left behind, so the checkout stays.
        self.cli("session", "resume", owned["member"]["sessionId"])
        active = self.cli("work", "close", owned["workId"])
        self.assertEqual(active["workspace"]["cleanup"]["reason"], "active")
        self.cli("session", "close", owned["member"]["sessionId"])
        held = self.decided(owned["workId"])
        self.assertEqual(held["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(held["workspace"]["cleanup"]["reason"], "unverified")
        # A graceful restart does not change that either.
        self.restart(graceful=True)
        held = self.cli("work", "close", owned["workId"])
        self.assertEqual(held["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(held["workspace"]["cleanup"]["reason"], "unverified")
        self.assertEqual(held["workspace"]["path"], str(checkout))
        self.assertTrue((checkout / "README.md").exists())

    def test_work_ignored_files_keep_a_managed_checkout(self):
        work = self.settled(self.run_work("ignored", "--managed")["workId"])
        checkout = Path(work["workspace"]["path"])
        # Git ignores this file, reports the tree as clean and would delete the file with it.
        artifact = checkout / "output.log"
        artifact.write_text("the only copy of an agent artifact")
        self.assertEqual(git(checkout, "status", "--porcelain"), "")
        self.cli("work", "close", work["workId"])
        self.cli("session", "close", work["member"]["sessionId"])

        # The daemon's periodic pass decides once the backend has exited.
        def decided():
            state = self.cli("work", "get", work["workId"])
            return state["workspace"]["cleanup"]["state"] != "pending" and state

        kept = wait_for(decided, 30)
        self.assertEqual(kept["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(kept["workspace"]["cleanup"]["reason"], "dirty")
        self.assertEqual(
            kept["workspace"]["cleanup"]["evidence"]["changes"], ["!! output.log"]
        )
        self.assertEqual(kept["workspace"]["path"], str(checkout))
        again = self.cli("work", "close", work["workId"])
        self.assertEqual(again["workspace"]["cleanup"]["reason"], "dirty")
        self.assertEqual(artifact.read_text(), "the only copy of an agent artifact")
        # Once the user has taken the artifact away, the clean checkout is removed without force.
        artifact.unlink()
        removed = self.cli("work", "close", work["workId"])
        self.assertEqual(removed["workspace"]["cleanup"]["state"], "removed")
        self.assertFalse(checkout.exists())

    def test_work_launch_is_recorded_before_the_agent_answers(self):
        import signal

        work = self.run_work("stalled", "--managed", agent="stalled")
        checkout = Path(work["workspace"]["path"])

        def started():
            return self.stalled.exists() and json.loads(self.stalled.read_text())

        process, directory = wait_for(started)

        def reap():
            try:
                os.kill(process, signal.SIGKILL)
            except ProcessLookupError:
                pass

        self.addCleanup(reap)
        # The agent runs in the checkout and has not answered `initialize`.
        self.assertEqual(Path(directory), checkout)
        opening = self.cli("work", "get", work["workId"])
        self.assertEqual(opening["member"]["lifecycle"], "opening")
        closing = self.cli("work", "close", work["workId"])
        self.assertEqual(closing["workspace"]["cleanup"]["state"], "pending")

        # The daemon is killed while the agent is still starting. The agent outlives it.
        self.restart(graceful=False)
        os.kill(process, 0)

        def decided():
            state = self.cli("work", "get", work["workId"])
            return state["workspace"]["cleanup"]["state"] != "pending" and state

        held = wait_for(decided, 30)
        self.assertEqual(held["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(held["workspace"]["cleanup"]["reason"], "unverified")
        self.assertEqual(held["workspace"]["path"], str(checkout))
        # Neither the periodic pass nor an explicit close removes the checkout.
        again = self.cli("work", "close", work["workId"])
        self.assertEqual(again["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(again["workspace"]["cleanup"]["reason"], "unverified")
        os.kill(process, 0)
        self.assertEqual((checkout / "README.md").read_text(), "demo\n")

    def test_work_managed_checkouts_are_reclaimed_only_when_safe(self):
        base = git(self.repo, "rev-parse", "HEAD")
        (self.repo / "local.txt").write_text("uncommitted in the project")
        works = [
            self.run_work(key, "--managed", "--text", "go")
            for key in ("managed-1", "managed-2")
        ]
        paths = [Path(work["workspace"]["path"]) for work in works]
        self.assertNotEqual(paths[0], paths[1])
        for work, path in zip(works, paths):
            self.assertEqual(work["workspace"]["mode"], "managed")
            self.assertEqual(work["workspace"]["state"], "ready")
            self.assertEqual(path, self.managed / work["workId"])
            self.assertEqual(work["workspace"]["managed"]["provider"], "git-worktree")
            self.assertEqual(work["workspace"]["managed"]["baseCommit"], base)
            # The checkout holds the committed tree, independent of the project's working files.
            self.assertEqual((path / "README.md").read_text(), "demo\n")
            self.assertFalse((path / "local.txt").exists())
        first, second = [self.settled(work["workId"]) for work in works]
        self.assertNotEqual(
            first["member"]["sessionId"], second["member"]["sessionId"]
        )
        for path in paths:
            calls = self.calls(cwd=str(path))
            self.assertEqual(
                [c["method"] for c in calls],
                ["initialize", "session/new", "session/prompt"],
            )
            self.assertEqual(calls[1]["params"]["cwd"], str(path))
        # A retry reuses the binding. No other directory appears.
        prepared = set(self.managed.iterdir())
        retried = self.run_work("managed-1", "--managed", "--text", "go")
        self.assertEqual(retried["workId"], first["workId"])
        self.assertEqual(set(self.managed.iterdir()), prepared)

        # While the member's backend runs, the checkout is in use and stays.
        closing = self.cli("work", "close", first["workId"])
        self.assertEqual(closing["state"], "closed")
        self.assertEqual(closing["workspace"]["cleanup"]["state"], "pending")
        self.assertEqual(closing["workspace"]["cleanup"]["reason"], "active")
        self.assertEqual(closing["member"]["lifecycle"], "active")
        self.assertTrue((paths[0] / "README.md").exists())
        # After the backend exits, the daemon's periodic pass removes the clean checkout through Git.
        self.cli("session", "close", first["member"]["sessionId"])

        def reclaimed():
            state = self.cli("work", "get", first["workId"])
            return state["workspace"]["cleanup"]["state"] == "removed" and state

        removed = wait_for(reclaimed, 30)
        self.assertEqual(removed["workspace"]["state"], "removed")
        self.assertIsNone(removed["workspace"]["path"])
        self.assertEqual(
            removed["workspace"]["cleanup"]["evidence"]["branchDisposition"], "deleted"
        )
        self.assertFalse(paths[0].exists())
        listed = git(self.repo, "worktree", "list", "--porcelain")
        self.assertNotIn(str(paths[0]), listed)
        self.assertIn(str(paths[1]), listed)
        self.assertNotIn(first["workId"], git(self.repo, "branch", "--list"))
        # The other Work, the project and its uncommitted file are untouched.
        self.assertTrue((paths[1] / "README.md").exists())
        self.assertTrue((self.repo / "local.txt").exists())
        self.assertEqual(self.cli("work", "get", second["workId"])["state"], "active")

        # An untracked file keeps the checkout, with the reason and the file reported.
        (paths[1] / "scratch.txt").write_text("work in progress")
        self.cli("session", "close", second["member"]["sessionId"])
        kept = self.decided(second["workId"])
        self.assertEqual(kept["workspace"]["cleanup"]["state"], "blocked")
        self.assertEqual(kept["workspace"]["cleanup"]["reason"], "dirty")
        self.assertEqual(
            kept["workspace"]["cleanup"]["evidence"]["changes"], ["?? scratch.txt"]
        )
        self.assertEqual(kept["workspace"]["state"], "ready")
        self.assertEqual((paths[1] / "scratch.txt").read_text(), "work in progress")
        # Committing the work makes the checkout clean. The branch that carries it survives.
        git(paths[1], "add", "-A")
        git(paths[1], "commit", "-q", "-m", "agent work")
        tip = git(paths[1], "rev-parse", "HEAD")
        removed = self.cli("work", "close", second["workId"])
        self.assertEqual(removed["workspace"]["cleanup"]["state"], "removed")
        self.assertEqual(
            removed["workspace"]["cleanup"]["evidence"]["branchDisposition"], "kept"
        )
        self.assertFalse(paths[1].exists())
        branch = "refs/heads/agentmux/work-" + second["workId"]
        self.assertEqual(git(self.repo, "rev-parse", branch), tip)


    def test_agent_tree_reparenting_and_addressed_input(self):
        file = self.root / "matrix.json"
        spec = {
            "nodes": [
                {"key": "lead", "agentId": "reviewer", "name": "Review lead"},
                {"key": "child", "agentId": "legacy", "responsibility": "Check tests"},
                {"key": "api", "agentId": "reviewer", "name": "API review"},
            ],
            "roots": ["lead", "api"],
            "matrix": [[0, 1, 0], [1, 0, 0], [0, 0, 0]],
        }
        file.write_text(json.dumps(spec))
        work = self.cli("work", "create", "--project", "work", "--spec", str(file), "--text", "tree initial")
        work_id = work["workId"]
        ids = work["keyMap"]
        initial = self.entry_accepted(work_id, work["initialEntryId"], 2)
        self.assertEqual({d["agentInstanceId"] for d in initial["deliveries"]}, {ids["lead"], ids["api"]})
        tree = self.cli("tree", "get", work_id, remote=True)
        revision = str(tree["treeRevision"])
        address = f"{self.http}/api/works/{work_id}/tree"
        auth = {"Authorization": "Bearer " + self.remote_env["AMX_TEST_DEVICE"]}
        with urllib.request.urlopen(urllib.request.Request(address, headers=auth), timeout=5) as response:
            tag = response.headers["ETag"]
        with self.assertRaises(urllib.error.HTTPError) as unchanged:
            urllib.request.urlopen(
                urllib.request.Request(address, headers={**auth, "If-None-Match": tag}),
                timeout=5,
            )
        self.assertEqual(unchanged.exception.code, 304)
        original = next(n for n in tree["nodes"] if n["agentInstanceId"] == ids["child"])
        self.assertEqual(original["parentId"], ids["lead"])
        self.assertEqual(original["responsibility"], "Check tests")
        moved = self.cli(
            "tree", "node", "update", work_id, ids["child"], "--parent", ids["api"],
            "--if-revision", revision, "--request-key", "move-child",
        )
        self.assertEqual(moved["node"]["parentId"], ids["api"])
        self.assertEqual(moved["node"]["sessionId"], original["sessionId"])
        again = self.cli(
            "tree", "node", "update", work_id, ids["child"], "--parent", ids["api"],
            "--if-revision", revision, "--request-key", "move-child",
        )
        self.assertEqual(again, moved)
        stale = self.invoke(
            "tree", "node", "update", work_id, ids["child"], "--root", "--if-revision", revision
        )
        self.assertNotEqual(stale.returncode, 0)
        self.assertIn("revision changed", stale.stderr)
        cycle = self.invoke("tree", "node", "update", work_id, ids["api"], "--parent", ids["child"])
        self.assertNotEqual(cycle.returncode, 0)
        self.assertIn("descendant", cycle.stderr)

        entry = self.cli("entry", "create", work_id, "--to", ids["child"], "--text", "child only")
        delivered = self.entry_accepted(work_id, entry["entryId"], 1)
        self.assertEqual(delivered["deliveries"][0]["sessionId"], original["sessionId"])

        host = Mcp(url=self.http + "/mcp", token=self.env["AMX_TEST_MCP"])
        try:
            branch = host.call("get_subtree", workId=work_id, agentInstanceId=ids["api"])
            self.assertEqual({n["agentInstanceId"] for n in branch["nodes"]}, {ids["api"], ids["child"]})
        finally:
            host.close()
        leaf = self.invoke("tree", "node", "delete", work_id, ids["api"])
        self.assertNotEqual(leaf.returncode, 0)
        self.cli("tree", "subtree", "delete", work_id, ids["api"])
        retired = self.invoke("entry", "create", work_id, "--to", ids["child"], "--text", "late")
        self.assertNotEqual(retired.returncode, 0)
        receipt = self.cli("entry", "get", work_id, entry["entryId"])
        self.assertEqual(receipt["deliveries"][0]["agentInstanceId"], ids["child"])
        self.assertEqual(self.cli("session", "get", original["sessionId"])["sessionId"], original["sessionId"])

        # A whole tree can also be installed, replaced and cleared on an initially empty Work.
        empty = self.cli("work", "create", "--project", "work")["workId"]
        installed = self.cli("tree", "create", empty, "--spec", str(file))
        retained = installed["keyMap"]["lead"]
        foreign = self.invoke("entry", "create", work_id, "--to", retained, "--text", "wrong work")
        self.assertNotEqual(foreign.returncode, 0)
        listed = self.cli("work", "list", "--project", "work")
        self.assertTrue({work_id, empty} <= {w["workId"] for w in listed["works"]})
        replacement = {
            "nodes": [{"key": "new-label", "agentInstanceId": retained}],
            "roots": ["new-label"], "adjacency": {"new-label": []},
        }
        file.write_text(json.dumps(replacement))
        swapped = self.cli("tree", "replace", empty, "--spec", str(file))
        self.assertEqual(swapped["keyMap"], {"new-label": retained})
        self.cli("tree", "delete", empty, "--request-key", "clear")
        self.cli("tree", "delete", empty, "--request-key", "clear")
        self.assertNotEqual(self.invoke("tree", "get", empty).returncode, 0)

    def entry_accepted(self, work, entry, count):
        def check():
            value = self.cli("entry", "get", work, entry)
            deliveries = value["deliveries"]
            unexpected = [d for d in deliveries if d["status"] in ("rejected", "unknown")]
            self.assertEqual(unexpected, [])
            return len(deliveries) == count and all(d["status"] == "accepted" for d in deliveries) and value
        return wait_for(check)

    def test_project_event_correlation_and_replay(self):
        def event(identifier, subject="org/repo#42"):
            return {"source": "fixture", "id": identifier, "type": "pr.changed", "subject": subject,
                    "data": {"revision": identifier}}

        def trigger(payload):
            path = self.root / (payload["id"] + ".json")
            path.write_text(json.dumps(payload))
            return self.cli("event", "create", "--project", "work", "--file", str(path), remote=True)

        def disposition(receipt, expected="admitted"):
            def ready():
                value = self.cli("event", "get", "--project", "work", receipt["eventId"])
                row = value["dispositions"][0]
                if row["state"] != "pending":
                    self.assertEqual(row["state"], expected, row)
                    return row
                return False
            return wait_for(ready)

        first, next_event = event("initial-pr"), event("followup-pr")
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            first_receipt, next_receipt = list(pool.map(trigger, [first, next_event]))
        first_route = disposition(first_receipt)
        second_route = disposition(next_receipt)
        work = first_route["workId"]
        self.assertEqual(second_route["workId"], work)
        self.assertNotEqual(first_route["entryId"], second_route["entryId"])
        self.entry_accepted(work, first_route["entryId"], 2)
        self.entry_accepted(work, second_route["entryId"], 2)
        self.assertEqual(len(self.cli("entry", "list", work)["entries"]), 2)
        self.assertEqual(trigger(first)["eventId"], first_receipt["eventId"])

        original_spec = self.subscription_spec.read_text()
        self.subscription_spec.write_text("invalid TreeSpec")
        try:
            same = disposition(trigger(event("same-active-work")))
            self.assertEqual(same["workId"], work)
            self.entry_accepted(work, same["entryId"], 2)
            failed = disposition(trigger(event("new-subject", "org/repo#99")), "failed")
            self.assertIn("invalid subscription TreeSpec", failed["reason"])
        finally:
            self.subscription_spec.write_text(original_spec)

        self.restart(graceful=True)
        replay = disposition(trigger(first))
        self.assertEqual(replay["workId"], work)
        self.assertEqual(replay["entryId"], first_route["entryId"])
        self.assertEqual(len(self.cli("entry", "list", work)["entries"]), 3)

        # A follow-up resumes this Work's member sessions after the daemon restarts.
        host = Mcp(url=self.http + "/mcp", token=self.env["AMX_TEST_MCP"])
        try:
            resumed = disposition(host.call("create_project_event", projectId="work", event=event("after-restart")))
            self.assertEqual(resumed["workId"], work)
            self.entry_accepted(work, resumed["entryId"], 2)
            shown = host.call("get_project_event", projectId="work", eventId=first_receipt["eventId"])
            self.assertEqual(shown["dispositions"][0]["entryId"], first_route["entryId"])
        finally:
            host.close()

        self.cli("work", "close", work)
        new = disposition(trigger(event("after-close")))
        self.assertNotEqual(new["workId"], work)
        self.entry_accepted(new["workId"], new["entryId"], 2)


    def test_event_work_member_collaboration_and_conclusion(self):
        def trigger(event_id):
            item = self.root / (event_id + ".json")
            item.write_text(json.dumps({
                "source":"fixture","id":event_id,"type":"ticket.updated","subject":"TICKET-17",
                "data":{"ticket":"TICKET-17"},
            }))
            event = self.cli("event", "create", "--project", "work", "--file", str(item), remote=True)
            def assigned():
                value = self.cli("event", "get", "--project", "work", event["eventId"])
                row = next(item for item in value["dispositions"] if item["subscriptionId"] == "ticket-review")
                if row["state"] == "pending":
                    return False
                self.assertEqual(row["state"], "admitted", row)
                return row
            return wait_for(assigned)

        first = trigger("collaboration-start")
        work = first["workId"]
        self.entry_accepted(work, first["entryId"], 1)
        snapshot = self.cli("work", "get", work)
        lead = snapshot["resultMemberId"]
        self.assertIsNone(snapshot["result"])
        other_work = self.cli("work", "create", "--project", "work")["workId"]
        late = self.cli("tree", "node", "create", work, "--agent", "legacy", "--parent", lead,
                        "--name", "Late verifier", "--responsibility", "Verify the ticket")["node"]
        worker = late["agentInstanceId"]

        def exercise(label, member, action, **args):
            text = "fixture-collaborate " + json.dumps(dict(action=action,scenario=label,**args))
            admission = self.cli("entry", "create", work, "--to", member, "--text", text)
            self.entry_accepted(work, admission["entryId"], 1)
            return outcome(label)

        def outcome(label):
            def observed():
                for row in self.calls(method="member_outcome"):
                    if row["params"]["scenario"] == label:
                        value = row["params"]["outcome"]
                        self.assertNotIn("fixtureError", value)
                        return value
                return False
            return wait_for(observed)

        sent = exercise("lead-discovers-late-worker", lead, "send",
                        recipient="Late verifier", foreignWork=other_work,
                        key="member-mail", text="Verify TICKET-17")
        message = sent["message"]
        self.assertEqual(sent["context"]["agentInstanceId"], lead)
        self.assertTrue(sent["context"]["canPublishResult"])
        self.assertEqual(sent["peer"]["responsibility"], "Verify the ticket")
        self.assertEqual((message["senderId"], message["recipientId"]), (lead, worker))
        self.assertEqual(sent["retry"]["messageId"], message["messageId"])
        self.assertEqual(sent["changed"]["kind"], "conflict")
        self.assertEqual(sent["foreign"]["kind"], "forbidden")
        self.assertEqual(sent["ownerOnly"]["kind"], "forbidden")
        evidence = self.entry_accepted(work, message["entryId"], 1)
        self.assertEqual(evidence["deliveries"][0]["agentInstanceId"], worker)
        self.assertTrue(any(
            "Message " + message["messageId"] + " from " + lead in log["params"]["prompt"][0]["text"]
            for log in self.calls(method="session/prompt", version=1)
        ))

        inbox = exercise("worker-inbox", worker, "inbox", other=lead, key="forbidden")
        self.assertFalse(inbox["context"]["canPublishResult"])
        self.assertNotIn("agentmux_update_work_result", inbox["tools"])
        self.assertEqual(inbox["inbox"]["messages"][0]["messageId"], message["messageId"])
        self.assertEqual(inbox["foreignInbox"]["kind"], "forbidden")
        self.assertEqual(inbox["publish"]["kind"], "forbidden")
        back = exercise("worker-replies", worker, "send", recipient="Lead",
                        foreignWork=other_work, key="reply-mail", text="Ticket verified")["message"]
        self.entry_accepted(work, back["entryId"], 1)
        self.assertEqual((back["senderId"], back["recipientId"]), (worker, lead))

        published = exercise("lead-publishes", lead, "result", key="lead-result",
                             text="Verification complete")["result"]
        self.assertEqual(published["state"], "active")
        self.assertEqual(published["result"]["text"], "Verification complete")
        self.assertEqual(published["result"]["entryId"], published["latestEntryId"])
        self.assertEqual(published["result"]["submittedBy"]["agentInstanceId"], lead)

        self.restart(graceful=True)
        mailbox = self.cli("message", "list", work, remote=True)
        self.assertEqual({row["messageId"] for row in mailbox["messages"]},
                         {message["messageId"], back["messageId"]})
        self.assertEqual(self.cli("message", "list", work, "--after", str(mailbox["nextAfter"]))["messages"], [])
        shown = self.cli("message", "get", work, message["messageId"])
        self.assertEqual(shown["delivery"]["status"], "accepted")

        followup = trigger("collaboration-followup")
        self.assertEqual(followup["workId"], work)
        self.entry_accepted(work, followup["entryId"], 1)
        after = self.cli("work", "get", work)
        self.assertEqual(after["result"], published["result"])
        self.assertEqual(after["latestEntryId"], followup["entryId"])
        self.assertGreater(after["revision"], published["revision"])
        resumed = exercise("same-member-after-restart", lead, "context")
        self.assertEqual(resumed["context"]["agentInstanceId"], lead)

        # The earlier validator cannot publish a conclusion for this newer Entry.
        def set_result(revision, key, text):
            return self.invoke("work", "update-result",work,"--if-revision",str(revision),
                               "--request-key",key,"--text",text,remote=True)

        stale = set_result(published["revision"], "owner-revise", "Stale conclusion")
        self.assertNotEqual(stale.returncode, 0)
        self.assertIn("work revision changed", stale.stderr)
        after = self.cli("work", "get", work)
        updated = set_result(after["revision"], "owner-revise", "Final conclusion")
        self.assertEqual(updated.returncode, 0, updated.stderr)
        revised = json.loads(updated.stdout)
        replay = set_result(after["revision"], "owner-revise", "Final conclusion")
        self.assertEqual(json.loads(replay.stdout), revised)
        self.assertNotEqual(set_result(after["revision"], "owner-revise", "Different conclusion").returncode, 0)

        # Retiring a live member invalidates the grant even while its ACP process remains open.
        self.cli("session", "resume", late["sessionId"])
        self.cli("tree", "node", "delete", work, worker)
        command = "fixture-collaborate " + json.dumps({"action":"context","scenario":"retired-member"})
        self.cli("submission", "create", late["sessionId"], "--text", command)
        self.assertEqual(outcome("retired-member"), {"membershipInactive":True})

        host = Mcp(url=self.http + "/mcp", token=self.env["AMX_TEST_MCP"])
        try:
            self.assertEqual(host.call("get_work", workId=work)["result"]["text"], "Final conclusion")
            closed = host.call("close_work", workId=work)
            self.assertEqual(closed["state"], "closed")
            self.assertEqual(closed["result"], revised["result"])
        finally:
            host.close()

    def test_published_openapi_matches_the_generated_contract(self):
        repo = Path(__file__).resolve().parent.parent
        contract = os.environ.get("AGENTMUX_TEST_OPENAPI", repo / "docs" / "management.openapi.json")
        artifact = Path(contract).read_bytes()
        redoc = repo / "crates" / "rest" / "assets" / "redoc"
        page = (redoc / "index.html").read_bytes()
        script = b"/*\n" + (redoc / "LICENSE").read_bytes() + b"*/\n"
        script += (redoc / "redoc.standalone.js").read_bytes()
        self.assertIn(b'spec-url="/openapi.json"', page)
        self.assertIn(b'src="/docs/redoc.standalone.js"', page)

        def check(response, content_type, expected):
            self.assertEqual(response.status, 200)
            self.assertEqual(response.headers["AgentMux-Server-Version"], RELEASE)
            self.assertEqual(response.headers.get_content_type(), content_type)
            self.assertEqual(response.read(), expected)

        tls = ssl.create_default_context(cafile=str(self.root / "cert.pem"))
        for path, content_type, expected in (
            ("/openapi.json", "application/json", artifact),
            ("/docs", "text/html", page),
            ("/docs/redoc.standalone.js", "text/javascript", script),
        ):
            for url, context in ((self.http, None), (self.https, tls)):
                with self.subTest(path=path, listener=url):
                    with urllib.request.urlopen(url + path, context=context, timeout=5) as response:
                        check(response, content_type, expected)
            with self.subTest(path=path, listener=self.sock):
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
                    stream.settimeout(5)
                    stream.connect(str(self.sock))
                    stream.sendall(f"GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".encode())
                    with http.client.HTTPResponse(stream) as response:
                        response.begin()
                        check(response, content_type, expected)
        document = json.loads(artifact)
        paths = document["paths"]
        schemas = document["components"]["schemas"]
        operations = {}
        operation_tags = {}
        methods = {
            "List": "get", "Get": "get", "Create": "post",
            "Put": "put", "Update": "patch", "Delete": "delete",
            "Answer": "post", "Cancel": "post", "Close": "post",
            "Resume": "post", "Revoke": "post",
        }
        for path, path_item in paths.items():
            for method, operation in path_item.items():
                name = operation["operationId"]
                self.assertNotIn(name, operations)
                operations[name] = (method, path)
                self.assertEqual(len(operation["tags"]), 1, name)
                operation_tags[name] = operation["tags"][0]
                verb = next((verb for verb in methods if name.startswith(verb)), None)
                self.assertIsNotNone(verb, name)
                self.assertEqual(method, methods[verb], name)
                if method == "get":
                    self.assertNotIn("requestBody", operation, name)
                if "requestBody" in operation:
                    ref = operation["requestBody"]["content"]["application/json"]["schema"]["$ref"]
                    self.assertEqual(ref, f"#/components/schemas/{name}Body")
                    self.assertIn(f"{name}Body", schemas)
                if "x-agentmux-response" in operation:
                    self.assertEqual(operation["x-agentmux-response"], f"{name}Response")
                    self.assertIn(f"{name}Response", schemas)
        tags = [tag["name"] for tag in document["tags"]]
        grouped_tags = [tag for group in document["x-tagGroups"] for tag in group["tags"]]
        self.assertEqual(grouped_tags, tags)
        self.assertEqual(len(tags), len(set(tags)))
        self.assertEqual(set(operation_tags.values()), set(tags))
        for name, tag in (
            ("ListWorks", "Works"),
            ("PutTree", "Agent Trees"),
            ("GetSubtree", "Tree Nodes"),
            ("ListProjectEvents", "Project Events"),
            ("ListSessionEvents", "Session Events"),
            ("CreateSessionSubmission", "Session Submissions"),
            ("RevokeDevice", "Devices"),
        ):
            self.assertEqual(operation_tags[name], tag)

        self.assertEqual(operations["ListWorks"], ("get", "/api/projects/{projectId}/works"))
        self.assertEqual(operations["GetWork"], ("get", "/api/works/{workId}"))
        self.assertEqual(operations["CreateWork"], ("post", "/api/works"))
        self.assertEqual(operations["PutTree"], ("put", "/api/works/{workId}/tree"))
        self.assertIn("parentId", schemas["UpdateTreeNodeBody"]["properties"])
        self.assertTrue({"TreeSpec", "WorkspaceMode", "CallerIdentity", "PairedDevice"} <= schemas.keys())

        self.assertIn("201", paths["/api/works/{workId}/messages"]["post"]["responses"])
        self.assertIn("text/event-stream", paths["/api/v1/sessions/{sessionId}/events"]["get"]["responses"]["200"]["content"])
        self.assertTrue({"If-Match","Idempotency-Key"} <= {
            parameter["name"] for parameter in paths["/api/works/{workId}"]["patch"]["parameters"]
        })
        self.assertIn("x-agentmux-access", paths["/api/v1/devices"]["get"])

    def test_managed_tree_keeps_directory_for_retired_member(self):
        work = self.cli("work", "create", "--project", "work", "--spec", str(self.subscription_spec), "--managed")
        work_id = work["workId"]
        checkout = Path(work["workspace"]["path"])
        nodes = self.cli("tree", "get", work_id)["nodes"]
        for node in nodes:
            wait_for(lambda: self.cli("session", "get", node["sessionId"])["lifecycle"] == "active")

        retained, retired = nodes
        self.cli("tree", "node", "delete", work_id, retired["agentInstanceId"])
        self.cli("work", "close", work_id)
        self.cli("session", "close", retained["sessionId"])
        snapshot = self.cli("work", "get", work_id)
        self.assertEqual(snapshot["workspace"]["cleanup"]["state"], "pending")
        self.assertTrue(checkout.is_dir())

        self.cli("session", "close", retired["sessionId"])
        settled = self.decided(work_id)
        self.assertEqual(settled["workspace"]["cleanup"]["state"], "removed")
        self.assertFalse(checkout.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
