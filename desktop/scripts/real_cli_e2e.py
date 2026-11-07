"""Real Claude Code hooks + real Codex through a headless AgentDock supervisor.

Everything lives in a fresh temp folder: data dir, Claude settings file, project.
The user's ~/.claude/settings.json is never read or written.
Usage: python3 -I scripts/real_cli_e2e.py <agentdock exe> <empty workdir> claude|codex
Uses the real `claude` / `codex` CLIs (costs usage). Codex runs with `-s workspace-write`
confined to <workdir>/proj. Build the exe with `cargo build --no-default-features`.
"""
import json, os, socket, subprocess, sys, time

EXE, WORK, WHAT = sys.argv[1], sys.argv[2], sys.argv[3]
DATA = os.path.join(WORK, "data")
SETTINGS_DIR = os.path.join(WORK, "claude-home")
SETTINGS = os.path.join(SETTINGS_DIR, "settings.json")
PROJ = os.path.join(WORK, "proj")
ENV = dict(os.environ, AGENTDOCK_DATA_DIR=DATA, AGENTDOCK_CLAUDE_SETTINGS=SETTINGS,
           AGENTDOCK_SUPERVISOR_IDLE_SECS="600")
RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, bool(ok), detail))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""), flush=True)


def runtime():
    try:
        with open(os.path.join(DATA, "supervisor.json")) as f:
            return json.load(f)
    except Exception:
        return None


def rpc(method, params=None, timeout=30):
    info = runtime()
    s = socket.create_connection(("127.0.0.1", info["port"]), timeout=timeout)
    f = s.makefile("rwb")
    f.write((json.dumps({"auth": info["token"], "client": "test", "subscribe": False}) + "\n").encode())
    f.write((json.dumps({"id": 1, "method": method, "params": params or {}}) + "\n").encode())
    f.flush()
    resp = json.loads(f.readline())
    s.close()
    if "error" in resp:
        raise RuntimeError(f"{method}: {resp['error']}")
    return resp["result"]


def start_supervisor():
    p = subprocess.Popen([EXE, "--supervisor", "--data-dir", DATA], env=ENV,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    t0 = time.time()
    while time.time() - t0 < 20:
        if runtime() and runtime().get("pid") == p.pid:
            try:
                rpc("ping")
                return p
            except Exception:
                pass
        time.sleep(0.2)
    raise RuntimeError("supervisor did not start")


def git(*a):
    subprocess.run(["git", "-C", PROJ, *a], check=True, capture_output=True)


def setup_project():
    os.makedirs(PROJ, exist_ok=True)
    git("init", "-q", "-b", "main")
    git("config", "user.email", "t@example.com")
    git("config", "user.name", "t")
    with open(os.path.join(PROJ, "a.txt"), "w") as f:
        f.write("hello\n")
    git("add", ".")
    git("commit", "-q", "-m", "init")
    return rpc("register_project", {"name": "proj", "path": PROJ, "environment": "windows"})["id"]


def session(sid):
    return rpc("get_session", {"id": sid})


def events(**kw):
    return rpc("list_events", dict(limit=1000, **kw))


def claude(prompt, *extra, timeout=300):
    cmd = ["claude", "-p", prompt, "--settings", SETTINGS, "--output-format", "json",
           "--allowedTools", "Bash(ls:*)", "Bash(sleep:*)", "Agent", "Task", *extra]
    r = subprocess.run(cmd, cwd=PROJ, env=ENV, capture_output=True, text=True, timeout=timeout,
                       stdin=subprocess.DEVNULL)
    try:
        out = json.loads(r.stdout)
    except Exception:
        out = {"raw": r.stdout[-500:], "stderr": r.stderr[-500:]}
    return r.returncode, out


def wait(pred, secs=20):
    t0 = time.time()
    while time.time() - t0 < secs:
        v = pred()
        if v:
            return v
        time.sleep(0.3)
    return pred()


def run_claude():
    sup = start_supervisor()
    pid = setup_project()
    # Pre-existing user settings must survive install and uninstall.
    os.makedirs(SETTINGS_DIR, exist_ok=True)
    user = {"agentdockTestKey": "keep-me", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo user-hook"}]}]}}
    with open(SETTINGS, "w") as f:
        json.dump(user, f)
    try:
        rpc("claude_hooks_install", {})
        check("install refused without consent", False)
    except RuntimeError:
        check("install refused without consent", True)
    rpc("claude_hooks_install", {"consent": True})
    with open(SETTINGS) as f:
        installed = json.load(f)
    backups = [n for n in os.listdir(SETTINGS_DIR) if n.startswith("settings.json.agentdock-backup-")]
    check("install keeps user keys and hooks", installed.get("agentdockTestKey") == "keep-me"
          and "echo user-hook" in json.dumps(installed["hooks"]), "")
    check("install made a backup", len(backups) >= 1, ",".join(backups))
    check("hooks point at agentdock", "hook claude" in json.dumps(installed["hooks"]))

    # 1) Real session with a sub-agent and a Bash tool call.
    code, out = claude("Use the Agent tool to launch exactly one general-purpose subagent whose only task is "
                       "to run the shell command `ls` in the current directory and report the file names. "
                       "After it returns, reply with exactly the word: done")
    csid = out.get("session_id")
    check("claude run 1 exit 0", code == 0 and csid, f"code={code} {str(out)[:200] if code else ''}")
    sid = f"claude-{csid}"
    s = wait(lambda: (lambda x: x if x and not x["live"] else None)(session(sid)))
    check("observed session ended COMPLETED", s and s["state"] == "COMPLETED", s and s["state"])
    check("session attributed to project", s and s["project_id"] == pid, s and s["project_id"])
    subs = s["subagents"] if s else []
    check("sub-agent recorded under parent", len(subs) >= 1, json.dumps(subs)[:300])
    check("no sub-agent left RUNNING", all(x["state"] != "RUNNING" for x in subs), [x["state"] for x in subs])
    evs = events(session_id=sid)
    tys = [e["event_type"] for e in evs]
    for t in ["session.started", "session.waiting_input", "task.started", "agent.tool.started",
              "agent.subagent.started", "agent.subagent.stopped", "agent.tool.completed", "session.completed"]:
        check(f"event {t}", t in tys)
    check("all events carry the project id", evs and all(e["project_id"] == pid for e in evs),
          {e["project_id"] for e in evs})
    proj_evs = events(project_id=pid)
    check("project log contains the session", {e["session_id"] for e in proj_evs} == {sid}, len(proj_evs))
    tool_calls_1 = s["tool_calls"] if s else None

    # 2) Resume: new lifecycle, per-run metadata reset.
    code, out = claude("Reply with exactly the word: again", "--resume", csid)
    check("claude resume exit 0", code == 0, f"code={code}")
    s2 = wait(lambda: (lambda x: x if x and not x["live"] and x.get("lifecycle_started_at") else None)(session(sid)))
    check("resume started a new lifecycle", s2 and s2.get("lifecycle_started_at"), s2 and s2.get("lifecycle_started_at"))
    check("resume cleared previous sub-agents", s2 is not None and s2["subagents"] == [], s2 and s2["subagents"])
    check("resume ended COMPLETED", s2 and s2["state"] == "COMPLETED", s2 and s2["state"])
    print("tool_calls run1/resume:", tool_calls_1, s2 and s2["tool_calls"])

    # 3) Supervisor killed while Claude runs; restarted; the next hook reconnects.
    proc = subprocess.Popen(["claude", "-p", "Run the shell command `sleep 25` with the Bash tool, then run `ls`, "
                             "then reply with exactly the word: finished", "--settings", SETTINGS,
                             "--output-format", "json", "--allowedTools", "Bash(ls:*)", "Bash(sleep:*)"],
                            cwd=PROJ, env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                            stdin=subprocess.DEVNULL)

    def running_claude():
        for x in rpc("list_sessions"):
            if x["id"].startswith("claude-") and x["id"] != sid and x["live"]:
                return x
        return None
    live = wait(running_claude, 60)
    check("long session observed live", live is not None)
    rsid = live["id"] if live else None
    wait(lambda: any(e["event_type"] == "agent.tool.started" for e in events(session_id=rsid)) if rsid else True, 60)
    sup.kill()
    sup.wait()
    sup = start_supervisor()
    s3 = session(rsid) if rsid else None
    check("after restart: DISCONNECTED, not live", s3 and s3["state"] == "DISCONNECTED" and not s3["live"],
          s3 and (s3["state"], s3["live"]))
    re = wait(lambda: (lambda x: x if x and x["live"] and x["state"] != "DISCONNECTED" else None)(session(rsid)), 90)
    check("next hook reconnected the session (live again)", re is not None,
          re and (re["state"], re["live"]))
    if re:
        cnt = rpc("app_info")
    out3, err3 = proc.communicate(timeout=300)
    s4 = wait(lambda: (lambda x: x if x and not x["live"] else None)(session(rsid)), 30)
    check("reconnected session ended COMPLETED", s4 and s4["state"] == "COMPLETED", s4 and s4["state"])

    # 4) Uninstall restores the user's settings.
    rpc("claude_hooks_uninstall", {})
    with open(SETTINGS) as f:
        after = json.load(f)
    check("uninstall removes agentdock hooks only", "hook claude" not in json.dumps(after)
          and after.get("agentdockTestKey") == "keep-me" and "echo user-hook" in json.dumps(after), json.dumps(after)[:200])
    rpc("shutdown", {"stop_sessions": True})
    return sid


def run_codex():
    sup = start_supervisor()
    pid = setup_project()

    def managed(cmd):
        s = rpc("create_session", {"spec": {"shell": {"type": "posix"}, "command": cmd, "cwd": PROJ,
                                            "project_id": pid, "adapter": "codex_jsonl"}})
        done = wait(lambda: (lambda x: x if not x["live"] else None)(session(s["id"])), 300)
        return done, [e for e in reversed(events(session_id=s["id"]))]

    done, evs = managed("codex exec --json --skip-git-repo-check -s workspace-write "
                        "'Create a file named created.txt containing the single word hi. Do nothing else.' < /dev/null")
    tys = [e["event_type"] for e in evs]
    print("codex write run:", tys)
    check("codex session COMPLETED", done and done["state"] == "COMPLETED", done and (done["state"], done["state_reason"]))
    check("file really created", os.path.isfile(os.path.join(PROJ, "created.txt")))
    for t in ["agent.started", "task.started", "task.completed", "process.exited"]:
        check(f"codex event {t}", t in tys)
    check("codex adapter errors 0", done and done["adapter_errors"] == 0, done and done["adapter_errors"])
    check("codex events attributed to project", all(e["project_id"] == pid for e in evs))
    with open(os.path.join(WORK, "codex-write.json"), "w") as f:
        json.dump(evs, f, ensure_ascii=False, indent=1)

    done, evs = managed("codex exec --json --skip-git-repo-check -s workspace-write "
                        "'Append a second line containing the word world to a.txt. Use your apply_patch "
                        "file editing tool, not a shell command. Do nothing else.' < /dev/null")
    print("codex patch run:", [e["event_type"] for e in evs])
    with open(os.path.join(PROJ, "a.txt")) as f:
        content = f.read()
    check("codex patch run COMPLETED", done and done["state"] == "COMPLETED", done and done["state"])
    check("a.txt really edited", "world" in content, repr(content))
    fc = [e for e in evs if str(e["payload"].get("summary", "")).startswith("file_change")]
    check("file_change event", fc, [e["payload"].get("summary") for e in fc])
    with open(os.path.join(WORK, "codex-patch.json"), "w") as f:
        json.dump(evs, f, ensure_ascii=False, indent=1)

    done, evs = managed("codex exec --json --skip-git-repo-check -m no-such-model-xyz 'hi' < /dev/null")
    tys = [e["event_type"] for e in evs]
    print("codex error run:", tys, done and (done["state"], done["state_reason"], done["exit_code"]))
    check("codex failure shown as FAILED", done and done["state"] == "FAILED", done and done["state"])
    check("codex failure event", "task.failed" in tys or "agent.error" in tys, tys)
    with open(os.path.join(WORK, "codex-error.json"), "w") as f:
        json.dump(evs, f, ensure_ascii=False, indent=1)
    rpc("shutdown", {"stop_sessions": True})


if __name__ == "__main__":
    os.makedirs(WORK, exist_ok=True)
    try:
        run_claude() if WHAT == "claude" else run_codex()
    finally:
        info = runtime()
        if info:
            try:
                rpc("shutdown", {"stop_sessions": True}, timeout=10)
            except Exception:
                pass
    fails = [r for r in RESULTS if not r[1]]
    print(f"\n{len(RESULTS) - len(fails)}/{len(RESULTS)} PASS")
    sys.exit(1 if fails else 0)
