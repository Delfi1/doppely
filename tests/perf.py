"""Stage 3.8 measurements: runs the server and clients of one kit with `--perf` and records
timing, CPU and memory. Not part of Build.bat; nothing here is a pass/fail test.

    py -3 -I -B tests/perf.py KIT_DIR OUT.json idle|headless4|headless8|window1|window2 [--seed N] [--blocks]

--blocks draws the stage 3.7 scene (one entity per block) instead of merged batches.

KIT_DIR holds server.exe, client.exe, ui/ and assets/. Needs a free UDP 127.0.0.1:5000.
Every process started here is closed at the end; nothing else is touched.
"""

import json
import os
import platform
import queue
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

import psutil

ADDR = "127.0.0.1:5000"
SEED = "716578730570696810"
# Seconds per phase. Window phases are longer: the first PERF lines after a scene are warm-up.
PHASE = {"idle": 30, "headless": 30, "window": 70}
WARMUP_S = 15


class Proc:
    def __init__(self, kit, name, binary, *args):
        self.name = name
        self.lines = []
        self.events = queue.Queue()
        self.started = time.monotonic()
        self.proc = subprocess.Popen(
            [str(kit / (binary + ".exe")), *args], cwd=kit,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.PIPE,
            env={**os.environ, "NO_COLOR": "1"}, text=True, encoding="utf8", errors="replace")
        self.ps = psutil.Process(self.proc.pid)
        self.ps.cpu_percent(None)
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            line = line.rstrip()
            stamp = time.monotonic()
            self.lines.append((stamp, line))
            self.events.put((stamp, line))

    def wait_for(self, predicate, seconds, what):
        deadline = time.monotonic() + seconds
        for stamp, line in list(self.lines):
            if predicate(line):
                return stamp, line
        while time.monotonic() < deadline:
            try:
                stamp, line = self.events.get(timeout=0.2)
            except queue.Empty:
                if self.proc.poll() is not None:
                    break
                continue
            if predicate(line):
                return stamp, line
        raise RuntimeError(f"{self.name}: no {what} within {seconds} s")

    def send(self, text):
        print(text, file=self.proc.stdin, flush=True)

    def close(self):
        if self.proc.poll() is None:
            try:
                self.send("exit" if self.name == "server" else "leave")
                self.proc.wait(timeout=3)
            except Exception:
                pass
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=10)


def perf_fields(line):
    """`PERF role k=v ...` -> dict with numbers."""
    parts = line.split()
    out = {"role": parts[1]}
    for part in parts[2:]:
        key, _, value = part.partition("=")
        try:
            out[key] = float(value)
        except ValueError:
            out[key] = value
    return out


def gpu_memory_mb():
    try:
        text = subprocess.run(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
            capture_output=True, text=True, timeout=5).stdout
        return float(text.strip().splitlines()[0])
    except Exception:
        return None


class Sampler:
    """Once a second: CPU (100 = one core) and memory of every process, GPU memory in use."""

    def __init__(self, procs):
        self.procs = procs
        self.samples = []
        self.stop = threading.Event()
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while not self.stop.wait(1.0):
            row = {"t": time.monotonic(), "gpu_mb": gpu_memory_mb(), "procs": {}}
            for p in list(self.procs):
                try:
                    row["procs"][p.name] = {
                        "cpu": p.ps.cpu_percent(None),
                        "rss_mb": p.ps.memory_info().rss / 2**20,
                    }
                except psutil.Error:
                    pass
            self.samples.append(row)


def summarize(samples, start, end):
    rows = [r for r in samples if start <= r["t"] <= end]
    out = {}
    for name in sorted({n for r in rows for n in r["procs"]}):
        cpu = [r["procs"][name]["cpu"] for r in rows if name in r["procs"]]
        rss = [r["procs"][name]["rss_mb"] for r in rows if name in r["procs"]]
        out[name] = {"cpu_mean": sum(cpu) / len(cpu), "cpu_max": max(cpu), "rss_max_mb": max(rss)}
    gpu = [r["gpu_mb"] for r in rows if r["gpu_mb"] is not None]
    if gpu:
        out["gpu_used_mb_max"] = max(gpu)
    return out


def perf_lines(proc, start, end, warm=False):
    out = []
    for stamp, line in proc.lines:
        if start <= stamp <= end and line.startswith("PERF "):
            fields = perf_fields(line)
            if warm and fields.get("since_scene_s", 0) < WARMUP_S:
                continue
            out.append(fields)
    return out


def port_free():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.bind(("127.0.0.1", 5000))
        return True
    except OSError:
        return False
    finally:
        s.close()


def snap_ready(line):
    if not line.startswith("SNAP "):
        return False
    data = json.loads(line[5:])
    return data.get("map", {}).get("status") == "ready"


def run(kit, scenario, seed, blocks):
    procs = []
    result = {"scenario": scenario, "seed": seed, "scene": "blocks" if blocks else "merged"}
    server = Proc(kit, "server", "server", "--loopback", "--report", "--dev", "--perf", "--seed", seed)
    procs.append(server)
    sampler = Sampler(procs)
    try:
        stamp, line = server.wait_for(lambda l: l.startswith("MAP "), 60, "map")
        report = json.loads(line[4:])
        result["map_digest"] = report["digest"]
        # Upper bound of the postcard payload (MapHeader::max_encoded_len and the same rule for
        # chunks: generation 5 + index 3 + length 2 + cells). UDP and replication overhead excluded.
        layout = len(report["layout"]) // 2
        cells = [len(c["cells"]) for c in report["chunks"]]
        result["map_payload_bytes_max"] = {
            "header": 61 + layout, "chunks": sum(10 + n for n in cells), "chunk_count": len(cells),
            "physics_colliders": (report.get("physics") or {}).get("colliders"),
        }
        for _, l in server.lines:
            if "elapsed_ms=" in l and ("Map generated" in l or "World built" in l or "Physics built" in l):
                result.setdefault("server_build", []).append(l.split("INFO ")[-1])
        if scenario == "idle":
            t0 = time.monotonic()
            time.sleep(PHASE["idle"])
            t1 = time.monotonic()
            result["idle"] = {"perf": perf_lines(server, t0, t1), "procs": summarize(sampler.samples, t0, t1)}
            return result

        windows = int(scenario[-1]) if scenario.startswith("window") else 0
        total = int(scenario[len("headless"):]) if scenario.startswith("headless") else 4
        geometry = {1: ["1920x1080+0+0"], 2: ["1360x768+0+0", "1360x768+560+312"]}
        clients = []
        for i in range(total):
            if i < windows:
                args = ["--report", "--perf", "--connect", ADDR, "--window", geometry[windows][i]]
                if blocks:
                    args.append("--perf-blocks")
                p = Proc(kit, f"window-{i + 1}", "client", *args)
            else:
                p = Proc(kit, f"bot-{i + 1}", "client", "--headless", ADDR)
            procs.append(p)
            clients.append(p)
            # One by one, like the launcher: the first client becomes host.
            p.wait_for(snap_ready, 120, "assembled map")
        last_join = clients[-1].started
        ready = [c.wait_for(snap_ready, 120, "assembled map")[0] for c in clients]
        result["map_ready_after_last_join_s"] = max(ready) - last_join
        for c in clients:
            for _, l in c.lines:
                if "Map assembled" in l or "Scene built" in l:
                    result.setdefault("client_build", []).append(f"{c.name}: {l.split('INFO ')[-1]}")
        length = PHASE["window" if windows else "headless"]
        phases = {}
        for phase in ("lobby", "day"):
            if phase == "day":
                server.send("start")
                server.wait_for(lambda l: "Game session started" in l, 30, "match start")
            t0 = time.monotonic()
            time.sleep(length)
            t1 = time.monotonic()
            phases[phase] = {
                "server_perf": perf_lines(server, t0, t1),
                "window_perf": {c.name: perf_lines(c, t0, t1, warm=True) for c in clients[:windows]},
                "procs": summarize(sampler.samples, t0, t1),
            }
        result["phases"] = phases
        return result
    finally:
        sampler.stop.set()
        for p in reversed(procs):
            p.close()


def main():
    kit, out, scenario = Path(sys.argv[1]).resolve(), Path(sys.argv[2]), sys.argv[3]
    seed = sys.argv[sys.argv.index("--seed") + 1] if "--seed" in sys.argv else SEED
    if not port_free():
        sys.exit("UDP 127.0.0.1:5000 is busy; nothing started")
    meta = {
        "when": time.strftime("%Y-%m-%d %H:%M:%S"),
        "kit": str(kit),
        "build": json.loads((kit / "build.json").read_text()) if (kit / "build.json").is_file() else None,
        "cpu": platform.processor(), "cores": psutil.cpu_count(logical=False),
        "threads": psutil.cpu_count(), "ram_gb": round(psutil.virtual_memory().total / 2**30, 1),
        "gpu_idle_mb": gpu_memory_mb(),
        "exe_bytes": {n: (kit / f"{n}.exe").stat().st_size for n in ("client", "server")},
    }
    result = run(kit, scenario, seed, "--blocks" in sys.argv)
    out.parent.mkdir(parents=True, exist_ok=True)
    old = json.loads(out.read_text()) if out.is_file() else []
    old.append({"meta": meta, **result})
    out.write_text(json.dumps(old, indent=1), encoding="utf-8")
    print(json.dumps(result, indent=1)[:4000])


if __name__ == "__main__":
    main()
