"""A hidden game window plays its own tasks and saves a frame every two seconds.

py -3 -B -X utf8 tests/film.py FOLDER [--seed N] [--seconds N] [--evening] [--step NAME] [--perf models|capsules|shapes]
    [--watch] [--tour] [--hands canister|vial|crate|parcel] [--gesture NAME,NAME|all] [--backs]
    [--wheel] [--bots N] [--idle] [--ai] [--host]
Needs the debug build and ui/dist; three (or N) scripted clients play along, with --idle they stay
in the barracks. Frames are PPM files,
film.log has the output of the window. Every fourth run the window is the observer.
With --evening the clock is then moved to 20:25 and the film goes on until the results.
With --step (Switches, say) it gives up at once when the window got no task with that step.
With --perf film.log gets the PERF lines too; "shapes" draws the plain figures of stage 5 in
place of the models, "capsules" only in place of the employees, to compare the time of a frame.
With --watch the camera goes round the other players instead of looking through the own eyes,
with --tour it shows the main corridor, the base from above and every cut corner,
with --hands it follows another player closely, five frames a second, that thing in hand.
With --gesture the others show that gesture (or all in turn), seen from the front, the side and
far away; with --backs the camera goes behind them, 2 and 5 m, for numbers and colours.
With --ai the doppelganger is the one nobody plays and the clients move like people: --watch
shows them side by side.
With --host the window presses the buttons of the lobby: Model, start and, after the day, back.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT.parent / "cache"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", CACHE / "target/main"))
ADDR = "127.0.0.1:5000"

parser = argparse.ArgumentParser()
parser.add_argument("folder", type=Path)
parser.add_argument("--seed", default="7")
parser.add_argument("--seconds", type=float, default=120)
parser.add_argument("--evening", action="store_true")
parser.add_argument("--step", default="")
parser.add_argument("--perf", choices=("models", "capsules", "shapes"))
parser.add_argument("--watch", action="store_true")
parser.add_argument("--tour", action="store_true")
parser.add_argument("--hands", choices=("canister", "vial", "crate", "parcel"))
parser.add_argument("--gesture")
parser.add_argument("--backs", action="store_true")
parser.add_argument("--wheel", action="store_true")
parser.add_argument("--bots", type=int, default=3)
parser.add_argument("--idle", action="store_true")
parser.add_argument("--ai", action="store_true")
parser.add_argument("--host", action="store_true")
args = parser.parse_args()
folder = args.folder.resolve()
folder.mkdir(parents=True, exist_ok=True)

with tempfile.TemporaryDirectory(dir=CACHE / "tmp", prefix="film-") as tmp, \
        open(folder / "film.log", "w", encoding="utf8") as log, \
        open(folder / "server.log", "w", encoding="utf8") as server_log:
    kit = Path(tmp)
    for binary in ("server.exe", "client.exe"):
        shutil.copy2(TARGET / "debug" / binary, kit)
    for part in ("assets", "ui/dist"):
        shutil.copytree(ROOT / part, kit / part)
    running = []

    def launch(binary, *flags, output=subprocess.DEVNULL):
        process = subprocess.Popen([str(kit / (binary + ".exe")), *flags], cwd=kit, text=True,
                                   stdin=subprocess.PIPE, stdout=output, stderr=subprocess.STDOUT)
        running.append(process)
        return process

    try:
        server = launch("server", "--loopback", "--dev", "--seed", args.seed, output=server_log)
        time.sleep(4)
        flags = ["--perf"] * bool(args.perf) + [f"--perf-{args.perf}"]
        flags += ["--watch"] * args.watch + ["--tour"] * args.tour + (["--hands", args.hands] if args.hands else [])
        flags += (["--gesture", args.gesture] if args.gesture else []) + ["--backs"] * args.backs + ["--wheel"] * args.wheel
        flags += ["--host"] * args.host
        others = []
        if args.ai:
            # Only the host chooses the mode, and the window takes no commands.
            others.append(launch("client", "--headless", ADDR))
            time.sleep(4)
            print("model", file=others[0].stdin, flush=True)
        window = launch("client", "--film", str(folder), "--connect", ADDR, *flags, output=log)
        # Whoever comes first is the host.
        time.sleep(12 * args.host)
        others += [launch("client", "--headless", ADDR) for _ in range(args.bots - len(others))]
        # The window takes a while to start on a cold disk; the others need a moment more.
        def said(text):
            return text in (folder / "film.log").read_text(encoding="utf8", errors="replace")

        for _ in range(4):
            for _ in range(50):
                time.sleep(0.5)
                if said("Scene built"):
                    break
            time.sleep(6)
            if not said("TimedOut"):
                break
            # The first picture held this debug build for longer than the 3 s of the connection.
            window.kill()
            window.wait()
            log.seek(0)
            log.truncate()
            window = launch("client", "--film", str(folder), "--connect", ADDR, *flags, output=log)
        if not args.host:
            print("start", file=server.stdin, flush=True)
        time.sleep(5)
        for other in others * (not args.idle):
            print("natural\nwork" if args.ai else "work", file=other.stdin, flush=True)
        if args.step not in (folder / "film.log").read_text(encoding="utf8", errors="replace"):
            raise SystemExit(f"No {args.step} for the window this time")
        time.sleep(args.seconds)
        if args.evening:
            print("clock 20:25", file=server.stdin, flush=True)
            for other in others[:2]:
                print("run 5", file=other.stdin, flush=True)
            time.sleep(45)
    finally:
        for process in reversed(running):
            process.kill()
            process.wait()
print(len(list(folder.glob("*.ppm"))), "frames in", folder)
