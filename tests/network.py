"""Run via Build.bat network or use --installed for the active local kit."""
import argparse
from contextlib import contextmanager, nullcontext
import hashlib
import json
import math
import os
from pathlib import Path
import queue
import re
import shutil
import socket
import struct
import subprocess
import uuid
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT.parent / "cache"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", CACHE / "target/main"))
ADDR = "127.0.0.1:5000"


class Peer:
    def __init__(self, kit, binary, *args):
        self.name = binary
        self.lines = queue.Queue()
        self.pending = []
        self.window = binary == 'client' and '--report' in args
        # Stage 4: position lines (CHARS from the server, BODY from clients) by tick.
        self.bodies = {}
        # When the last of them came, and after which ticks a process was silent for 0.2 s.
        self.heard = None
        self.stalls = []
        # Stage 5: WORK lines, the tasks of one player (client) or of everybody (server).
        self.works = []
        # Stage 7: LOOK lines, what tells the bodies apart for this client, and everything it said.
        self.looks = []
        self.said = []
        # Stage 6: DAY lines, what everybody knows of the day, with the time they came at.
        self.days = []
        # Stage 8: THINGS lines, how many items and machines this client is shown.
        self.things = 0
        self.proc = subprocess.Popen([str(kit / (binary + ".exe")), *args], cwd=kit,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.PIPE,
            env={**os.environ, "NO_COLOR": "1"}, text=True, encoding="utf8", errors="replace")
        self.surplus = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            self.said.append(line.rstrip())
            if line.startswith("LOOK {"):
                self.looks.append(json.loads(line[5:])["bodies"])
                continue
            if line.startswith(("CHARS {", "BODY {")):
                data = json.loads(line[line.index("{"):])
                self.bodies[data["tick"]] = data
                now = time.monotonic()
                if self.heard and now - self.heard > 0.2:
                    self.stalls.append((data["tick"], round(now - self.heard, 2)))
                self.heard = now
                continue
            if line.startswith("WORK {"):
                self.works.append(json.loads(line[5:]))
                continue
            if line.startswith("DAY {"):
                self.days.append((time.monotonic(), json.loads(line[4:])))
                continue
            if line.startswith("THINGS "):
                self.things = int(line[7:])
                continue
            if "Too many inputs at once" in line:
                # One warning per connection and thousand: see characters.rs.
                self.surplus += 1
            self.lines.put(line.rstrip())
        self.lines.put(None)

    def send(self, text):
        print(text, file=self.proc.stdin, flush=True)

    def until(self, match, description, seconds=20):
        for i, old in enumerate(self.pending):
            result = match(old)
            if result:
                self.pending.pop(i)
                return result
        deadline = time.monotonic() + (120 if self.window else seconds)
        recent = []
        while time.monotonic() < deadline:
            try:
                line = self.lines.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                break
            if line is None:
                break
            result = match(line)
            if result:
                return result
            if line.startswith(("RESULT ", "CLOSED ")):
                raise AssertionError(f"unexpected reply: {line}, expected {description}")
            if line.startswith(("SNAP ", "MAP ")):
                self.pending.append(line)
            else:
                recent = (recent + [line[:250]])[-8:]
        raise RuntimeError(f"{self.name}: missing {description}, status={self.proc.poll()}, {recent}")

    def expect(self, token):
        return self.until(lambda line: token in line, token)

    def snapshot(self, n, game=False, over=False, day=4, seconds=20):
        state = "Ended" if over else {"InGame": {"day": day}} if game else "Lobby"

        def match(line):
            if not line.startswith("SNAP "):
                return None
            data = json.loads(line[5:])
            if data["players"] != n or data["state"] != state:
                return None
            if over and n and data["host"] is None:
                # Stage 8: after the day somebody has to be able to begin the next match.
                return None
            status = data["map"]["status"]
            if status == "error":
                raise AssertionError(f"{self.name}: map assembly failed: {data['map'].get('error')}")
            if not data["ready"] or status != "ready" or (game and not self.window and not data.get("role")):
                return None
            chunks = data["chunks"]
            if len(chunks) < 16:
                return None
            assert [c["index"] for c in chunks] == list(range(16))
            assert all(len(c["cells"]) == 256 for c in chunks)
            if self.window:
                # Stage 3.7: a window shows the scene of exactly this map (the picture itself is checked by eye).
                scene = data.get("scene") or {}
                if scene.get("generation") != data["map"]["generation"] or scene.get("items", 0) <= 0:
                    return None
            return data
        snap = self.until(match, f"{n} players, game={game}, day={day}, over={over}, assembled map", seconds)
        self.pending = [line for line in self.pending if not line.startswith("SNAP ")]
        return snap

    def last(self):
        ticks = list(self.bodies)
        return self.bodies[ticks[-1]] if ticks else None

    def stop(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=5)


def private_scratch(parent, prefix):
    # Inherit cache ACLs instead of Python 3.13+ restrictive mkdtemp permissions on Windows.
    folder = Path(parent) / (prefix + uuid.uuid4().hex)
    folder.mkdir()
    return str(folder)


@contextmanager
def scratch(parent):
    """A temporary folder. Just-exited executables can stay locked for a moment (antivirus scan)."""
    folder = private_scratch(parent, "network-")
    try:
        yield folder
    finally:
        for attempt in range(40):
            try:
                shutil.rmtree(folder)
                break
            except PermissionError:
                if attempt == 39:
                    raise
                time.sleep(0.5)


def check_digest(report):
    """Recomputes the map digest from the server's report, independently of the Rust code."""
    chunks = report["chunks"]
    assert [c["index"] for c in chunks] == list(range(16))
    assert all(len(c["cells"]) == 256 and c["generation"] == report["generation"] for c in chunks)
    data = struct.pack("<HBBH", report["schema"], 64, 16, 16)
    data += b"".join(bytes(c["cells"]) for c in chunks)
    data += bytes.fromhex(report["layout"])
    assert hashlib.sha256(data).hexdigest() == report["digest"], "map digest mismatch"


def check_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("127.0.0.1", 5000))


def package(kit):
    for binary in ("server.exe", "client.exe"):
        shutil.copy2(TARGET / args.profile / binary, kit)
    for folder in ("assets", "ui/dist"):
        shutil.copytree(ROOT / folder, kit / folder)


def passed(name):
    print(json.dumps({"case": name, "result": "PASS"}), flush=True)


def distance(a, b):
    return sum((x - y) ** 2 for x, y in zip(a, b)) ** 0.5


def to_path(point, path):
    """Distance from a point to a polyline."""
    best = min(distance(point, p) for p in path)
    for a, b in zip(path, path[1:]):
        length = distance(a, b)
        if length > 1e-6:
            t = sum((p - x) * (y - x) for p, x, y in zip(point, a, b)) / length ** 2
            if 0 < t < 1:
                best = min(best, distance(point, [x + (y - x) * t for x, y in zip(a, b)]))
    return best


def read_episode(path):
    """Steps of a recorded match (src/server/npc/demo.rs), read independently of the Rust code."""
    with open(path, "rb") as file:
        header = json.loads(file.readline())
        data = file.read()
    assert header["schema"] == 5 and header["step_ticks"] == 6, header
    intent = "4fB"
    layout = struct.Struct("<IBB" + f"{header['features']}f" + intent + "2f" + intent * 6 + "2fB")
    assert len(data) % layout.size == 0, "half a step in a closed file"
    steps = []
    for values in layout.iter_unpack(data):
        rest = values[3 + header["features"]:]
        steps.append({"tick": values[0], "body": values[1], "real": values[2],
                      "features": values[3:3 + header["features"]], "previous": rest[:5],
                      "applied": [rest[7 + 5 * i:12 + 5 * i] for i in range(6)]})
    return header, steps


def wait(check, description, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.05)
    raise RuntimeError("timeout: " + description)


class Run:
    def __init__(self, kit, link=None):
        self.kit = kit
        # Stage 4: simulated network on the receiving side of every process.
        self.link = ["--link", link] if link else []
        # How many ticks late other players may be shown.
        self.window = 45 if link else 20
        self.peers = []
        self.active = []
        self.roles = {}
        self.ids = {}
        self.turn = 0
        self.host_left = False
        self.over = False
        # Stage 8: in Model mode there is one body more, which belongs to nobody.
        self.mode = "Human"
        self.ai = 0
        # Every player there has been, and where the output of the present match begins.
        self.known = set()
        self.marks = {}
        # Stage 9: the day of the week that is played, and who came out of the capsule.
        self.today = 4
        self.chosen = None
        # The one who was chosen has just disappeared: nobody is the doppelganger until tomorrow.
        self.vacant = False
        # Stage 10: hit by the serum; they only look on until the lobby.
        self.out = set()

    def launch(self, binary, *args):
        peer = Peer(self.kit, binary, *args, *self.link)
        self.peers.append(peer)
        return peer

    def start(self, dev, *extra, week=False):
        check_port()
        flags = ["--loopback", "--report", *extra, *([] if week else ["--one-day"])]
        if dev:
            flags.append("--dev")
        self.server = self.launch("server", *flags)
        self.published()

    def published(self):
        """The next map of the server."""
        self.server.expect("Map generated: 12 rooms, seed=")
        report = self.server.until(lambda line: json.loads(line[4:]) if line.startswith("MAP ") else None, "server map")
        self.map = report["chunks"]
        self.report = report
        check_digest(report)
        world = report["world"]
        assert world["spawns"] == 16 and world["stations"] == 38 and world["furniture"] >= 30 and world["walls"] > 0 and world["slabs"] > 0, world
        # Stage 3.6: one static collider per slab and solid piece, server only. Stage 5: 24 of
        # the workplaces are solid, the others are marks on the floor; furniture always is.
        physics = report["physics"]
        assert physics["colliders"] == world["slabs"] + world["walls"] + 24 + world["furniture"], (physics, world)
        assert len(physics["digest"]) == 64, physics
        passed(f"kit: generated 12 rooms, map generation {report['generation']}, digest checked independently, world {world['digest'][:16]}, {physics['colliders']} colliders")

    def verify(self, game=False, seconds=20):
        views = [p.snapshot(len(self.active), game, self.over, self.today, seconds) for p in self.active]
        ids = [v["me"] for v in views]
        assert len(ids) == len(set(ids))
        for peer, view in zip(self.active, views):
            assert view["ids"] == ids and view["host"] == (None if self.host_left and not self.over else ids[0])
            assert view["mode"] == self.mode and view["chunks"] == self.map
            assert view["server_map"] == "ready"
            for key in ("generation", "digest", "layout"):
                assert view["map"][key] == self.report[key], (key, view["map"][key], self.report[key])
            # Stage 3.5: each client builds the same world (walls, doors, spawn points) itself.
            assert view["map"]["world"] == self.report["world"], (view["map"]["world"], self.report["world"])
            if peer.window:
                assert "role" not in view
            if not game:
                assert view.get("role") is None
            elif not peer.window:
                assert view["role"] in (("Observer",) if peer in self.out else ("Employee", "Doppelganger")), view["role"]
                assert self.roles.setdefault(peer, view["role"]) == view["role"]
            assert not ({"roles", "observer", "assignments"} & view.keys())
        if game and not any(p.window for p in self.peers):
            assert list(self.roles.values()).count("Doppelganger") == (1 - self.ai if self.today > 2 and not self.vacant else 0), self.roles
        passed(f"{len(ids)} clients: same roster, host, assembled map (16x256 cells, layout, digest), world, " + (f"day {self.today} over" if self.over else f"day {self.today}" if game else "lobby"))
        self.ids = dict(zip(self.active, ids))
        self.known |= set(ids)

    def join(self, window=False):
        if window:
            print("Use Connect in the new window (127.0.0.1:5000).", flush=True)
        flags = ["--report"] if window else ["--headless", ADDR]
        self.active.append(self.launch("client", *flags))
        self.verify()

    def refused(self, reason):
        peer = self.launch("client", "--headless", ADDR)
        peer.expect("CLOSED " + reason)
        assert peer.proc.wait(timeout=8) == 0
        passed("admission refused: " + reason)

    def leave(self, index=-1, game=False, abrupt=False):
        if index == 0 and game:
            self.host_left = True
        peer = self.active.pop(index)
        if abrupt:
            peer.stop()
        else:
            if peer.window:
                print("Click Leave in the second window.", flush=True)
            else:
                peer.send("leave")
                peer.expect("CLOSED")
                assert peer.proc.wait(timeout=8) == 0
        # A connection that fell silent is given up after 15 s.
        self.verify(game, 40 if abrupt else 20)
        passed("lost peer" if abrupt else "clean leave")

    def request(self, index, action, result):
        peer = self.active[index]
        peer.send(action)
        peer.expect("RESULT " + result)
        passed(f"client {index+1} {action}: {result}")

    def console(self, expected):
        self.server.send("start")
        self.server.expect(expected)
        passed("console: " + expected)

    def characters(self, label):
        """Everybody has one body, and every client sees them all."""
        expected = len(self.active) + self.ai - len(self.out)

        def ready():
            server = self.server.last()
            if len(server["players"] if server else []) != expected:
                return False
            for peer in self.active:
                view = peer.last() or {"me": None, "others": []}
                own = peer not in self.out
                if (view["me"] is not None) != own or len(view["others"]) != expected - own:
                    return False
            return True
        wait(ready, f"{expected} characters everywhere ({label})")
        passed(f"{label}: {expected} characters on the server and in {len(self.active)} clients")

    def settle(self, tolerance=0.02, label="standing"):
        """Everybody stands: own, seen and server positions and looks agree."""
        server = {p["id"]: p for p in self.server.last()["players"]}
        for peer in self.active:
            view = peer.last()
            own = server.get(self.ids[peer])
            assert (own is None) == (view["me"] is None), (own, view["me"])
            if own:
                assert distance(own["at"], view["me"]["at"]) < tolerance, (own, view["me"])
            seen = list(view["others"])
            for id, body in server.items():
                if own and id == own["id"]:
                    continue
                nearest = min(seen, key=lambda other: distance(other["at"], body["at"]))
                assert distance(nearest["at"], body["at"]) < tolerance, (body, nearest, "seen by", self.ids[peer], peer.stalls[-3:], [round(d["players"][[q["id"] for q in d["players"]].index(body["id"])]["at"][0], 2) for d in list(self.server.bodies.values())[-40:]])
                turn = distance(nearest["look"], body["look"])
                assert min(turn, abs(turn - 6.2832)) < 0.03, (body, nearest)
                seen.remove(nearest)
            assert not seen
        passed(f"{label}: own, seen and server positions agree within {tolerance} m")

    def walk(self, label, prediction):
        """Everybody goes to another room; `prediction` bounds how far the own body may be off."""
        rooms = [r for r in range(2, 14)]
        walkers = list(self.active)
        goals = {}
        for i, peer in enumerate(walkers):
            for room in rooms[(self.turn + i) % 12:] + rooms[:(self.turn + i) % 12]:
                peer.send(f"{'run' if i % 2 else 'walk'} {room}")
                if peer.until(lambda l: l if l.startswith("SCRIPT ") else None, "script answer").startswith("SCRIPT ok"):
                    goals[peer] = room
                    break
        self.turn += 5
        begun = {p: p.last() for p in self.active}
        first = min(b["tick"] for b in begun.values())
        for peer in walkers:
            peer.until(lambda l: "ARRIVED" in l, "arrival", 60)
        time.sleep(1.5)
        # One moment for everybody: the peers go on reporting while this is computed.
        server = {t: {p["id"]: p for p in d["players"]} for t, d in list(self.server.bodies.items()) if t >= first - 60}
        last = max(server)
        views = {p: {t: v for t, v in list(p.bodies.items()) if first <= t <= last} for p in self.active}
        errors, strays, late, steps = [], [], [], []
        for peer in self.active:
            own = self.ids[peer]
            paths = [[frame[id]["at"] for frame in server.values() if id in frame]
                     for id in next(iter(server.values())) if id != own]
            paths_at = {id: {t: frame[id]["at"] for t, frame in server.items() if id in frame}
                        for id in next(iter(server.values())) if id != own}
            previous = None
            for tick, view in sorted(views[peer].items()):
                # Others are shown a little late. Each must be where one body really was within
                # the last moments, and between two samples nobody jumps.
                for other in view["others"]:
                    late.append(min((to_path(other["at"], near) for path in paths_at.values()
                                     if (near := [at for t, at in path.items() if tick - self.window <= t <= tick + 6])),
                                    default=float("inf")))
                    if previous and tick - previous[0] <= 12:
                        steps.append(min(distance(other["at"], was["at"]) for was in previous[1]) / (tick - previous[0]))
                previous = (tick, view["others"]) if view["others"] else None
                if view["me"] and tick in server:
                    errors.append(distance(view["me"]["at"], server[tick][own]["at"]))
                strays += [min(to_path(other["at"], path) for path in paths) for other in view["others"]]
            if peer in goals:
                final = self.server.last()
                place = next(p["place"] for p in final["players"] if p["id"] == own)
                assert place == f"room {goals[peer]}", (place, goals[peer])
        errors.sort()
        strays.sort()
        assert len(errors) > 100 and len(strays) > 100, (len(errors), len(strays))
        late.sort()
        steps.sort()
        own_p99 = errors[int(len(errors) * 0.99)]
        rollbacks = [(p.last()["rollbacks"], p.last()["repeated"]) for p in walkers]
        numbers = f"own body off by p99 {own_p99:.3f} max {errors[-1]:.3f} m, others off the server's path by p99 {strays[int(len(strays) * 0.99)]:.3f} max {strays[-1]:.3f} m, off it within {self.window} ticks by max {late[-1]:.3f} m, fastest {steps[-1] * 60:.1f} m/s, corrections/ticks {rollbacks}, connections with inputs dropped {self.server.surplus}"
        assert own_p99 <= prediction[0] and errors[-1] <= prediction[1], numbers
        assert strays[-1] < 0.35 and late[-1] < 0.35, numbers
        # After a lost packet the picture catches up for a moment.
        assert steps[-1] * 60 < (15 if self.link else 9), numbers
        passed(f"{label}: {len(walkers)} walked to {len(set(goals.values()))} rooms through doors; {numbers}")
        self.settle(label=label + ", arrived")

    def forge(self):
        """A client sending input for other bodies moves nobody."""
        cheat = next(p for p in self.active if self.roles[p] == "Employee")
        before = {p["id"]: p["at"] for p in self.server.last()["players"]}
        cheat.send("forge")
        cheat.expect("SCRIPT ok forge")
        cheat.send("run 2")
        if "ok" not in cheat.until(lambda l: l if l.startswith("SCRIPT ") else None, "script answer"):
            raise RuntimeError("the cheater has nowhere to go")
        self.server.expect("Input for a foreign character dropped")
        time.sleep(2)
        after = {p["id"]: p["at"] for p in self.server.last()["players"]}
        own = self.ids[cheat]
        assert before.keys() == after.keys()
        for id in before:
            moved = distance(before[id], after[id])
            assert (moved > 0.5) if id == own else (moved == 0), (id, moved)
        passed("forged input for other characters: dropped and logged, only the sender's own body moved")

    def broken(self):
        """Input no honest client sends is dropped: the server lives and others keep moving."""
        walkers = list(self.active)
        cheat, honest = walkers[0], walkers[-1]
        cheat.send("stop")
        cheat.expect("SCRIPT ok stop")
        for how in ("kind", "start", "long", "flood"):
            cheat.send("break " + how)
            cheat.expect("SCRIPT ok break " + how)
            if how == "kind":
                self.server.expect("Malformed input dropped")
            if how == "flood":
                self.server.expect("Too many inputs at once")
        before = {p["id"]: p["at"] for p in self.server.last()["players"]}
        for room in range(2, 14):
            honest.send(f"run {room}")
            if "ok" in honest.until(lambda l: l if l.startswith("SCRIPT ") else None, "script answer"):
                break
        time.sleep(2)
        assert self.server.proc.poll() is None
        after = {p["id"]: p["at"] for p in self.server.last()["players"]}
        assert before.keys() == after.keys()
        assert distance(before[self.ids[honest]], after[self.ids[honest]]) > 0.5
        honest.send("stop")
        honest.expect("SCRIPT ok stop")
        # After a flood others may keep an old look of the flooder until it turns again
        # (reports/stage-4.5.md); honest players never showed that.
        cheat.send("look 1 0")
        cheat.expect("SCRIPT ok look")
        time.sleep(1)
        self.settle(label="after broken input")
        passed("broken input (wrong kind, wrong state, too long, too many): dropped, the server and others go on")

    def lists(self):
        """Stage 5: everybody has five tasks of their own and is told of nobody else's."""
        workers = [p for p in self.active if self.roles[p] == "Employee"]
        wait(lambda: all(p.works for p in self.active), "private lists")
        kinds = {"Deliver", "Haul", "Generator", "Sort", "Research"}
        items = {}
        for peer in workers:
            first = peer.works[0]
            assert len(first["tasks"]) == 5 and {t["kind"] for t in first["tasks"]} == kinds, first
            assert all(t["state"] == "Assigned" for t in first["tasks"]), first
            for item in first["items"]:
                assert items.setdefault(item, peer) is peer, (item, "given to two players")
        assert len(items) >= 2 * len(workers), items
        for peer in self.active:
            if self.roles[peer] == "Doppelganger":
                assert all(not w["tasks"] and not w["items"] and not w["result"] for w in peer.works), "the doppelganger was told of tasks or own results"
        server = {w["id"]: w["items"] for w in self.server.works}
        for peer in workers:
            assert server[self.ids[peer]] == peer.works[0]["items"]
        passed(f"tasks: 5 for each of {len(workers)} employees, {len(items)} things, none shared, no tasks sent to the doppelganger")
        return workers

    def suits(self):
        """Stage 7: every body has a number and a colour of its own, the same in every client, and
        nothing about the doppelganger's looks different."""
        expected = len(self.active) + self.ai - len(self.out)

        def worn(peer):
            bodies = peer.looks[-1] if peer.looks else []
            return sorted((b["serial"], b["colour"]) for b in bodies) if len(bodies) == expected else None
        wait(lambda: all(worn(p) for p in self.active), "numbers of everybody")
        first = worn(self.active[0])
        assert all(worn(p) == first for p in self.active), [worn(p) for p in self.active]
        assert len({n for n, _ in first}) == len({c for _, c in first}) == expected, first
        assert all(re.fullmatch("#[2-9A-HJ-NP-Z]{7}", n) for n, _ in first), first
        for peer in self.active:
            assert sum(b["own"] for b in peer.looks[-1]) == (peer not in self.out), peer.looks[-1]
            shapes = {tuple((k, type(v).__name__) for k, v in b.items() if k not in ("gesture", "begun", "hands"))
                      for b in peer.looks[-1]}
            assert len(shapes) == 1, shapes
        self.numbers = {p: next(b["serial"] for b in p.looks[-1] if b["own"]) for p in self.active if p not in self.out}
        passed(f"suits: {expected} different numbers and colours, the same in every client")

    def silent(self):
        """Nobody but the doppelganger is told who it is; the server's log does not say it either."""
        assert "Doppelganger" in self.roles.values()
        for peer in self.peers:
            if self.roles.get(peer) == "Doppelganger":
                continue
            # Since the lobby: in another match it may have been this very player.
            told = [line for line in list(peer.said)[self.marks.get(peer, 0):] if "oppelganger" in line and not revealed(line)]
            assert not told, (peer.name, told[:3])
        passed(f"no leak: {len(self.peers) - 1} logs, the server's one too, never name the doppelganger")

    def secret(self):
        """Stage 8: in Model mode nobody is told of a doppelganger, and nobody of others' roles."""
        for peer in self.peers:
            said = list(peer.said)[self.marks.get(peer, 0):]
            told = [line[:200] for line in said if "oppelganger" in line or ("mployee" in line and not line.startswith("SNAP "))]
            assert not told, (peer.name, told[:3])
        assert not any("mployee" in line for line in list(self.server.said)), "the server told a role"
        passed(f"no leak: {len(self.peers)} logs, the server's one too, never name a role but the own one")

    def wandering(self):
        """Stage 8: the body of the AI goes about and never stands for long before 20:30."""
        frames = sorted((t, {p["id"]: p["at"] for p in d["players"]}) for t, d in list(self.server.bodies.items()) if d["players"])
        # The day begins with the bodies; half past eight is 690 s later.
        frames = [(t, bodies) for t, bodies in frames if t <= frames[0][0] + 690 * 60]
        strangers = {id for _, bodies in frames for id in bodies} - self.known
        assert len(strangers) == 1, strangers
        ai = strangers.pop()
        way = [(t, bodies[ai]) for t, bodies in frames if ai in bodies]
        assert len(way) == len(frames), "the AI was away for a while"
        gone = sum(distance(a, b) for (_, a), (_, b) in zip(way, way[1:]))
        (since, anchor), longest = way[0], (0, 0)
        for tick, at in way:
            longest = max(longest, ((tick - since) / 60, since))
            if distance(at, anchor) > 0.5:
                since, anchor = tick, at
        assert gone > 25 and longest[0] <= 25, f"the AI went {gone:.0f} m and stood for {longest[0]:.0f} s from tick {longest[1]}"
        # What it did meanwhile, by its own account.
        told = [json.loads(l[6:]) for l in list(self.server.said) if l.startswith("BRAIN ")]
        did = {what: sum(t.get("done") == what for t in told) for what in ("took", "gave up", "gone", "put down", "pretended", "watched")}
        # What the longest stay was for: the last thing it began or ended before its middle.
        middle = longest[1] + longest[0] * 30
        there = next((t.get("deed") or t.get("done") or "stuck" for t in reversed(told) if t["tick"] <= middle), "nothing")
        stuck = [t["tick"] for t in told if "stuck" in t]
        assert not any(b - a < 600 for a, b in zip(stuck, stuck[1:])), f"the AI was stuck over and over: {stuck}"
        # Every tick of its look: a turn is never faster than manner.rs allows.
        looks = sorted((t, p["look"][0]) for t, d in list(self.server.bodies.items()) for p in d["players"] if p["id"] == ai)
        turns = [abs((b - a + math.pi) % (2 * math.pi) - math.pi) / (u - t) * 60 for (t, a), (u, b) in zip(looks, looks[1:])]
        assert max(turns) < 4.6, f"the AI turned at {max(turns):.1f} rad/s"
        passed(f"AI: {gone:.0f} m in {(way[-1][0] - way[0][0]) / 60:.0f} s, never longer than {longest[0]:.0f} s in one place ({there}), "
               f"stuck {len(stuck)} times, turns up to {max(turns):.1f} rad/s, {did}, "
               f"gave up at {[t['hint'] for t in told if t.get('done') == 'gave up']}")

    def lively(self, skills):
        """Stage 8A: people of different skill mind each other; nobody is told who is which."""
        ways = {}
        for peer, skill in skills.items():
            line = next(l for l in list(peer.said) if l.startswith("WAY "))
            walked, direct = map(float, line.split()[1:])
            ways[skill] = round(walked / direct, 2)
        shown = {}
        for body in (b for looks in list(self.active[0].looks) for b in looks if b["gesture"]):
            shown.setdefault(body["serial"], {})[body["begun"]] = body["gesture"]
        for serial, gestures in shown.items():
            begun = sorted(gestures)
            assert all(b - a >= 3.9 * 60 for a, b in zip(begun, begun[1:])), (serial, begun)
        count = sorted((len(g) for g in shown.values()), reverse=True)
        assert len(count) >= 2 and sum(count) >= 6, f"hardly a gesture: {shown}"
        words = re.compile("novice|expert|ordinary|temper", re.I)
        for peer in self.peers:
            told = [l[:200] for l in list(peer.said) if words.search(l)]
            assert not told, (peer.name, told[:3])
        kinds = sorted({g for gestures in shown.values() for g in gestures.values()})
        # A thumb may be an answer; everything else is only shown of one's own accord.
        own = {}
        for peer, skill in skills.items():
            gestures = list(shown.get(next(b["serial"] for b in peer.looks[-1] if b["own"]), {}).values())
            own[skill] = [len(gestures) - gestures.count("thumb-up"), len(gestures)]
        print(json.dumps({"gestures_not_thumbs_and_all": own}), flush=True)
        passed(f"lively: way walked to the shortest {ways}, gestures by body {count}, {kinds}; no log tells a skill")

    def evening(self, told=True):
        """The clock jumps to the last half hour; at 21:00 everybody learns the same of the team.
        Not `told` to, the clients have to go home by themselves."""
        self.server.send("clock 20:29")
        self.server.expect("DEV clock: true")
        now = lambda: self.server.days[-1][1]
        wait(lambda: self.server.days and now()["time"] >= "20:30", "20:30", 20)
        for peer in self.active * told:
            peer.send("run 5")
        wait(lambda: now()["result"], "the results", 40)
        if not told:
            print(json.dumps({"trail": self.trail()}), flush=True)
        assert told or now()["result"]["late"] == 0, ("not home in time", now()["result"],
            [(p["id"], p["at"], p["place"]) for p in self.server.last()["players"]], self.trail(), {self.ids[p]: [l for l in p.said if not l.startswith(("BODY", "SNAP", "LOOK", "WORK {", "DAY"))][-3:] for p in self.active})
        workers = [p for p in self.active if self.roles[p] == "Employee"]
        wait(lambda: all(p.days and p.days[-1][1]["result"] for p in self.active), "the results everywhere")
        wait(lambda: all(p.works[-1]["result"] for p in workers), "the own results")
        team = now()["result"]
        # Whoever has left before had no points yet.
        points, quota = sum(p.works[-1]["points"] for p in workers), 55 * len(workers)
        short = max(0, quota - points)
        assert team == {"quota": quota, "points": points, "short": short, "late": team["late"],
                        "missed": 0, "fine": short + 5 * team["late"]}, (team, points, quota)
        assert all(p.days[-1][1]["result"] == team for p in self.active), team
        self.over = True
        self.verify(game=True)
        for peer in self.active:
            peer.send("stop")
            peer.expect("SCRIPT ok stop")
        passed(f"evening: {points} points of {quota}, {team['late']} late, the same in {len(self.active)} clients")

    def trail(self):
        """Where everybody has been in the last half hour, second by second."""
        ticks = sorted(self.server.bodies)[-31 * 60:]
        way = {}
        for tick, data in ((t, self.server.bodies[t]) for t in ticks):
            for p in data["players"]:
                spots, at = way.setdefault(p["id"], []), [round(p["at"][0], 1), round(p["at"][2], 1)]
                if not spots or tick - spots[-1][0] >= 60:
                    spots.append((tick, at))
        return {id: [at for _, at in spots] for id, spots in way.items()}

    def reopened(self):
        """Stage 8: the same people in the lobby again, another map, nothing of the last match."""
        before, ids = self.report, dict(self.ids)
        self.published()
        assert self.report["generation"] > before["generation"], (before["generation"], self.report["generation"])
        assert self.report["digest"] != before["digest"], "the same map again"
        self.over = self.host_left = False
        self.roles = {}
        self.ai = 0
        self.out = set()

        def fresh(line):
            """The lobby may open a moment before the new map is there."""
            if not line.startswith("SNAP "):
                return None
            data = json.loads(line[5:])
            new = data["map"].get("generation") == self.report["generation"]
            return line if data["state"] == "Lobby" and data["ready"] and new else None
        for peer in self.active:
            line = peer.until(fresh, "the lobby with a new map")
            peer.pending = [old for old in peer.pending if not old.startswith("SNAP ")] + [line]
        self.verify()
        assert self.ids == ids, (self.ids, ids)

        def empty(peer):
            view = peer.last()
            return not view["players"] if "players" in view else view["me"] is None and not view["others"]
        wait(lambda: all(empty(p) for p in [self.server, *self.active]), "the bodies of the last match gone")
        wait(lambda: all(p.things == 0 for p in self.active), "the things of the last match gone")
        for peer in [self.server, *self.active]:
            peer.bodies, peer.works, peer.looks, peer.days = {}, [], [], []
        self.marks = {p: len(p.said) for p in self.peers}
        passed(f"lobby again: map generation {self.report['generation']} after {before['generation']}, the same {len(ids)} players, no roles, bodies or things left")

    def sabotage(self, thief, workers):
        """The doppelganger carries crates away and puts vials into wrong trays while the others
        work; they find everything again and finish."""
        thief.send("sabotage")
        thief.expect("SCRIPT ok sabotage")
        self.work(workers, None)
        thief.send("stop")
        thief.expect("SCRIPT ok stop")
        moved = [line.split()[1].split("(")[0] for line in list(thief.said) if line.startswith("MOVED ")]
        assert {"Crate", "Vial"} <= set(moved), moved
        assert all(sum(s is not None for s in w["slots"]) <= 1 and w["points"] == 0 and not w["tasks"] for w in thief.works), thief.works[-1]
        passed(f"sabotage: {moved.count('Crate')} crates and {moved.count('Vial')} vials moved, one at a time; the owners finished all the same")

    def gestures(self):
        """All 14 gestures of an employee and of the doppelganger reach everybody once."""
        names = ["point", "thumb-up", "thumb-down", "go-ahead", "repeat", "come-here", "stop", "help",
                 "number", "1", "2", "3", "4", "5"]
        actors = [next(p for p in self.active if self.roles[p] == role) for role in ("Employee", "Doppelganger")]

        def shown(peer, actor):
            """What a client saw one body show: the tick each one began at and its name."""
            return {b["begun"]: b["gesture"] for look in list(peer.looks) for b in look
                    if b["serial"] == self.numbers[actor] and b["gesture"]}
        for name in names:
            for actor in actors:
                actor.send("gesture " + name)
                actor.expect("SCRIPT ok gesture " + name)
            time.sleep(0.9)
        time.sleep(1)
        for actor in actors:
            for peer in self.active:
                seen = [name for _, name in sorted(shown(peer, actor).items())]
                assert seen == names, (self.roles[actor], seen)
        actors[0].send("gesture nonsense")
        actors[0].expect("SCRIPT refused gesture nonsense")
        # A stream of requests: one each 0.7 s gets through, nothing is queued.
        time.sleep(1)
        before = len(shown(self.active[-1], actors[0]))
        begun = time.monotonic()
        while time.monotonic() - begun < 3:
            actors[0].send("gesture point")
            time.sleep(0.02)
        time.sleep(1.2)
        passes = {len(shown(p, actors[0])) - before for p in self.active}
        assert len(passes) == 1 and 3 <= min(passes) <= 6, passes
        time.sleep(3.5)
        assert all(not b["gesture"] for p in self.active for b in p.looks[-1]), "a gesture never ended"
        passed(f"gestures: {len(names)} of an employee and of the doppelganger seen once by {len(self.active)} clients, "
               f"{passes} of 3 s of requests let through, all ended")

    def explain(self):
        """What everybody was busy with when the scenario failed."""
        for peer in self.active:
            busy = peer.works and any(t["state"] != "Confirmed" for t in peer.works[-1]["tasks"])
            if not peer.works or not (busy or self.roles.get(peer) == "Doppelganger"):
                continue
            said = [l for l in list(peer.said) if l.startswith(("WORK STUCK", "WORK REFUSED", "MOVED"))][-8:]
            last = peer.works[-1]
            print(json.dumps({"player": self.ids.get(peer), "at": (peer.last() or {}).get("me"), "slots": last["slots"],
                              "open": [t["step"] for t in last["tasks"] if t["state"] != "Confirmed"],
                              "notice": last["notice"], "said": said}), flush=True)
        if self.ai:
            print(*[l for l in list(self.server.said) if l.startswith("BRAIN ")][-12:], sep="\n", flush=True)

    def steal(self, thief, times=3):
        """Things of others stay where they are, whatever keys their thief presses."""
        thief.send("steal")
        thief.expect("SCRIPT ok steal")
        for _ in range(times):
            answer = thief.until(lambda l: l if l.startswith("STOLEN ") else None, "refusal", 90)
            assert "Not yours" in answer, answer
        thief.send("stop")
        thief.expect("SCRIPT ok stop")
        assert all(w["slots"] == [None] * 3 and w["points"] == 0 for w in thief.works), thief.works[-1]
        passed(f"things of others: {times} tries to take them refused by the server")

    def work(self, workers, quitter, seconds=420):
        """Everybody does all five tasks; one player disappears in the middle."""
        first = self.server.last()["tick"]
        begun = time.monotonic()
        for peer in workers:
            peer.send("work")
            peer.expect("SCRIPT ok work")
        if quitter:
            wait(lambda: quitter.works[-1]["points"] > 0, "the first confirmed task", 120)
            self.gone = self.ids[quitter]
            self.leave(self.active.index(quitter), game=True, abrupt=True)
            workers = [p for p in workers if p is not quitter]
        spent = []
        for peer in workers:
            peer.until(lambda l: l == "WORK DONE", "all tasks done", seconds)
            spent.append(time.monotonic() - begun)
        time.sleep(1)
        server = {w["id"]: w for w in self.server.works}
        for peer in workers:
            last = peer.works[-1]
            assert last["points"] == 90 == server[self.ids[peer]]["points"], last
            assert all(t["state"] == "Confirmed" for t in last["tasks"]), last
            # Points only ever grow, by the value of one task at a time.
            points = [w["points"] for w in peer.works]
            gains = [b - a for a, b in zip(points, points[1:]) if b != a]
            assert sorted(gains) == [10, 15, 15, 20, 30], gains
        frames = {t: {b["id"]: b["at"] for b in d["players"]} for t, d in list(self.server.bodies.items()) if t >= first}
        found = sorted((distance(view["me"]["at"], frames[tick][self.ids[peer]]), tick, self.ids[peer], view["rollbacks"])
                       for peer in workers for tick, view in list(peer.bodies.items())
                       if view["me"] and self.ids[peer] in frames.get(tick, {}))
        errors = [error for error, *_ in found]
        p99 = errors[int(len(errors) * 0.99)]
        bound = (0.12, 1.2) if self.link else (0.03, 0.4)
        assert p99 < bound[0] and errors[-1] < bound[1], (p99, "off, tick, player, corrections", found[-12:],
            "silent before tick, s", {self.ids.get(p, "server"): p.stalls[-8:] for p in self.peers})
        passed(f"work: {len(workers)} employees did all five tasks in {min(spent):.0f} to {max(spent):.0f} s, 90 points each, "
               f"own body off by p99 {p99:.3f} max {errors[-1]:.3f} m" + ("; the things of the one who left bothered nobody" if quitter else ""))
        return workers

    def day(self, workers, lazy, full):
        """The last half hour, 21:00 and the results: the same for everybody, the own ones private."""
        away = {workers[0], lazy} - {None}
        people = workers + ([lazy] if lazy else [])
        if not full:
            self.server.send("clock 20:29")
            self.server.expect("DEV clock: true")
            self.server.send("clock 12:00")
            self.server.expect("DEV clock: false")
        now = lambda: self.server.days[-1][1]
        wait(lambda: now()["time"] >= "20:30", "20:30", 700)
        # From wherever the work ended; the way home has to fit into the half hour.
        for peer in people:
            peer.send("run 8" if peer in away else "run 5")
        wait(lambda: now()["result"], "the results", 40)
        begun = next(t for t, d in self.server.days)
        ended = next(t for t, d in self.server.days if d["result"])
        if full:
            assert abs(ended - begun - 720) < 3, f"the day lasted {ended - begun:.1f} s"
        team = now()
        assert team["time"] == "21:00", team
        wait(lambda: all(p.days and p.days[-1][1]["result"] for p in self.active), "the results everywhere")
        wait(lambda: all(p.works[-1]["result"] for p in people), "the own results")
        for peer in self.active:
            seen = peer.days[-1][1]
            assert seen == {**{k: team[k] for k in ("points", "quota", "fine", "repair", "result", "next", "truce", "mistaken", "ending")}, "number": 4, "minute": 720}, (seen, team)
            if self.roles[peer] == "Doppelganger":
                assert all(not w["tasks"] and not w["items"] and not w["result"] for w in peer.works), "the doppelganger was told of tasks or own results"
        server = {w["id"]: w for w in self.server.works}
        left = server[self.gone]["points"]
        points = 90 * len(workers) + left
        quota = 55 * len(people) + min(left, 55)
        short = max(0, quota - points)
        assert team["result"] == {"quota": quota, "points": points, "short": short, "late": len(away),
                                  "missed": 0, "fine": short + 5 * len(away)}, (team, points, quota)
        for peer in people:
            own = peer.works[-1]["result"]
            late, worked = peer in away, peer is not lazy
            assert own["points"] == (90 if worked else 0) and own["met"] == worked, own
            assert own["in_time"] == (not late), own
            assert (own["funds"] > 5) == worked and (own["funds"] == 0) == (not worked), own
        self.over = True
        self.verify(game=True)
        # The match is over: nobody walks any more.
        time.sleep(1)
        before = {p["id"]: p["at"] for p in self.server.last()["players"]}
        for peer in people:
            peer.send("run 2")
        time.sleep(2)
        after = {p["id"]: p["at"] for p in self.server.last()["players"]}
        assert before.keys() == after.keys() and all(distance(before[i], after[i]) < 0.01 for i in before), (before, after)
        for peer in people:
            peer.send("stop")
        passed(f"day{' of ' + str(round(ended - begun)) + ' s' if full else ''}: {points} points of {quota}, "
               f"{len(away)} late, fine {team['result']['fine']}; the same in {len(self.active)} clients, "
               "own results only to their owners, nobody moves after 21:00")

    def dawn(self, day, seconds=20):
        """Stage 9: the morning of a day. Everybody learns the own role anew, and the bodies and
        things of the day before are gone."""
        self.over = self.host_left = False
        self.today = day
        before, self.roles = self.roles, {}
        if self.mode == "Model" and day > 2:
            self.ai = 1
        wait(lambda: self.server.days and self.server.days[-1][1]["day"] == day, f"day {day} on the server", 30)
        self.verify(game=True, seconds=seconds)
        self.characters(f"day {day}")
        monster = next((p for p in self.active if self.roles[p] == "Doppelganger"), None)
        if self.chosen in self.active:
            assert monster is self.chosen, "another doppelganger than yesterday"
        self.chosen = monster
        count = {1: 3, 7: 0}.get(day)
        for peer in self.active:
            wait(lambda: peer.days and peer.days[-1][1]["number"] == day and not peer.days[-1][1]["result"], f"day {day} in a client")
            if peer is monster or peer in self.out:
                continue
            wait(lambda: peer.works and not peer.works[-1]["result"] and not peer.works[-1]["points"]
                 and (len(peer.works[-1]["tasks"]) == count if count is not None else len(peer.works[-1]["tasks"]) >= 3), f"tasks of day {day}")
        quota = {1: 0, 2: 35, 3: 45, 4: 55, 5: 65, 6: 85, 7: 0}[day] * sum(r == "Employee" for r in self.roles.values())
        assert self.server.days[-1][1]["quota"] == quota, (self.server.days[-1], quota)
        self.suits()
        if monster:
            self.silent()
        elif self.ai or day < 3:
            for peer in self.active:
                said = list(peer.said)[self.marks.get(peer, 0):]
                assert not any("oppelganger" in line for line in said if day < 3 or self.ai), f"day {day}: a doppelganger was named"
        return before

    def dusk(self, fine):
        """The day ends at once; returns the fine of the week."""
        self.server.send("clock 20:59")
        self.server.expect("DEV clock: true")
        now = lambda: self.server.days[-1][1]
        wait(lambda: now()["result"], "the results", 20)
        team, workers = now()["result"], [p for p in self.active if self.roles[p] == "Employee"]
        wait(lambda: all(p.days[-1][1]["result"] == team for p in self.active), "the results everywhere")
        assert now()["fine"] == fine, (now(), fine)
        assert team["fine"] == team["short"] + 5 * team["late"] + 10 * team["missed"], team
        assert team["missed"] == (3 * len(workers) if self.today == 1 else 0), team
        assert (now()["next"] is None) == (self.today == 7), now()
        if self.today == 7:
            self.ended("Overrun")
        else:
            assert not now()["ending"], now()
        self.over = True
        self.verify(game=True)
        return fine + team["fine"]

    def one_week(self, natural_dawn=False):
        fine = 0
        self.chosen = None
        for day in range(1, 8):
            self.dawn(day)
            fine = self.dusk(fine)
            if day < 7:
                self.request(1, "again", "HostOnly")
                if natural_dawn and day == 2:
                    # Nobody presses anything: the next day comes by itself.
                    wait(lambda: self.server.days[-1][1]["day"] == 3, "the third day by itself", 30)
                else:
                    self.request(0, "again", "Accepted")
        if self.chosen:
            self.silent()
        passed(f"week: 7 days, fine {fine}, {'the AI' if self.ai else 'one player'} came out on the third")

    def jump(self, day):
        """From the first morning straight to another day."""
        self.dawn(1)
        self.server.send(f"day {day}")
        self.server.expect("DEV day: true")
        wait(lambda: self.server.days[-1][1]["result"], "the end of the first day")
        self.over = True
        self.verify(game=True)
        self.request(0, "again", "Accepted")
        self.dawn(day)

    def outage(self):
        """Day 6: the electricity goes, everybody repairs the generators and still does everything."""
        monster = self.chosen
        workers = [p for p in self.active if p is not monster]
        monster.send("break-power")
        monster.expect("SCRIPT ok break-power")
        wait(lambda: any("BROKEN" in line for line in monster.said), "the outage", 90)
        wait(lambda: all(p.days[-1][1]["repair"] is not None for p in self.active), "the outage everywhere")
        for peer in workers:
            peer.send("work")
            peer.expect("SCRIPT ok work")
        wait(lambda: all(p.days[-1][1]["repair"] is None for p in self.active), "the electricity back", 120)
        for peer in workers:
            peer.until(lambda l: l == "WORK DONE", "all tasks done", 480)
        time.sleep(1)
        points = [p.works[-1]["points"] for p in workers]
        assert all(p >= 85 for p in points), points
        assert all(t["state"] == "Confirmed" for p in workers for t in p.works[-1]["tasks"])
        dark = [d for _, d in list(self.server.days) if d["repair"] is not None]
        assert len({d["repair"] for d in dark}) > 5, dark
        passed(f"outage: repaired by {len(workers)}, afterwards everybody finished with {min(points)} to {max(points)} points")

    def hunted(self):
        """Day 7: no tasks; two blows take somebody out, who only looks on from then on."""
        monster = self.chosen
        prey = [p for p in self.active if p is not monster]
        for peer in prey:
            peer.send("natural")
            peer.expect("SCRIPT ok natural")
            peer.send("wander")
            peer.expect("SCRIPT ok wander")
        wait(lambda: self.server.days[-1][1]["truce"], "the half minute without blows")
        assert all(p.days[-1][1]["truce"] for p in self.active)
        begun = time.monotonic()
        monster.send("hunt")
        monster.expect("SCRIPT ok hunt")
        others = [p for p in self.active]
        wait(lambda: all(any(b["torn"] for b in p.looks[-1]) for p in others), "a torn suit in sight of everybody", 150)
        assert not self.server.days[-1][1]["truce"] and time.monotonic() - begun > 15, "struck too early"

        def role(peer):
            last = next((line for line in reversed(list(peer.said)) if line.startswith("SNAP ")), None)
            return json.loads(last[5:]).get("role")
        wait(lambda: any(role(p) == "Observer" for p in prey), "somebody out", 120)
        out = next(p for p in prey if role(p) == "Observer")
        wait(lambda: out.last()["me"] is None, "the body gone")
        # Whoever is out stays in the match and learns nothing more than before.
        assert not any("oppelganger" in line for p in prey for line in p.said), "a doppelganger was named"
        wait(lambda: self.server.days[-1][1]["result"], "the end when nobody is left", 420)
        assert all(role(p) == "Observer" for p in prey) and role(monster) == "Doppelganger"
        assert self.server.days[-1][1]["result"]["late"] == 0, self.server.days[-1]
        assert self.server.days[-1][1]["next"] is None
        self.ended("Perished")
        passed(f"day 7: {len(prey)} people struck out one by one, then the week was over at {self.server.days[-1][1]['time']}")

    def ended(self, outcome):
        """Stage 10: the match is over for everybody in the same way, and only now all of them
        learn who the doppelganger was."""
        now = lambda: self.server.days[-1][1]
        wait(lambda: now()["ending"], "the end of the match", 20)
        told = now()["ending"]
        assert told["outcome"] == outcome and now()["next"] is None, (told, outcome)
        wait(lambda: all(p.days[-1][1]["ending"] for p in self.active), "the end everywhere")
        first = self.active[0].days[-1][1]["ending"]
        assert all(p.days[-1][1]["ending"] == first for p in self.active), "different ends"
        assert first["outcome"] == outcome, first
        for peer in self.active:
            early = [d for _, d in list(peer.days) if d["ending"] and not d["result"]]
            assert not early, early
        if self.chosen in self.numbers:
            assert told["serial"] == self.numbers[self.chosen] and not told["ai"], (told, self.numbers)
        elif self.ai:
            assert told["serial"] and told["serial"] not in self.numbers.values() and told["ai"], told
        passed(f"end of the match: {outcome}, the same in {len(self.active)} clients, the doppelganger was {told['serial']}")

    def brew(self, cook, *helpers):
        """The whole serum within a day, by one employee or by several who get in each other's
        way; everybody follows it."""
        for peer in (cook, *helpers):
            if helpers:
                peer.send("natural expert")
                peer.expect("SCRIPT ok natural")
            peer.send("serum")
            peer.expect("SCRIPT ok serum")
        done = lambda p: ((p.works[-1] if p.works else {}).get("chain") or {}).get("done")
        wait(lambda: done(cook) == 4, "four flasks", 300)
        cook.until(lambda l: l == "DOSE", "the dose", 150)
        workers = [p for p in self.active if self.roles[p] == "Employee"]
        wait(lambda: all(done(p) == 4 for p in workers), "four flasks for everybody")
        print("dose ready at " + self.server.days[-1][1]["time"], flush=True)
        passed(f"serum: four steps and the centrifuge, seen by {len(workers)} employees")

    def armed(self, peer):
        peer.send("arm")
        peer.expect("SCRIPT ok arm")
        peer.until(lambda l: l == "ARMED", "the full injector in the hand", 120)

    def injected(self, peer, serial):
        """The body falls in sight of everybody, and nobody is told whom it was."""
        before = self.server.days[-1][1]
        peer.send("inject " + serial)
        peer.expect("SCRIPT ok inject")
        try:
            peer.until(lambda l: l == "INJECTED", "the injection", 90)
        except RuntimeError as error:
            raise RuntimeError(f"{error} {peer.works[-1]} {peer.last()} {peer.looks[-1]} {serial}") from None
        wait(lambda: all(any(b["down"] and b["serial"] == serial for b in p.looks[-1]) for p in self.active),
             "the body in sight of everybody")
        return before

    def untold(self, before):
        """Until 21:00 nothing changes for anybody; then the clock jumps there."""
        time.sleep(2)
        now = lambda: self.server.days[-1][1]
        for name in ("quota", "fine", "result", "ending", "mistaken"):
            assert now()[name] == before[name], (name, before, now())
        assert not any(p.days[-1][1]["mistaken"] or p.days[-1][1]["ending"] for p in self.active)
        self.server.send("clock 20:59")
        self.server.expect("DEV clock: true")
        wait(lambda: now()["result"], "the results", 20)
        wait(lambda: all(p.days[-1][1]["result"] for p in self.active), "the results everywhere")
        passed("injection: nobody was told anything before the evening")
        return now()

    def role(self, peer):
        last = next((line for line in reversed(list(peer.said)) if line.startswith("SNAP ")), None)
        return json.loads(last[5:]).get("role")

    def recorded(self, folder):
        """Stage 4.5: the file of the match tells the same as the server's own report."""
        files = list(Path(folder).glob("*.episode"))
        assert len(files) == 1, files
        header, steps = read_episode(files[0])
        assert header["source"] == "bots", header
        line = self.server.until(lambda l: l if "Recording of the match closed" in l else None, "closing line")
        written, invented, lost, incomplete = map(int, re.search(
            r": (\d+) steps written, (\d+) of them with invented input, (\d+) lost, (\d+) dropped", line).groups())
        assert written == len(steps) and lost == 0, line
        # On a bad link some packets are late, and the recording has to say so.
        assert (0 < invented < written * 0.2) if self.link else (invented < written * 0.02), line
        assert invented == sum(s["real"] != 63 for s in steps), line
        assert incomplete < 100, line
        assert {s["tick"] % 6 for s in steps} == {0}
        seen = {(s["tick"], s["body"]) for s in steps}
        assert len(seen) == len(steps), "a step twice"
        bodies = sorted({s["body"] for s in steps})
        assert bodies == list(range(len(bodies))), bodies
        server = {t: {p["id"]: p for p in d["players"]} for t, d in self.server.bodies.items()}
        owners = {}
        for body in bodies:
            own = [s for s in steps if s["body"] == body and s["tick"] in server and s["tick"] - 6 in server]
            def fits(id):
                """The report comes after the tick: its look is the first applied one."""
                for s in own:
                    now, was = server[s["tick"]].get(id), server[s["tick"] - 6].get(id)
                    if not now or not was:
                        return False
                    x, y, yaw, pitch, run = s["applied"][0]
                    turn = abs(now["look"][0] - yaw)
                    if min(turn, abs(turn - 2 * math.pi)) > 2e-3 or abs(now["look"][1] - pitch) > 2e-3:
                        return False
                    # The observation was made before that input turned the body.
                    if abs(s["features"][4] - math.sin(s["previous"][2])) > 1e-3:
                        return False
                return True
            match = [id for id in self.ids.values() if fits(id)]
            assert len(own) > 50 and match, (body, len(own), match)
            owners[body] = match
            expected = {float(self.roles[p] == "Doppelganger") for p, id in self.ids.items() if id in match}
            observed = {s["features"][0] for s in own}
            assert len(observed) == 1 and observed <= expected, (body, observed, expected)
        assert len(bodies) == len(self.active)
        assert sum(next(s["features"][0] for s in steps if s["body"] == b) for b in bodies) == 1
        # Before the first packet a body looks where it was put.
        for body in bodies:
            first = next(s for s in steps if s["body"] == body)
            looks = {round(abs(v[2]) % math.pi, 3) for s in [first] for v in [s["previous"], *s["applied"]]}
            assert len(looks) == 1, (body, "looked aside at the start", first["previous"], first["applied"])
        walked = sum(any(abs(v) > 0.1 for v in s["applied"][0][:2]) for s in steps)
        assert walked > len(steps) * 0.2, (walked, len(steps))
        assert not re.search(r"127\.0\.0\.1|[Pp]layer", files[0].read_bytes().decode("latin1"))
        passed(f"recording: {written} steps of {len(bodies)} bodies, {invented} with invented input, 0 lost, "
               f"{incomplete} incomplete; looks and ticks agree with the server's report, body numbers {owners}")

    def finish(self):
        self.server.send("exit")
        assert self.server.proc.wait(timeout=8) == 0
        for peer in self.active:
            if not peer.window:
                peer.expect("CLOSED")
                assert peer.proc.wait(timeout=8) == 0
        passed("server exit and client disconnect")

    def close(self):
        for peer in reversed(self.peers):
            peer.stop()
        check_port()


def revealed(line):
    """The end of a match names the doppelganger, on purpose."""
    return line.startswith("DAY ") and json.loads(line[4:]).get("ending") is not None


def serum(run):
    """Stage 10: the whole way from the probe to the open door."""
    run.jump(5)
    cook, other = [p for p in run.active if p is not run.chosen][:2]
    run.brew(cook)
    run.armed(cook)
    # The one with the injector goes; the dose stays with the injector.
    if not run.link:
        index = run.active.index(cook)
        run.leave(index, game=True)
        run.armed(other)
        cook = other
    run.untold(run.injected(cook, run.numbers[run.chosen]))
    run.ended("Victory")
    run.silent()


def wrong(run):
    """The dose hits an employee: a body, a secret until the evening, and the week goes on."""
    run.jump(5)
    monster = run.chosen
    cook, victim = [p for p in run.active if p is not monster][:2]
    run.brew(cook)
    run.armed(cook)
    before = run.injected(cook, run.numbers[victim])
    wait(lambda: run.role(victim) == "Observer", "the victim out")
    chain = lambda p: p.works[-1]["chain"]["step"]
    wait(lambda: chain(cook) == "Spent", "the dose spent")
    workers = [p for p in run.active if p is not monster]
    now = run.untold(before)
    assert now["mistaken"] and not now["ending"], now
    assert all(p.days[-1][1]["mistaken"] for p in run.active)
    assert now["result"]["quota"] == 65 * len(workers), "the quota of the day changed"
    fine = now["fine"] + now["result"]["fine"]
    # From the next morning on everything counts without the dead one.
    run.over = True
    run.out = {victim}
    run.request(0, "again", "Accepted")
    run.dawn(6)
    fine = run.dusk(fine)
    run.request(0, "again", "Accepted")
    run.dawn(7)
    run.dusk(fine)


def endings(run):
    """The two ends no other scenario comes to: killed on the last day, and blown up."""
    run.jump(6)
    cook, *helpers = [p for p in run.active if p is not run.chosen]
    run.brew(cook, *helpers)
    fine = run.dusk(run.server.days[-1][1]["fine"])
    run.request(0, "again", "Accepted")
    run.dawn(7)
    run.armed(cook)
    # Nothing is left to wait for on the last day.
    run.injected(cook, run.numbers[run.chosen])
    run.ended("Escaped")
    assert run.server.days[-1][1]["result"]["fine"] == 0, run.server.days[-1]


def exploded(run):
    """Nobody works: the fine ends the week."""
    fine = 0
    for day in range(1, 8):
        run.dawn(day)
        run.server.send("clock 20:59")
        run.server.expect("DEV clock: true")
        wait(lambda: run.server.days[-1][1]["result"], "the results", 20)
        now = run.server.days[-1][1]
        fine += now["result"]["fine"]
        assert (fine >= 100) == (now["ending"] is not None), (fine, now)
        if fine >= 100:
            break
        run.over = True
        run.verify(game=True)
        run.request(0, "again", "Accepted")
    run.ended("Exploded")
    passed(f"exploded on day {day} with a fine of {fine}")


def scenario(run, kind):
    if kind not in ("move", "load", "record", "work", "sabotage", "gestures", "model", "rematch", "lively", "lively-early", "week", "full-week", "outage", "day7", "leaves", "serum", "wrong-target", "endings", "exploded"):
        run.start(kind == "dev")
    if kind == "manual":
        run.join(window=True)
        run.join(window=True)
        run.join()
        run.join()
        print("Check both windows, then select human and Start on the host.", flush=True)
        run.verify(game=True)
        for _ in range(3):
            run.leave(game=True)
        if input("Confirm controls, private roles, day 4 and final count of 1? [yes/no] ").lower() != "yes":
            raise RuntimeError("graphical checks not confirmed")
    elif kind == "dev":
        run.join()
        run.join()
        run.console("DEV start: Err(NotEnoughPlayers)")
        run.join()
        run.join()
        run.console("DEV start: Ok(())")
        run.verify(game=True)
        run.characters("start")
        run.lists()
        run.suits()
        run.silent()
        run.console("DEV start: Err(InProgress)")
        run.leave(0, game=True)
        run.characters("after host left")
        doppelganger = next((i for i, p in enumerate(run.active) if run.roles[p] == "Doppelganger"), None)
        if doppelganger is not None:
            run.leave(doppelganger, game=True)
            run.characters("after doppelganger left")
        run.refused("InProgress")
    elif kind == "move":
        run.start(True)
        for _ in range(5):
            run.join()
        run.console("DEV start: Ok(())")
        run.verify(game=True)
        run.characters("start")
        label = "simulated network" if run.link else "loopback"
        for lap in (1, 2):
            run.walk(f"{label}, lap {lap}", (0.10, 1.0) if run.link else (0.02, 0.3))
        if not run.link:
            run.forge()
            run.broken()
        employee = next(i for i, p in enumerate(run.active) if run.roles[p] == "Employee")
        run.leave(employee, game=True)
        run.characters("after a leave")
        employee = next(i for i, p in enumerate(run.active) if run.roles[p] == "Employee")
        run.leave(employee, game=True, abrupt=True)
        run.characters("after a lost connection")
        while run.active:
            run.leave(game=bool(run.active[1:]))
    elif kind == "work":
        run.start(True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(8 if not run.link and args.only != "day" else 5):
            run.join()
        run.console("DEV start: Ok(())")
        run.verify(game=True)
        run.characters("start")
        workers = run.lists()
        run.steal(workers[0])
        # One of many does nothing at all; on the bad link and in the full day everybody works.
        lazy = workers[1] if len(workers) > 5 else None
        done = run.work([p for p in workers if p is not lazy], workers[-1])
        run.settle(label="after work")
        run.day(done, lazy, args.only == "day")
        while run.active:
            run.leave(game=bool(run.active[1:]))
    elif kind in ("sabotage", "gestures"):
        run.start(True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(5):
            run.join()
        run.console("DEV start: Ok(())")
        run.verify(game=True)
        run.characters("start")
        workers = run.lists()
        run.suits()
        if kind == "gestures":
            run.gestures()
        else:
            thief = next(p for p in run.active if run.roles[p] == "Doppelganger")
            run.sabotage(thief, workers)
        run.silent()
        while run.active:
            run.leave(game=bool(run.active[1:]))
    elif kind == "model":
        run.start(True, *(["--seed", args.seed] if args.seed else []))
        run.join()
        run.join()
        run.request(1, "model", "HostOnly")
        run.request(0, "model", "Accepted")
        run.mode = "Model"
        run.request(0, "start", "NotEnoughPlayers")
        # The AI takes a place of its own: eight people are one too many.
        while len(run.active) < 8:
            run.join()
        run.request(0, "start", "Full")
        while len(run.active) > 5:
            run.leave()
        run.request(0, "start", "Accepted")
        run.ai = 1
        run.verify(game=True)
        run.characters("start")
        run.suits()
        workers = run.lists()
        assert len(workers) == 5, workers
        for peer in workers:
            peer.send("natural")
            peer.expect("SCRIPT ok natural")
        run.work(workers, None, 600)
        run.wandering()
        run.secret()
        run.evening()
        run.secret()
        while run.active:
            run.leave(game=bool(run.active[1:]))
    elif kind in ("lively", "lively-early"):
        run.start(True, *(["--seed", args.seed] if args.seed else []))
        while len(run.active) < 4:
            run.join()
        run.request(0, "model", "Accepted")
        run.mode = "Model"
        run.request(0, "start", "Accepted")
        run.ai = 1
        run.verify(game=True)
        run.characters("start")
        workers = run.lists()
        skills = dict(zip(workers, args.skills.split(",")))
        for peer, skill in skills.items():
            peer.send(f"natural {skill}")
            peer.expect("SCRIPT ok natural")
        if kind == "lively":
            run.work(workers, None, 640)
            run.wandering()
            run.lively(skills)
            run.secret()
        else:
            # The evening comes in the middle of the work.
            for peer in workers:
                peer.send("work")
                peer.expect("SCRIPT ok work")
            time.sleep(100)
            assert all(any(t["state"] != "Confirmed" for t in p.works[-1]["tasks"]) for p in workers)
        run.evening(told=False)
        while run.active:
            run.leave(game=bool(run.active[1:]))
    elif kind == "week":
        from psutil import Process as Usage
        run.start(True, "--endless", week=True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(4):
            run.join()
        memory = []
        for n in range(1 if run.link else args.weeks):
            run.request(0, "model" if n % 2 else "human", "Accepted")
            run.mode = "Model" if n % 2 else "Human"
            run.request(0, "start", "Accepted")
            run.one_week(natural_dawn=n == 0)
            memory.append([round(Usage(p.proc.pid).memory_info().rss / 2**20) for p in (run.server, run.active[0])])
            run.request(0, "again", "Accepted")
            run.today = 1
            run.reopened()
        print(json.dumps({"memory_mb_server_client_by_week": memory}), flush=True)
        if len(memory) > 5:
            # The first weeks fill the caches; after them nothing may pile up.
            for was, now in zip(memory[2], memory[-1]):
                assert now < was * 1.15 + 10, memory
        while run.active:
            run.leave()
    elif kind == "full-week":
        # Four bots and the AI, nothing speeded up, the serum on the sixth day: about 75 minutes.
        from psutil import Process as Usage
        run.start(True, "--perf", week=True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(4):
            run.join()
        run.request(0, "model", "Accepted")
        run.mode = "Model"
        for peer in run.active:
            peer.send("natural expert")
            peer.expect("SCRIPT ok natural")
            peer.send("daily")
            peer.expect("SCRIPT ok daily")
        run.request(0, "start", "Accepted")
        fine = 0
        for day in range(1, 8):
            run.dawn(day, 60)
            begun = time.monotonic()
            if day == 6:
                time.sleep(3)
                worn = {b["serial"] for b in run.active[0].looks[-1]} - set(run.numbers.values())
                run.armed(run.active[1])
                run.injected(run.active[1], worn.pop())
            dark = lambda: [d for _, d in list(run.server.days) if d["day"] == day and d["repair"] is not None]
            wait(lambda: run.server.days[-1][1]["result"], "the end of the day", 800)
            team = run.server.days[-1][1]
            lasted = time.monotonic() - begun
            assert team["fine"] == fine, (team, fine)
            fine += team["result"]["fine"]
            took = [p.works[-1]["points"] for p in run.active]
            chain = run.active[0].works[-1]["chain"]
            # Stage 10: a step a day besides the own work, and the dose by the fifth evening.
            assert chain["done"] >= min(max(day - 1, 0), 4), chain
            assert day < 5 or not {"Load", "Spin"} & {str(chain["step"])}, chain
            print(json.dumps({"day": day, "chain": chain, "seconds": round(lasted), "points": took, "result": team["result"], "fine": fine,
                              "dark": bool(dark()), "memory_mb": round(Usage(run.server.proc.pid).memory_info().rss / 2**20)}), flush=True)
            assert 715 < lasted < 725, lasted
            assert team["result"]["short"] == 0, ("the quota was not met", team)
            if team["next"] is None:
                break
        assert day == 6, "the week ended too early"
        run.ended("Victory")
        perf = [line for line in run.server.said if line.startswith("PERF server")]
        print(perf[len(perf) // 2], perf[-1], sep="\n", flush=True)
        passed(f"full week: {day} days, fine {fine}")
        run.over = True
        run.request(0, "again", "Accepted")
        run.today = 1
        run.reopened()
        while run.active:
            run.leave()
    elif kind in ("outage", "day7"):
        run.start(True, "--endless", week=True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(4):
            run.join()
        run.request(0, "start", "Accepted")
        run.jump(6 if kind == "outage" else 7)
        if kind == "outage":
            run.outage()
        else:
            run.hunted()
            run.over = True
            run.request(0, "again", "Accepted")
            run.reopened()
        if kind == "outage":
            # Without employees the week would be over.
            run.leave(run.active.index(run.chosen), game=True)
        while run.active:
            run.leave(game=kind == "outage" and bool(run.active[1:]))
    elif kind in ("serum", "wrong-target", "endings", "exploded"):
        endless = [] if kind == "exploded" else ["--endless"]
        run.start(True, *endless, week=True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(4):
            run.join()
        run.request(0, "start", "Accepted")
        {"serum": serum, "wrong-target": wrong, "endings": endings, "exploded": exploded}[kind](run)
        run.over = True
        run.host_left = False
        run.request(0, "again", "Accepted")
        run.reopened()
        while run.active:
            run.leave()
    elif kind == "leaves":
        from psutil import Process as Usage
        run.start(True, "--endless", week=True, *(["--seed", args.seed] if args.seed else []))
        for _ in range(7):
            run.join()
        run.request(0, "start", "Accepted")
        run.dawn(1)
        fine = run.dusk(0)
        run.leave(0, game=True)
        run.request(0, "again", "Accepted")
        run.dawn(2)
        fine = run.dusk(fine)
        # Somebody disappears in the very moment the day changes.
        run.active[0].send("again")
        run.active.pop().stop()
        run.active[0].expect("RESULT Accepted")
        # It was still in the lobby's list and may have been drawn.
        wait(lambda: run.server.days[-1][1]["day"] == 3, "the third day")
        views = [p.snapshot(len(run.active), True, False, 3, 40) for p in run.active]
        run.vacant = all(v["role"] == "Employee" for v in views)
        for peer, view in zip(run.active, views):
            peer.pending.append("SNAP " + json.dumps(view))
        run.dawn(3, 40)
        fine = run.dusk(fine)
        if not run.vacant:
            # The doppelganger goes during the break.
            run.leave(run.active.index(run.chosen), game=True)
        # The AI takes over, and nobody is told.
        run.ai, run.chosen, run.vacant = 1, None, False
        run.request(0, "again", "Accepted")
        run.dawn(4)
        fine = run.dusk(fine)
        # A computer that is stuck for 8 seconds stays in the match.
        stuck = Usage(run.active[1].proc.pid)
        run.active[0].send("again")
        stuck.suspend()
        time.sleep(8)
        stuck.resume()
        run.active[0].expect("RESULT Accepted")
        run.dawn(5, 40)
        run.leave(0, game=True)
        run.characters("after host left")
        fine = run.dusk(fine)
        run.request(0, "again", "Accepted")
        run.dawn(6)
        fine = run.dusk(fine)
        run.request(0, "again", "Accepted")
        run.dawn(7)
        run.dusk(fine)
        run.request(0, "again", "Accepted")
        run.reopened()
        while run.active:
            run.leave()
    elif kind == "rematch":
        run.start(True)
        for _ in range(4):
            run.join()
        run.request(0, "start", "Accepted")
        run.verify(game=True)
        run.characters("start")
        run.lists()
        run.suits()
        run.silent()
        wait(lambda: all(p.things for p in run.active), "things in sight")
        run.request(0, "again", "InProgress")
        run.evening()
        run.request(1, "again", "HostOnly")
        run.request(0, "again", "Accepted")
        run.reopened()
        worn = set(run.numbers.values())
        # Open for everybody once more.
        run.join()
        run.request(0, "model", "Accepted")
        run.mode = "Model"
        run.request(0, "start", "Accepted")
        run.ai = 1
        run.verify(game=True)
        run.characters("second start")
        assert len(run.lists()) == 5
        run.suits()
        assert not worn & set(run.numbers.values()), "numbers of the last match"
        run.secret()
        # The host goes during the match; after it somebody else leads on.
        run.leave(0, game=True)
        run.characters("after host left")
        run.evening()
        run.request(1, "again", "HostOnly")
        run.request(0, "again", "Accepted")
        run.reopened()
        while run.active:
            run.leave()
    elif kind in ("load", "record"):
        extra = []
        if kind == "record" or args.recording:
            folder = args.keep or private_scratch(CACHE / "tmp", "episodes-")
            extra = ["--record", "bots", "--record-to", str(folder)]
        if args.learning:
            extra.append("--learn")
        if args.seed:
            extra += ["--seed", args.seed]
        run.start(True, "--perf", *extra)
        for _ in range(8):
            run.join()
        run.console("DEV start: Ok(())")
        run.verify(game=True)
        run.characters("start")
        walkers = list(run.active)
        try:
            from psutil import Process as Usage
            usage = Usage(run.server.proc.pid)
            spent, begun = sum(usage.cpu_times()[:2]), time.monotonic()
        except ImportError:
            usage = None
        stop = time.monotonic() + args.seconds
        lap = 0
        while time.monotonic() < stop:
            for i, peer in enumerate(walkers):
                peer.send(f"run {2 + (i + lap) % 12}")
            lap += 1
            time.sleep(4)
        if usage:
            cpu = (sum(usage.cpu_times()[:2]) - spent) / (time.monotonic() - begun) * 100
            print(json.dumps({"server_cpu_percent_of_one_core": round(cpu, 1),
                              "server_memory_mb": round(usage.memory_info().rss / 2**20)}), flush=True)
        for _ in range(max(2, int(args.seconds / 10) - 1)):
            earlier = run.server.until(lambda l: l if l.startswith("PERF server") else None, "measurement")
            if args.seconds > 40:
                print(earlier, flush=True)
        line = run.server.until(lambda l: l if l.startswith("PERF server") else None, "measurement")
        perf = {k: float(v) for k, v in re.findall(r"(\w+)=([\d.]+)", line)}
        assert perf["characters"] == 8, line
        # `record` is about the file, which has to be right on an overloaded computer too.
        in_time = perf["period_mean_ms"] < 17.5 and perf["work_p95_ms"] < 16.6
        assert in_time or kind == "record", line
        if not in_time:
            print(json.dumps({"note": "the server was slower than its tick", "measured": line}), flush=True)
        # Standing characters would make the tick look cheap.
        ways = {}
        frames = [{p["id"]: p["at"] for p in d["players"]} for _, d in sorted(list(run.server.bodies.items()))]
        for a, b in zip(frames, frames[1:]):
            for id in a.keys() & b.keys():
                ways[id] = ways.get(id, 0) + distance(a[id], b[id])
        assert len(ways) == 8 and min(ways.values()) > 25, ways
        passed(f"load: 8 characters ran {min(ways.values()):.0f} to {max(ways.values()):.0f} m each, " + line[12:])
        if kind == "record":
            run.server.send("exit")
            assert run.server.proc.wait(timeout=8) == 0
            if not args.keep:
                run.recorded(folder)
                shutil.rmtree(folder)
            else:
                run.server.expect("Recording of the match closed")
            return
    else:
        run.join()
        run.join()
        run.request(0, "start", "NotEnoughPlayers")
        run.request(1, "human", "HostOnly")
        run.request(1, "start", "HostOnly")
        run.leave()
        run.join()
        run.leave(0, abrupt=True)
        run.request(0, "human", "Accepted")
        run.request(0, "model", "Accepted")
        run.request(0, "human", "Accepted")
        run.join()
        run.join()
        run.request(0, "start", "NotEnoughPlayers")
        while len(run.active) < int(kind):
            run.join()
        if kind == "8":
            run.refused("Full")
        run.console("Host only")
        run.request(1, "start", "HostOnly")
        run.active[0].send("start")
        run.active[1].send("start")
        run.active[0].expect("RESULT Accepted")
        run.active[1].until(lambda line: line in ("RESULT HostOnly", "RESULT InProgress"),
                            "competing start refused")
        passed("competing requests: host accepted, second client refused")
        run.verify(game=True)
        run.request(0, "start", "InProgress")
        run.request(0, "human", "InProgress")
        run.refused("InProgress")
        while len(run.active) > 1:
            run.leave(game=True)
    run.finish()


def mixed(new_kit, old_kit):
    """Peers of different protocols must refuse each other: no lobby, no map, bounded time."""
    for server_kit, client_kit, label in ((old_kit, new_kit, "old server, new client"),
                                           (new_kit, old_kit, "new server, old client")):
        run = Run(server_kit)
        try:
            check_port()
            run.server = run.launch("server", "--loopback")
            run.server.expect("Map generated: 12 rooms, seed=")
            peer = Peer(client_kit, "client", "--headless", ADDR)
            run.peers.append(peer)
            line = peer.until(lambda l: l if l.startswith(("CLOSED", "SNAP ")) else None, "refused connection", 40)
            assert line.startswith("CLOSED"), line
            assert peer.proc.wait(timeout=8) == 0
            run.server.send("exit")
            assert run.server.proc.wait(timeout=8) == 0
            passed(f"mixed versions refused: {label}: {line}")
        finally:
            run.close()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Do not disable Python assertions")
    parser = argparse.ArgumentParser()
    parser.add_argument("--manual", action="store_true")
    parser.add_argument("--installed", action="store_true")
    parser.add_argument("--mixed", metavar="OLD_KIT", help="kit of an older protocol to cross-check against the fresh build")
    parser.add_argument("--only", help="one scenario: 4, 8, dev, move, bad-link, work, work-bad-link, sabotage, sabotage-bad-link, gestures, model, model-bad-link, lively, lively-early, rematch, load, record, record-bad-link, week, week-bad-link, outage, day7, leaves, serum, serum-bad-link, wrong-target, endings, exploded, day (all 12 minutes) or full-week (90 minutes)")
    parser.add_argument("--seconds", type=float, default=32, help="how long characters run in load and record")
    parser.add_argument("--weeks", type=int, default=10, help="week: how many in a row")
    parser.add_argument("--kit", help="folder with another unpacked build to test, instead of --installed")
    parser.add_argument("--profile", default="debug", choices=("debug", "production"), help="which build to test")
    parser.add_argument("--seed", help="load, record: the same map every time")
    parser.add_argument("--skills", default="novice,ordinary,expert,novice 7",
                        help="lively: skill and, if wanted, seed of the character of the four")
    parser.add_argument("--keep", help="record: folder to leave the episode in")
    parser.add_argument("--recording", action="store_true", help="load: record the match")
    parser.add_argument("--learning", action="store_true", help="load: train on the match while it runs")
    args = parser.parse_args()
    tmpdir = CACHE / "tmp"
    tmpdir.mkdir(exist_ok=True, parents=True)
    context = nullcontext(Path(args.kit or ROOT.parent / "game").resolve()) if args.installed or args.kit else scratch(tmpdir)
    with context as tmp:
        if not (args.installed or args.kit):
            package(Path(tmp))
        if args.mixed:
            old = Path(tmp) / "old"
            old.mkdir()
            for binary in ("server.exe", "client.exe"):
                shutil.copy2(Path(args.mixed) / binary, old)
            shutil.copytree(Path(args.mixed) / "assets", old / "assets")
            mixed(Path(tmp), old)
            raise SystemExit(0)
        kinds = [args.only] if args.only else ["manual"] if args.manual else ["4", "8", "dev", "move", "bad-link", "work", "work-bad-link", "sabotage", "sabotage-bad-link", "gestures", "model", "model-bad-link", "lively", "lively-early", "rematch", "load", "record", "record-bad-link", "week", "week-bad-link", "outage", "day7", "leaves", "serum", "serum-bad-link", "wrong-target", "endings", "exploded"]
        for name in kinds:
            # 50 ms, +-10 ms and 2 % loss each way: 100 ms round trip.
            kind, link = {"bad-link": ("move", "50,10,2"), "record-bad-link": ("record", "50,10,2"),
                          "work-bad-link": ("work", "50,10,2"), "sabotage-bad-link": ("sabotage", "50,10,2"),
                          "model-bad-link": ("model", "50,10,2"), "week-bad-link": ("week", "50,10,2"), "serum-bad-link": ("serum", "50,10,2"), "day": ("work", None)}.get(name, (name, None))
            run = Run(Path(tmp), link)
            try:
                scenario(run, kind)
            except Exception as error:
                if hasattr(run, "server"):
                    with run.server.lines.mutex:
                        if any("BadProtocolId" in (line or "") for line in run.server.lines.queue):
                            print(json.dumps({"error": "Protocol mismatch: rebuild both binaries from the same source tree"}))
                print(json.dumps({"scenario": kind, "result": "FAIL", "error": str(error)}))
                if kind in ("work", "sabotage", "model", "lively", "lively-early"):
                    run.explain()
                raise
            finally:
                run.close()
            passed("cleanup " + kind)
