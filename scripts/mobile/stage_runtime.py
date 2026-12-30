import fcntl
import hashlib
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def export(source, revision, patches, staged):
    staged.mkdir()
    with subprocess.Popen(["git", "archive", revision], cwd=source, stdout=subprocess.PIPE) as archive:
        with archive.stdout:
            subprocess.run(["tar", "-xf", "-"], cwd=staged, stdin=archive.stdout, check=True)
        if archive.wait():
            sys.exit(f"Cannot export NSH {revision}")
    subprocess.run(
        ["git", "apply", "--no-index", *patches],
        cwd=staged,
        env=dict(os.environ, GIT_CEILING_DIRECTORIES=str(staged.parent)),
        check=True,
    )


def select_runtime(source, revision, runtime, patches, dest):
    with tempfile.TemporaryDirectory(dir=runtime.parent, prefix=".nsh-") as tmp:
        fresh = not dest.is_dir()
        if fresh:
            staged = Path(tmp) / "source"
            export(source, revision, patches, staged)
        else:
            staged = dest
        times = None
        if fresh and not os.path.lexists(runtime):
            cmd = ["git", "show", "-s", "--format=%ct", revision]
            stamp = int(subprocess.check_output(cmd, cwd=source))
            times = (stamp, stamp)
        for path in (staged / "crates").rglob("*"):
            if path.is_file() and not path.is_symlink():
                os.utime(path, times)
        if fresh:
            staged.rename(dest)
        link = Path(tmp) / "runtime"
        link.symlink_to(dest.name)
        if runtime.is_dir() and not runtime.is_symlink():
            previous = runtime.with_suffix(".previous")
            runtime.rename(previous)
            print(f"Previous NSH runtime saved at {previous}", file=sys.stderr)
        link.replace(runtime)


def main():
    source, revision, runtime_arg, *patches = sys.argv[1:]
    runtime = Path(runtime_arg)
    digest = hashlib.sha256(f"{revision}\n".encode())
    for patch in patches:
        digest.update(Path(patch).read_bytes())
    key = digest.hexdigest()
    dest = runtime.with_name(f"nsh-{key}")

    def selected():
        return runtime.exists() and dest.is_dir() and runtime.samefile(dest)

    while True:
        fcntl.flock(sys.stdin, fcntl.LOCK_SH)
        if selected():
            print(key)
            return
        try:
            fcntl.flock(sys.stdin, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            time.sleep(0.2)
            continue
        if not selected():
            select_runtime(source, revision, runtime, patches, dest)


if __name__ == "__main__":
    main()
