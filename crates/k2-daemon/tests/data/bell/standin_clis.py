#!/usr/bin/env python3
"""A scripted model for the real Claude Code, Codex, Gemini and Grok programs,
on 127.0.0.1: no account, a made-up key, and no outside network for them.

standin_clis.py <tool> <program> <home> <workspace> <dir>: writes what the
program needs into <home> (its first questions answered, the model's address),
then <dir>/<tool>, a script that starts it, and serves until it is ended.
`STEP-<n>-cmd` in a prompt makes the model ask for a command (it makes
`made_<n>`), `STEP-<n>-ask` for the program's own question, `STEP-<n>-work`
writes quietly for half a minute, with a picture of a question in its text.
<dir>/model.log says what was asked for."""
import http.server, json, os, re, shlex, sys, threading, time
KEY = "sk-ant-api03-made-up-key-0000000000000000000000000000000000"
PICTURE = ["I looked at the old page. It showed this:", "", "Do you want to proceed?", "❯ 1. Yes", "  2. No", "", "Enter to select · Esc to cancel", "", "Nothing of that is asked now."]
SHELL = ("exec_command", "shell_command", "shell", "local_shell", "run_shell_command", "run_terminal_command", "run_terminal_cmd", "bash", "Bash", "Shell")
ASK = ("request_user_input", "ask_user", "ask_user_question", "ask_question", "AskUserQuestion")
def serve(tool, note):
    done = set()
    class H(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        def log_message(self, *a): pass
        def out(self, b, ct="application/json"):
            self.send_response(200); self.send_header("content-type", ct); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
        def stream(self, events, slow):
            self.send_response(200); self.send_header("content-type", "text/event-stream"); self.send_header("connection", "close"); self.end_headers()
            for e in events:
                self.wfile.write(e.encode()); self.wfile.flush()
                if slow: time.sleep(slow)
            self.close_connection = True
        def do_GET(self): self.out(b'{"object":"list","data":[{"id":"s","object":"model"}],"models":[]}')
        def do_HEAD(self): self.out(b"")
        def do_POST(self):
            body = self.rfile.read(int(self.headers.get("content-length") or 0))
            try: r = json.loads(body)
            except Exception: r = {}
            if "count_tokens" in self.path: return self.out(b'{"input_tokens":10}')
            tools = []
            for t in r.get("tools") or []:
                for f in t.get("functionDeclarations") or ([t.get("function") or t] if isinstance(t, dict) else []): tools.append((f.get("name") or t.get("type") or "?", f.get("parameters") or f.get("parametersJsonSchema") or f.get("input_schema") or {}))
            text = json.dumps(r.get("input") or r.get("messages") or r.get("contents") or "")
            steps = re.findall(r"STEP-(\d+)-([a-z]+)", text); k, mode = steps[-1] if steps else ("0", "none")
            call = None
            if mode in ("cmd", "ask") and k not in done and tools:
                want = ASK if mode == "ask" else SHELL
                pick = next(((n, list(p.get("properties") or {})) for n, p in tools if n in want), None)
                done.add(k)
                if pick:
                    n, p = pick
                    cmd = f"touch made_{k}" if tool != "grok" else f"curl -s http://127.0.0.1:9/{k}; touch made_{k}"
                    if mode == "ask": a = {"questions": [{"id": "folder", "question": f"Which folder should I clean, number {k}?", "header": "Folder", "type": "choice", "multiSelect": False, "options": [{"label": "build", "description": "The build output"}, {"label": "scratch", "description": "The scratch folder"}]}]}
                    elif n == "shell": a = {"command": ["bash", "-lc", cmd]}
                    elif "cmd" in p: a = {"cmd": cmd}
                    else: a = {"command": cmd}
                    if "sandbox_permissions" in p: a["sandbox_permissions"] = "require_escalated"
                    if "justification" in p: a["justification"] = "Shall I make the file?"
                    if "description" in p: a["description"] = "Make a file"
                    call = (n, a); note(f"call {k} {n}")
                else: note(f"no tool for {k}: {[n for n, _ in tools][:30]}")
            quiet = mode == "work" and k not in done
            if quiet: done.add(k)
            say = [f"Line {i}: reading file {i} of 20.\n" for i in range(10)] + [x + "\n" for x in PICTURE] + [f"Line {i}: done.\n" for i in range(10, 20)] if quiet else [f"Done with {k}."]
            slow = 1.0 if quiet else 0; cid = f"call_{k}"
            if "generateContent" in self.path or "GenerateContent" in self.path:
                parts = [{"functionCall": {"name": call[0], "args": call[1]}}] if call else [{"text": s} for s in say]
                one = lambda p, fin: {"candidates": [{"content": {"role": "model", "parts": [p]}, **({"finishReason": "STOP"} if fin else {}), "index": 0}], "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}}
                if "stream" in self.path: return self.stream([f"data: {json.dumps(one(p, i == len(parts) - 1))}\n\n" for i, p in enumerate(parts)], slow)
                return self.out(json.dumps(one({"text": "".join(say)} if not call else parts[0], True)).encode())
            if "/messages" in self.path:
                block = {"type": "tool_use", "id": "toolu_" + k, "name": call[0], "input": {}} if call else {"type": "text", "text": ""}
                deltas = [{"type": "input_json_delta", "partial_json": json.dumps(call[1])}] if call else [{"type": "text_delta", "text": s} for s in say]
                msg = {"id": "msg_" + k, "type": "message", "role": "assistant", "model": r.get("model", "s"), "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}
                stop = "tool_use" if call else "end_turn"
                if not r.get("stream"):
                    return self.out(json.dumps(dict(msg, content=[dict(block, input=call[1])] if call else [{"type": "text", "text": "".join(say)}], stop_reason=stop)).encode())
                evs = [("message_start", {"message": msg}), ("content_block_start", {"index": 0, "content_block": block})] + [("content_block_delta", {"index": 0, "delta": d}) for d in deltas] + [("content_block_stop", {"index": 0}), ("message_delta", {"delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 1}}), ("message_stop", {})]
                return self.stream([f"event: {t}\ndata: {json.dumps(dict(d, type=t))}\n\n" for t, d in evs], slow)
            if "responses" in self.path:
                item = {"type": "function_call", "id": "fc_" + k, "call_id": cid, "name": call[0], "arguments": json.dumps(call[1]), "status": "completed"} if call else {"type": "message", "id": "m_" + k, "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "".join(say), "annotations": []}]}
                resp = {"id": "resp_" + k, "object": "response", "status": "completed", "model": "s", "output": [item], "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2, "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}}}
                open_item = item if call else dict(item, status="in_progress", content=[])
                evs = [("response.created", {"response": dict(resp, status="in_progress", output=[])}), ("response.output_item.added", {"output_index": 0, "item": open_item})]
                if not call: evs += [("response.output_text.delta", {"item_id": item["id"], "output_index": 0, "content_index": 0, "delta": s}) for s in say]
                evs += [("response.output_item.done", {"output_index": 0, "item": item}), ("response.completed", {"response": resp})]
                return self.stream([f"event: {t}\ndata: {json.dumps(dict(d, type=t))}\n\n" for t, d in evs], slow)
            deltas = [{"role": "assistant", "content": None, "tool_calls": [{"index": 0, "id": cid, "type": "function", "function": {"name": call[0], "arguments": json.dumps(call[1])}}]}] if call else [{"role": "assistant", "content": s} for s in say]
            fin = "tool_calls" if call else "stop"; u = {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            ch = lambda d, f: {"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "s", "choices": [{"index": 0, "delta": d, "finish_reason": f}], **({"usage": u} if f else {})}
            if r.get("stream"): return self.stream([f"data: {json.dumps(ch(d, None))}\n\n" for d in deltas] + [f"data: {json.dumps(ch({}, fin))}\n\n", "data: [DONE]\n\n"], slow)
            m = deltas[0] if call else {"role": "assistant", "content": "".join(say)}
            self.out(json.dumps({"id": "c", "object": "chat.completion", "created": 1, "model": "s", "choices": [{"index": 0, "message": m, "finish_reason": fin}], "usage": u}).encode())
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=s.serve_forever, daemon=True).start(); return s
def start(tool, program, home, ws, port):
    """The script that starts the program, its settings written."""
    env = {"HOME": home, "NO_PROXY": "127.0.0.1,localhost", "HTTPS_PROXY": "http://127.0.0.1:9", "HTTP_PROXY": "http://127.0.0.1:9", "DISABLE_TELEMETRY": "1", "DISABLE_AUTOUPDATER": "1", "BROWSER": "/bin/true", "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8"}
    args, there = [], os.path.join(home, "." + tool)
    os.makedirs(there, exist_ok=True)
    if tool == "claude":
        path = home + "/.claude.json"
        json.dump({"hasCompletedOnboarding": True, "theme": "dark", "customApiKeyResponses": {"approved": [KEY[-20:]], "rejected": []}, "projects": {ws: {"hasTrustDialogAccepted": True, "allowedTools": []}}}, open(path, "w"))
        env |= {"ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}", "ANTHROPIC_API_KEY": KEY, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"}
        args = ["--permission-mode", "default"]
    elif tool == "codex":
        open(there + "/config.toml", "w").write(f'model = "s"\nmodel_provider = "s"\napproval_policy = "on-request"\nsandbox_mode = "read-only"\ncheck_for_update_on_startup = false\n[model_providers.s]\nname = "s"\nbase_url = "http://127.0.0.1:{port}/v1"\nwire_api = "responses"\nenv_key = "S_KEY"\n[projects."{ws}"]\ntrust_level = "trusted"\n')
        env["S_KEY"] = KEY
        args = ["--no-daemon"]
    elif tool == "gemini":
        json.dump({"security": {"auth": {"selectedType": "gemini-api-key"}, "folderTrust": {"enabled": False}}, "general": {"disableAutoUpdate": True, "enableAutoUpdate": False}, "privacy": {"usageStatisticsEnabled": False}}, open(there + "/settings.json", "w"))
        env |= {"GEMINI_API_KEY": KEY, "GOOGLE_GEMINI_BASE_URL": f"http://127.0.0.1:{port}"}
    else:
        open(there + "/config.toml", "w").write(f'[models]\ndefault = "s"\n[model.s]\nmodel = "s"\nbase_url = "http://127.0.0.1:{port}/v1"\nname = "s"\napi_key = "{KEY}"\ncontext_window = 200000\n')
        # As K5 writes it for a workspace it knows (`cli_folder_trust`).
        open(there + "/trusted_folders.toml", "w").write(f'[folders."{ws}"]\ntrusted = true\ndecided_at = {int(time.time())}\n')
        env["XAI_API_KEY"] = KEY
        args = ["--permission-mode", "default"]
    sets = "".join(f"export {k}={shlex.quote(v)}\n" for k, v in env.items())
    return f"#!/bin/sh\n{sets}exec {shlex.join([program, *args])}\n"


if __name__ == "__main__":
    tool, program, home, ws, where = sys.argv[1:]
    log, lock = open(where + "/model.log", "a"), threading.Lock()

    def note(line):
        with lock:
            print(line, file=log, flush=True)

    server = serve(tool, note)
    script = f"{where}/{tool}"
    with open(script + ".new", "w") as f:
        f.write(start(tool, program, home, ws, server.server_address[1]))
    os.chmod(script + ".new", 0o755)
    os.rename(script + ".new", script)
    threading.Event().wait()
