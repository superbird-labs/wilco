#!/usr/bin/env python3
# A stand-in for llama-server, for tools/check-computer.sh only: no model, a
# script. It takes the router's flags, answers on 127.0.0.1 only, lists the
# models of its preset as loaded and seeing, passes the tool check, and plays a
# model doing "press the Send button" on Wilco's private desk:
#   windows, look, click on Send, focus Fields, type "hello" (the test app then
#   moves the focus to its password field), type "hunter2" (refused), then a
#   slow answer, one word a second, for Stop to cut.
# It finds Send by asking the desk's own sway, as a model would by looking.
import glob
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


def reply(body):
    msgs = body.get("messages", [])
    tools = [t["function"]["name"] for t in body.get("tools", [])]
    done = sum(1 for m in msgs if m.get("role") == "tool")
    if "what_time_is_it" in tools:
        return say("It is nine.") if done else (call("what_time_is_it", {}), 0)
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
