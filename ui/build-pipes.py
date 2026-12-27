"""Connect the unmodified esbuild service and CLI via anonymous Windows pipes."""
import os
import subprocess
import sys

node, exe, version = sys.argv[1:]
args = [f"--service={version}", "--ping"]
with subprocess.Popen([exe, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as service:
    try:
        build = subprocess.Popen(
            [node, "build-prod.mjs", "--connected", "build", "--prod"],
            stdin=service.stdout, stdout=service.stdin,
            env=dict(os.environ, DOPPELY_ESBUILD=exe, DOPPELY_SERVICE=" ".join(args)),
        )
        service.stdin.close()
        service.stdout.close()
        status = build.wait()
        sys.exit(status or service.wait(timeout=10))
    finally:
        if service.poll() is None:
            service.kill()
