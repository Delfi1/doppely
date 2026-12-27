"""Exercise only the local update modes in a throwaway kit. Never launch fixture EXEs."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

BASE = Path(__file__).resolve().parents[2]
FILES = ("client.exe", "server.exe", "assets/Lif.png", "assets/server/rooms.json", "ui/dist/app.js", "ui/dist/vendor.js")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def kit(label):
    files = {name: name.encode() for name in FILES}
    files["assets/Lif.png"] = label.encode()
    info = dict(version="0.0.1", profile="quick", platform="win-x64", protocol=2,
                files=[dict(path=k, size=len(v), sha256=sha(v)) for k,v in files.items()])
    info["id"] = sha(json.dumps(info,sort_keys=True).encode())[:16]
    files["build.json"] = json.dumps(info,indent=2).encode()
    return files


def check(launcher):
    assert launcher.is_file()
    with tempfile.TemporaryDirectory(dir=BASE/"cache/tmp",prefix="updater-") as folder:
        root = Path(folder)
        exe = root/"Doppely.exe"
        shutil.copy2(launcher,exe)
        game = root/"game"
        archive = root/"cache/release/Doppely.zip"
        archive.parent.mkdir(parents=True)
        a,b = kit("one"),kit("two")
        for name,content in a.items():
            (game/name).parent.mkdir(parents=True,exist_ok=True)
            (game/name).write_bytes(content)

        def package(files):
            with zipfile.ZipFile(archive,"w") as out:
                for name,content in files.items():
                    out.writestr(name,content)
            archive.with_suffix(".zip.sha256").write_text(sha(archive.read_bytes()),encoding="ascii")

        def command(mode,expected,ok=True,contains=None):
            result = subprocess.run([str(exe),mode],cwd=root,stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT,timeout=25)
            assert (result.returncode==0)==ok,result.stdout
            if contains:
                assert contains.encode() in result.stdout,result.stdout
            assert {p.relative_to(game).as_posix():p.read_bytes() for p in game.rglob("*") if p.is_file()}==expected
            print("PASS",mode,"ok" if ok else "refused",contains or "")

        command("verify",a)
        command("update",a,False,"No local package")
        command("rollback",a,False,"No previous")
        package(a)
        command("update",a,True,"Already up to date")
        assert not list((root/"backups").iterdir())
        package(b)
        archive.write_bytes(b"corrupt")
        command("update",a,False,"ZIP checksum")
        package(dict(b,**{"../outside":b"bad"}))
        command("update",a,False,"Unknown or duplicate")
        assert not (root/"outside").exists()
        package(dict(b,**{"assets/Lif.png":b"bad"}))
        command("update",a,False,"SHA256 mismatch")
        package(b)
        with (root/".session").open("rb"):
            command("update",a,False)
        command("update",b,True,"Updated: assets/Lif.png")
        command("rollback",a)
        command("rollback",b)
        command("rollback",a)
        command("update",b)
        assert len(list((root/"backups").glob("game-*")))==1
        (game/"client.exe").write_bytes(b"broken")
        command("update",b,True,"damaged")
        command("rollback",a)
        command("verify",a)
        old_id=json.loads(a["build.json"])["id"]
        pending=root/"backups/rollback.txt.new"
        pending.write_text(old_id)
        game.rename(root/"backups"/("game-"+old_id))
        command("update",a,True,"Recovered")
        assert not (root/"cache/installing").exists()


if __name__=="__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    check(Path(sys.argv[1]).resolve() if len(sys.argv)>1 else BASE/"Doppely.exe")
