import hashlib
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parents[3]
out = root / "cache" / "launcher" / "Doppely.exe"
out.parent.mkdir(parents=True,exist_ok=True)
subprocess.run(["C:/Windows/Microsoft.NET/Framework64/v4.0.30319/csc.exe", "/nologo", "/optimize+", "/target:exe", "/platform:x64", "/r:System.Web.Extensions.dll", "/r:System.IO.Compression.dll", "/r:System.IO.Compression.FileSystem.dll", "/out:"+str(out), "Launcher.cs", "Update.cs"],cwd=Path(__file__).parent,check=True)
print(out,out.stat().st_size,hashlib.sha256(out.read_bytes()).hexdigest())
