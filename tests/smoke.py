"""Short end-to-end laboratory test, intended for disposable CI runners."""
import json
import pathlib
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:7878"
HEADERS = {"Origin": BASE, "X-MOD-Lab": "1", "Content-Type": "application/json"}

def get(path):
    with urllib.request.urlopen(BASE + path, timeout=3) as response:
        return response.read()

def command(obj, expected=200, headers=HEADERS):
    req = urllib.request.Request(BASE + "/api/command", data=json.dumps(obj).encode(), headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=10) as response:
            assert response.status == expected
            return json.load(response)
    except urllib.error.HTTPError as error:
        assert error.code == expected, (error.code, error.read())
        return json.load(error)

def start(executable, data):
    p = subprocess.Popen([str(pathlib.Path(executable).resolve()), "--data", data], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    for _ in range(100):
        if p.poll() is not None:
            raise RuntimeError(p.communicate()[0].decode(errors="replace"))
        try:
            return p, json.loads(get("/api/state"))
        except (OSError, urllib.error.URLError):
            time.sleep(.1)
    p.kill()
    raise RuntimeError("laboratory did not start")

def stop(p):
    if p.poll() is None:
        p.kill()
    p.communicate(timeout=10)

with tempfile.TemporaryDirectory() as directory:
    p, state = start(sys.argv[1], directory)
    try:
        assert state["tick"] == 0 and not state["running"]
        assert len(state["nodes"]) == 400
        assert state["stats"]["from_tick"] == 0
        assert json.loads(get("/api/archives")) == []
        command({"cmd": "auto_offspring", "enabled": True, "penalize": False})
        command({"cmd": "renewable", "enabled": True})
        assert b"MOD-2026" in get("/")
        assert b"function render" in get("/app.js")
        assert b".panel" in get("/style.css")
        command({"cmd": "run"}, 403, {**HEADERS, "Origin": "https://example.com"})
        command({"cmd": "speed", "value": 201}, 409)
        assert command({"cmd": "step"})["tick"] == 1
        state = command({"cmd": "tile", "x": 1, "y": 1, "tile": {"Food": 500}})
        assert state["tiles"][25] == {"Food": 500}
        assert not command({"cmd": "learning", "enabled": False})["learning"]
        command({"cmd": "speed", "value": 20})
        assert command({"cmd": "run"})["running"]
        time.sleep(.35)
        paused = command({"cmd": "pause"})
        assert paused["tick"] > 1 and not paused["running"]
        time.sleep(.2)
        assert json.loads(get("/api/state"))["tick"] == paused["tick"]
        saved = command({"cmd": "shutdown"})
        assert not saved["dirty"]
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
    p, restored = start(sys.argv[1], directory)
    try:
        for key in ["tick", "nodes", "edges", "tiles", "position", "vitals", "learning", "history", "events", "last", "stats", "auto_offspring", "auto_penalty", "renewable"]:
            assert restored[key] == saved[key], key
        assert not restored["running"]
        command({"cmd": "shutdown"})
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
with tempfile.TemporaryDirectory() as directory:
    p, state = start(sys.argv[1], directory)
    try:
        command({"cmd": "auto_offspring", "enabled": True, "penalize": True})
        command({"cmd": "speed", "value": 200})
        command({"cmd": "run"})
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            state = json.loads(get("/api/state"))
            if state["generation"] >= 1:
                break
            time.sleep(.15)
        assert state["generation"] >= 1 and state["running"]
        rows = json.loads(get("/api/archives"))
        assert rows
        archived = json.loads(get("/api/archive/" + rows[-1]["id"]))
        assert archived["archived"] and not archived["running"]
        assert archived["tick"] == 228 and archived["vitals"]["health"] == 0
        assert archived["stats"]["moves"] == 1
        assert json.loads(get("/api/state"))["generation"] >= 1
        command({"cmd": "shutdown"})
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
with tempfile.TemporaryDirectory() as directory:
    p, state = start(sys.argv[1], directory)
    try:
        old = command({"cmd": "step"})
        command({"cmd": "archive"})
        expanded = command({"cmd": "expand", "total": 800, "max_edges": 4000})
        assert expanded["tick"] == old["tick"]
        assert expanded["nodes"][:400] == old["nodes"]
        assert expanded["edges"] == old["edges"]
        fresh = command({"cmd": "restart", "models": 400, "reserve": 600, "max_edges": 6000, "seed": 42})
        assert fresh["experiment"] == 1 and fresh["generation"] == 0 and fresh["tick"] == 0
        assert len(fresh["nodes"]) == 1000 and len(fresh["edges"]) == 1473
        assert not fresh["running"] and fresh["parent"] is None
        rows = json.loads(get("/api/archives"))
        assert len(rows) == 2 and all(r["manual"] for r in rows)
        for row in rows:
            archived = json.loads(get("/api/archive/" + row["id"]))
            assert archived["tick"] == old["tick"]
            assert archived["archived"] and archived["vitals"]["health"] > 0
        command({"cmd": "shutdown"})
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
with tempfile.TemporaryDirectory() as directory:
    p, state = start(sys.argv[1], directory)
    try:
        assert not state["planning"] and state["planner"] is None
        enabled = command({"cmd": "planning", "enabled": True})
        assert enabled["planning"] and all(t is None for t in enabled["planner"]["memory"])
        stepped = command({"cmd": "step"})
        assert stepped["planner"]["plan"]["intention"] == "East"
        assert sum(t is not None for t in stepped["planner"]["memory"]) == 5
        assert stepped["decisions"][-1]["intention"] == "East"
        saved = command({"cmd": "shutdown"})
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
    p, restored = start(sys.argv[1], directory)
    try:
        assert restored["planner"] == saved["planner"]
        assert restored["decisions"] == saved["decisions"]
        assert restored["planning"] and not restored["running"]
        command({"cmd": "shutdown"})
        assert p.wait(timeout=10) == 0
    finally:
        stop(p)
print("HTTP smoke test passed")
