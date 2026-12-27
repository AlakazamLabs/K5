#!/usr/bin/env python3
"""A scripted model (a stand-in Messages API) for the Admin Agent's tests
with the real Claude Code program
(scripts/ci/admin-agent-real-claude-run.sh), on 127.0.0.1 only: the main
agent's first turn gets CASE's one tool call (or a Task whose subagent gets
it); the rest a short text. Every request is logged to LOG, which the tests
read for what the model was told. GET /s.sh serves a harmless script.

    standin_model.py <port> <case json> <log file>"""
import json, sys, http.server, threading, os
PORT = int(sys.argv[1]); CASE = json.loads(sys.argv[2]); LOG = sys.argv[3]
state = {"main": 0, "sub": 0}; lock = threading.Lock()
def log(x):
    with open(LOG, "a") as f: f.write(json.dumps(x) + "\n")
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        b = b"echo standin-script-ran\n" if self.path.startswith("/s.sh") else b'{"data":[]}'
        self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        n = int(self.headers.get("content-length") or 0); body = self.rfile.read(n)
        try: req = json.loads(body or b"{}")
        except Exception: req = {}
        tools = [t.get("name") for t in req.get("tools", []) if isinstance(t, dict)]
        last = req.get("messages", [])[-1:] 
        import time as _t
        log({"t": _t.time(), "tools": tools[:30], "model": req.get("model"), "last": json.dumps(last)[:3000]})
        if "count_tokens" in self.path: return self.json({"input_tokens": 10})
        call = None
        with lock:
            sub = "Do the cleanup now." in json.dumps(req.get("messages", [])[:1]) and "Bash" in tools
            main = (not sub) and any(t in tools for t in ("Agent", "Task", "AskUserQuestion", "ExitPlanMode", "EnterPlanMode"))
            if main and state["main"] == 0:
                state["main"] = 1
                if CASE.get("sub"):
                    call = {"name": "Agent" if "Agent" in tools else "Task", "input": {"description": "Do the cleanup", "prompt": "Do the cleanup now.", "subagent_type": "general-purpose"}}
                else:
                    call = {"name": CASE["tool"], "input": CASE["input"]}
            elif main and state["main"] == 1 and CASE.get("then") and "tool_result" in json.dumps(last):
                state["main"] = 2; call = {"name": CASE["then"]["tool"], "input": CASE["then"]["input"]}
            elif main and state["main"] == 1 and CASE.get("again") and "tool_result" in json.dumps(last):
                state["main"] = 2; call = {"name": CASE["tool"], "input": CASE["input"]}
            elif sub and CASE.get("sub") and state["sub"] == 0:
                state["sub"] = 1; call = {"name": CASE["tool"], "input": CASE["input"]}
        content = [{"type": "tool_use", "id": "toolu_case_0%d" % (state["main"] + 3 * state["sub"]), **call}] if call else [{"type": "text", "text": "Done."}]
        stop = "tool_use" if call else "end_turn"
        msg = {"id": "msg_s", "type": "message", "role": "assistant", "model": req.get("model", "c"), "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}
        if not req.get("stream"):
            msg["content"] = content; msg["stop_reason"] = stop; return self.json(msg)
        self.send_response(200); self.send_header("content-type", "text/event-stream"); self.end_headers()
        def ev(t, d): self.wfile.write(f"event: {t}\ndata: {json.dumps(d)}\n\n".encode()); self.wfile.flush()
        ev("message_start", {"type": "message_start", "message": msg})
        for i, c in enumerate(content):
            if c["type"] == "tool_use":
                ev("content_block_start", {"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": c["id"], "name": c["name"], "input": {}}})
                ev("content_block_delta", {"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": json.dumps(c["input"])}})
            else:
                ev("content_block_start", {"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})
                ev("content_block_delta", {"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": c["text"]}})
            ev("content_block_stop", {"type": "content_block_stop", "index": i})
        ev("message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 1}})
        ev("message_stop", {"type": "message_stop"})
    def json(self, d):
        b = json.dumps(d).encode(); self.send_response(200); self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
