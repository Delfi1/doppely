"""Local Windows packaging. Test the exact ZIP payload before publishing it to cache."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import shutil
import uuid
import zipfile

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT.parent / "cache"
STORE = CACHE / "release"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", CACHE / "target/main")).resolve()
ARCHIVE = "Doppely.zip"
FILES = ("client.exe", "server.exe", "assets/Lif.png", "assets/server/rooms.json",
         "ui/dist/app.js", "ui/dist/vendor.js")


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def pack(profile):
    if profile not in ("quick", "production"):
        raise ValueError("Expected quick or production")
    folder = "debug" if profile == "quick" else "production"
    if not TARGET.is_relative_to((CACHE / "target").resolve()) or not TARGET.is_relative_to(ROOT.parent):
        raise ValueError("Build target must stay in cache/target")
    binary = TARGET / folder
    STORE.mkdir(exist_ok=True,parents=True)
    # Python 3.13+ uses a user-only Windows ACL for mkdtemp (mode 0700).
    # Restricted tokens also need the permissions inherited from STORE.
    temp = STORE / ("pack-" + uuid.uuid4().hex)
    temp.mkdir()
    try:
        kit = temp / "kit"
        result = temp / "publish"
        result.mkdir()
        archive = result / ARCHIVE
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for name in FILES:
                source = (binary if name.endswith(".exe") else ROOT) / name
                if source.is_symlink() or not source.resolve().is_relative_to(binary if name.endswith(".exe") else ROOT) or source.resolve()!=source:
                    raise ValueError(name)
                z.write(source, name)
        with zipfile.ZipFile(archive) as z:
            if tuple(z.namelist()) != FILES:
                raise ValueError("Unexpected archive paths")
            z.extractall(kit)
        entries = [{"path": name, "size": (kit/name).stat().st_size, "sha256": digest(kit/name)} for name in FILES]
        for entry in entries:
            name = entry["path"]
            src = (binary if name.endswith(".exe") else ROOT) / name
            if digest(src) != entry["sha256"]:
                raise ValueError("Changed while packing: " + name)
        protocol = int(re.search(r"PROTOCOL_ID: u64 = (\d+);", (ROOT/"src/lib.rs").read_text(encoding="utf8"))[1])
        version = re.search(r'(?m)^version = "([^"]+)"', (ROOT/"Cargo.toml").read_text(encoding="utf8"))[1]
        manifest = dict(version=version, profile=profile, platform="win-x64", protocol=protocol, files=entries)
        manifest["id"] = hashlib.sha256(json.dumps(manifest,sort_keys=True).encode()).hexdigest()[:16]
        payload = json.dumps(manifest, indent=2).encode()
        (result / "build.json").write_bytes(payload)
        with zipfile.ZipFile(archive, "a", zipfile.ZIP_DEFLATED) as z:
            z.writestr("build.json", payload)
        with zipfile.ZipFile(archive) as z:
            if z.testzip() or z.read("build.json") != payload:
                raise ValueError("Archive verification failed")
        sys.path.insert(0, str(ROOT / "tests"))
        import network
        for kind in ("4", "8", "dev"):
            run = network.Run(kit)
            try:
                network.scenario(run, kind)
            finally:
                run.close()
            print("TESTED", kind, flush=True)
        fingerprint = digest(archive)
        sidecar = archive.with_suffix(".zip.sha256")
        sidecar.write_text(fingerprint+"\n", encoding="ascii")
        archive.replace(STORE / ARCHIVE)
        sidecar.replace(STORE / (ARCHIVE + ".sha256"))
        print("LOCAL",manifest["id"],fingerprint)
    finally:
        if temp.parent == STORE and not temp.is_symlink() and temp.resolve() == temp:
            shutil.rmtree(temp)


if __name__ == "__main__":
    if not __debug__ or sys.argv[1:] not in (["pack","quick"],["pack","production"]):
        raise SystemExit("Run with assertions enabled: build.py pack quick|production")
    pack(sys.argv[2])
