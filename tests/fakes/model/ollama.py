#!/usr/bin/env python3
"""A stand-in for Ollama: the answers K2 reads, and one tool call.

    ollama.py <port file>                    the server
    ollama.py create <name> -f <Modelfile>   the command, as far as K2 says it

Two LLMs: qwen3:8b can use tools and, as every LLM in a fresh Ollama, holds
4096 tokens until somebody gives it more; gemma3:1b can't use tools. Writes
the port it took to <port file>.
"""
import json
import os
import sys
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LLMS = {
    "qwen3:8b": {"capabilities": ["completion", "tools", "thinking"], "parameters": "top_k                          20", "model_info": {"qwen3.context_length": 40960}},
    "gemma3:1b": {"capabilities": ["completion"], "parameters": "top_k 64", "model_info": {"gemma3.context_length": 32768}},
}

if sys.argv[1] == "create":
    lines = [l.split(None, 1) for l in open(sys.argv[4]).read().splitlines() if l.strip()]
    made = {"model": sys.argv[2], "from": next(v for k, v in lines if k == "FROM"), "parameters": "\n".join(v for k, v in lines if k == "PARAMETER")}
    with urllib.request.urlopen("http://" + os.environ["OLLAMA_HOST"] + "/api/create", json.dumps(made).encode()) as r:
        print("success" if r.status == 200 else r.status)
    sys.exit(0)


class H(BaseHTTPRequestHandler):
    def give(self, status, body):
        raw = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        at = {
            "/api/version": {"version": "0.40.24"},
            "/api/tags": {"models": [{"name": n} for n in LLMS]},
            "/api/ps": {"models": []},
            "/v1/models": {"object": "list", "data": [{"id": n, "owned_by": "library"} for n in LLMS]},
        }
        self.give(200, at[self.path]) if self.path in at else self.give(404, {"error": "not found"})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or b"{}")
        if self.path == "/api/create":
            LLMS[body["model"] + ("" if ":" in body["model"] else ":latest")] = {**LLMS[body["from"]], "parameters": body["parameters"]}
            return self.give(200, {"status": "success"})
        llm = LLMS.get(body.get("model")) or LLMS.get(str(body.get("model")) + ":latest")
        if llm is None:
            return self.give(404, {"error": "model not found"})
        if self.path == "/api/show":
            return self.give(200, llm)
        if "tools" not in llm["capabilities"] and body.get("tools"):
            return self.give(400, {"error": {"message": body["model"] + " does not support tools"}})
        call = {"id": "c1", "type": "function", "function": {"name": "say", "arguments": "{\"text\":\"ok\"}"}}
        self.give(200, {"choices": [{"index": 0, "message": {"role": "assistant", "content": "", "tool_calls": [call]}}]})

    def log_message(self, *a):
        pass


server = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(sys.argv[1], "w") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
