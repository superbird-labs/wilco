#!/usr/bin/env python3
# A stand-in for llama-server, for tools/check-computer.sh and
# tools/check-workshop.sh only: no model, a script. It takes the router's flags,
# answers on 127.0.0.1 only, lists the models of its preset as loaded and seeing,
# passes the tool check (each of its probes natively, and constrained with the
# answer tool or tiny with $ lines when the request asks so, then a one-token
# yes). With the workshop's tools it reads invoice.py, fixes its total, runs the
# tests and says so. Otherwise it plays a model doing "press the Send button" on
# Wilco's private desk:
#   windows, look, click on Send, focus Fields, type "hello" (the test app then
#   moves the focus to its password field), type "hunter2" (refused), then a
#   slow answer, one word a second, for Stop to cut.
# It finds Send by asking the desk's own sway, as a model would by looking (with no private desk,
# the sway in SWAYSOCK: tools/check-screen.sh's stand-in for the person's own screen).
# With FAKE_PLAY=browse (tools/check-browse-app.sh) it plays a Browse job on the check's
# linia.test instead: see browse() below.
import glob
import re
import json
import os
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

args = sys.argv[1:]
flag = lambda name: args[args.index(name) + 1]
PORT = int(flag("--port"))
MODELS = [l.strip()[1:-1] for l in open(flag("--models-preset")) if l.strip().startswith("[") and l.strip() != "[*]"]
COLS, ROWS = 16, 9


def desk(*what):
    socks = glob.glob(os.path.join(os.environ["XDG_RUNTIME_DIR"], "wilco/desk/sway-ipc.*.sock"))
    # tools/check-screen.sh: no private desk, "your screen" is the check's own sway
    socks = socks or [s for s in [os.environ.get("SWAYSOCK")] if s]
    if not socks:
        return None
    out = subprocess.run(["swaymsg", "-s", socks[0], "-r", "-t", *what], capture_output=True, text=True)
    return json.loads(out.stdout) if out.returncode == 0 else None


def window(title):
    todo = [desk("get_tree") or {}]
    while todo:
        n = todo.pop()
        if n.get("name") == title and n.get("pid"):
            return n
        todo += n.get("nodes", []) + n.get("floating_nodes", [])
    return None


def send_cell():
    r = window("Send")["rect"]
    o = next(o for o in desk("get_outputs") if o["active"])["rect"]
    w, h = o["width"], o["height"]
    for c in range(COLS):
        for row in range(ROWS):
            x, y = (2 * c + 1) * w // (2 * COLS), (2 * row + 1) * h // (2 * ROWS)
            if r["x"] + 20 < x < r["x"] + r["width"] - 20 and r["y"] + 20 < y < r["y"] + r["height"] - 20:
                return "%s%d" % (chr(65 + c), row + 1)
    raise SystemExit("no cell inside Send")


def data(v):
    return "data: %s\n\n" % json.dumps(v)


def call(name, arguments):
    t = {"index": 0, "id": "c%d" % time.monotonic_ns(), "function": {"name": name, "arguments": json.dumps(arguments)}}
    return [data({"choices": [{"delta": {"tool_calls": [t]}}]}),
            data({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}), "data: [DONE]\n\n"]


def say(*words, pause=0):
    return [data({"choices": [{"delta": {"content": w}}]}) for w in words] + ["data: [DONE]\n\n"], pause


# the tool check's probes, by the person's question: the calls a good model makes, then its answer
PROBES = [
    ("What time is it", [("what_time_is_it", {})], "It is 9:00."),
    ("17 plus 25", [("add_numbers", {"a": 17, "b": 25})], "17 plus 25 is 42."),
    ("where Ana lives", [("find_city", {"person": "Ana"}), ("weather", {"city": "Lisbon"})], "It is sunny in Lisbon."),
    # the first weather call is told the service is busy: it calls again
    ("weather in Lisbon", [("weather", {"city": "Lisbon"}), ("weather", {"city": "Lisbon"})], "Sunny."),
]


def text_of(m):
    c = m.get("content") or ""
    return c if isinstance(c, str) else " ".join(p.get("text", "") for p in c if isinstance(p, dict))


def probe(body, msgs):
    first = next((text_of(m) for m in msgs if m.get("role") == "user"), "")
    found = next((p for p in PROBES if p[0] in first), None)
    if found is None:
        return None
    _, calls, answer = found
    # a tool's answer: a tool message, or in tiny mode a user turn that says so
    done = sum(1 for m in msgs if m.get("role") == "tool"
               or (m.get("role") == "user" and text_of(m).startswith("Result of ")))
    tiny = not body.get("tools")
    if done < len(calls):
        name, a = calls[done]
        if tiny:
            return say("$ %s %s" % (name, " ".join("%s=%s" % kv for kv in a.items())))
        return call(name, a), 0
    if body.get("tool_choice") == "required":
        return call("answer", {"text": answer}), 0
    return say(answer)


def yes():
    top = [{"token": "yes", "logprob": -0.01}, {"token": "no", "logprob": -5.0}]
    return {"choices": [{"message": {"content": "yes"}, "finish_reason": "length",
                         "logprobs": {"content": [{"token": "yes", "logprob": -0.01, "top_logprobs": top}]}}]}


def reply(body):
    msgs = body.get("messages", [])
    tools = [t["function"]["name"] for t in body.get("tools", [])]
    done = sum(1 for m in msgs if m.get("role") == "tool")
    probed = probe(body, msgs)
    if probed is not None:
        return probed
    if "edit_file" in tools:
        return workshop(done)
    if os.environ.get("FAKE_PLAY") == "browse" and "snapshot" in tools:
        return browse(msgs, done)
    if "look" not in tools:
        return say("Hello.")
    if done == 0:
        # the check starts the test app once the desk is up: wait for it, as a person would
        for _ in range(300):
            if window("Send") and window("Fields"):
                break
            time.sleep(0.1)
        return call("windows", {}), 0
    fields = (window("Fields") or {}).get("id", 0)
    script = [None, ("look", {}), ("click", {"cell": send_cell() if done == 2 else ""}),
              ("focus", {"window": fields}), ("type", {"text": "hello"}), ("type", {"text": "hunter2"})]
    if done < len(script):
        return call(*script[done]), 0
    return say(*["word "] * 60, pause=1)


def ref(msgs, name):
    # the newest snapshot's ref for the control called `name`, as a model reads it
    for m in reversed(msgs):
        t = text_of(m) if m.get("role") == "tool" else ""
        got = re.search(r'"%s"[^\n]*\[ref=(\d+)\]' % re.escape(name), t)
        if got:
            return "@" + got.group(1)
    return "@999"


def browse(msgs, done):
    # tools/check-browse-app.sh: Invoices (unasked in Ask for risky), Search, Send (the always
    # card), a link to other.test (answered no), a download (yes), a card field (refused),
    # then a slow answer for Stop
    script = [("go", {"url": "http://linia.test/"}), ("snapshot", {}),
              ("click", {"ref": ref(msgs, "Invoices")}), ("snapshot", {}),
              ("type", {"ref": ref(msgs, "Search"), "text": "november"}),
              ("click", {"ref": ref(msgs, "Messages")}), ("snapshot", {}),
              ("click", {"ref": ref(msgs, "Send")}), ("snapshot", {}),
              ("click", {"ref": ref(msgs, "Other site")}),
              ("click", {"ref": ref(msgs, "Invoice file")}),
              ("type", {"ref": ref(msgs, "Card number"), "text": "4111 1111 1111 1111"})]
    if done < len(script):
        return call(*script[done]), 0
    return say(*["word "] * 60, pause=1)


def workshop(done):
    # tools/check-workshop.sh: read the code, fix it, run the tests, say so
    fix = ('return sum(l["price"] for l in lines)', 'return sum(l["price"] * l["quantity"] for l in lines)')
    script = [("read_file", {"path": "invoice.py"}),
              ("edit_file", {"path": "invoice.py", "old": fix[0], "new": fix[1]}),
              ("run", {"command": "python3 -m unittest"})]
    if done < len(script):
        return call(*script[done]), 0
    return say("Fixed: the total counts each line's quantity now, and the tests pass.")


class Engine(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def json(self, v):
        b = json.dumps(v).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        if self.path == "/health":
            return self.json({"status": "ok"})
        if self.path in ("/models", "/v1/models"):
            return self.json({"data": [{"id": m, "status": {"value": "loaded"}, "context_length": 32768,
                                        "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]}}
                                       for m in MODELS]})
        if self.path == "/models/sse":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            try:
                while True:
                    self.wfile.write(b": still here\n\n")
                    self.wfile.flush()
                    time.sleep(5)
            except OSError:
                return
        self.send_error(404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        if self.path != "/v1/chat/completions":
            return self.json({"success": True})
        # a one-token yes or no check: always a clear yes
        if body.get("logprobs") and not body.get("stream", True):
            return self.json(yes())
        parts, pause = reply(body)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        try:
            for p in parts:
                self.wfile.write(p.encode())
                self.wfile.flush()
                time.sleep(pause)
        except OSError:
            return


ThreadingHTTPServer(("127.0.0.1", PORT), Engine).serve_forever()
