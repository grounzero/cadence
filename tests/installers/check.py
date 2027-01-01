#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test install.sh or install.ps1 by its exit code and by the files it leaves, never by its words.

    python3 tests/installers/check.py sh|ps1 full|light|source [CHECK...]

`full` runs every check, or those named, on releases served from this machine, `light` installs the
real release, runs again and uninstalls, and `source` builds the newest +n tag.

install.sh is piped into bash, because that is how the README has users run it.
"""
import hashlib
import http.server
import itertools
import os
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
HERE = pathlib.Path(__file__).resolve().parent
RELEASES = "https://github.com/grounzero/cadence/releases"
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
# What the installers return, as they define it at their start.
STOPPED, NOT_THE_RELEASE, NOT_DOWNLOADED, CANNOT_RUN = 1, 3, 4, 5
OLD, NEW = "1.0.0", "2.0.0"
NODES = "123456"


class Failed(Exception):
    """A check found something other than what it wanted."""


def want(true, words):
    if not true:
        raise Failed(words)


# --- The server ---------------------------------------------------------------------------------


class Server(http.server.ThreadingHTTPServer):
    """Serves files from memory, refuses some with a 503, and remembers every request."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Answer)
        self.files, self.refusals, self.asked = {}, {}, []
        self.url = f"http://127.0.0.1:{self.server_address[1]}"
        threading.Thread(target=self.serve_forever, daemon=True).start()


class Answer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        server = self.server
        server.asked.append(self.path)
        left = server.refusals.get(self.path, 0)
        if left:
            server.refusals[self.path] = left - 1
            self.send_error(503)
        elif self.path.startswith("/latest/"):
            self.send_response(302)
            self.send_header("Location", f"{RELEASES}/tag/{self.path[len('/latest/'):]}")
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif self.path in server.files:
            body = server.files[self.path]
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_error(404)

    def log_message(self, *_):
        pass


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sums(files):
    return "".join(f"{digest(data)}  {name}\n" for name, data in files.items()).encode()


# --- One installer, run in folders of its own ---------------------------------------------------


class Machine:
    """A user's folders with nothing in them, and the installer under test."""

    def __init__(self, tests):
        self.tests = tests
        self.home = pathlib.Path(tempfile.mkdtemp(dir=tests.work))
        self.starts = self.home / "starts.txt"
        self.env = {"STAND_IN_STARTS": str(self.starts)}
        if WINDOWS:
            self.env["LOCALAPPDATA"] = str(self.home)
            self.default = self.data = self.home / "Cadence"
        else:
            self.env |= {"HOME": str(self.home), "SHELL": "/bin/bash"}
            self.default = self.home / ".local" / "bin"
            self.data = self.home / ".local" / "share" / "cadence"
        self.state = self.data / "install-state"
        self.binary = self.default / f"cadence{EXE}"

    def run(self, *args, release=None, latest=NEW, gh=True, shell=None, piped=None, **env):
        """Runs the installer with --yes, on a release this machine serves if one is named."""
        tests = self.tests
        piped = tests.piped if piped is None else piped
        every = os.environ | self.env | env
        if release is not None:
            every["CADENCE_RELEASES_URL"] = f"{tests.server.url}/{release}"
            every["CADENCE_LATEST_URL"] = f"{tests.server.url}/latest/{latest}"
            args = (*args, "--test-urls")
        if gh and tests.gh:
            every["PATH"] = f"{tests.gh}{os.pathsep}{every['PATH']}"
        command = [shell or tests.command[0], *tests.command[1:], "--yes", *map(str, args)]
        # A file and not a pipe, because a program the installer failed to stop would hold a pipe
        # open, and the test would wait for it instead of failing.
        with tempfile.TemporaryFile() as said:
            done = subprocess.run(
                command, cwd=ROOT, env=every, input=piped, timeout=1500,
                stdout=said, stderr=subprocess.STDOUT, check=False,
            )
            said.seek(0)
            words = said.read().decode(errors="replace")
        tests.said.append(f"$ {' '.join(map(str, args))}\n{words}(exit {done.returncode})")
        return done.returncode

    def was_run(self, path):
        lines = self.starts.read_text().splitlines() if self.starts.exists() else []
        return any(os.path.samefile(path, line) for line in lines if os.path.exists(line))

    def on_path(self):
        """Whether the PATH of a new terminal holds the default folder."""
        if WINDOWS:
            return str(self.default) in (user_path()[0] or "").split(";")
        profile = self.home / ".bashrc"
        return profile.exists() and str(self.default) in profile.read_text()

    def left(self):
        """Every file and folder the installer left, by name."""
        return sorted(str(p.relative_to(self.home)) for p in self.home.rglob("*") if "adence" in p.name)


class Tests:
    def __init__(self, script):
        self.work = pathlib.Path(tempfile.mkdtemp(dir=os.environ.get("RUNNER_TEMP")))
        self.said, self.gh = [], None
        if script == "ps1":
            self.command = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "install.ps1"]
            self.piped = b""
        else:
            # Windows has a bash of its own that starts WSL, so Git's is named in full.
            self.command = [r"C:\Program Files\Git\bin\bash.exe" if WINDOWS else "bash", "-s", "--"]
            self.piped = (ROOT / "install.sh").read_bytes()

    # --- What the server holds ------------------------------------------------------------------

    def prepare(self):
        """Builds the stand-ins and serves a good release of each version."""
        self.server = Server()
        system = {"Linux": "linux", "Windows": "windows"}[platform.system()]
        self.builds = [f"{system}-x86-64-{build}" for build in ("avx512", "avx2", "generic")]
        self.good = {}
        for version in (OLD, NEW):
            made = self.work / f"stand-in{EXE}"
            told = {"STAND_IN_VERSION": version, "STAND_IN_NODES": NODES}
            # Run outside the repository, or rustup would first install the toolchain it pins.
            subprocess.run(
                ["rustc", "--edition=2024", HERE / "stand_in.rs", "-o", made],
                cwd=self.work, env=os.environ | told, check=True,
            )
            program = made.read_bytes()
            # Each build ends in its own name, so that a test can tell which one was installed.
            files = {self.file(version, b): program + b.encode() for b in self.builds}
            self.good[version] = files | {"bench.txt": f"{NODES}\n".encode()}
            self.serve("good", version, self.good[version])
        self.gh = self.work / "gh"
        self.gh.mkdir()
        shutil.copy(made, self.gh / f"gh{EXE}")

    def file(self, version, build):
        return f"cadence-{version}-{build}{EXE}"

    def serve(self, release, version, files, listed=None):
        """Serves a release, with a SHA256SUMS for these files or the one given."""
        files = files | {"SHA256SUMS": sums(files) if listed is None else listed}
        for name, data in files.items():
            self.server.files[f"/{release}/{version}/{name}"] = data

    def programs(self, version):
        return {name: data for name, data in self.good[version].items() if name != "bench.txt"}

    def is_version(self, machine, version):
        held = machine.binary.read_bytes() if machine.binary.exists() else b""
        return held in self.programs(version).values()

    def installed(self, version, **told):
        """A machine that already holds a version."""
        machine = Machine(self)
        code = machine.run("--version", version, release="good", **told)
        want(code == 0 and self.is_version(machine, version), f"{version} was not installed, exit {code}")
        return machine

    def refused(self, release, expected, **told):
        """Runs a release that must be refused with this exit code and leave no binary."""
        machine = Machine(self)
        code = machine.run(release=release, **told)
        want(code == expected, f"{release}: exit {code}, not {expected}")
        want(not machine.binary.exists(), f"{release}: a binary was installed")
        return machine

    # --- The checks -----------------------------------------------------------------------------

    def real_release(self):
        """The real release installs, moves to another folder, changes nothing when run again, and uninstalls."""
        machine = Machine(self)
        before = user_path()
        first = machine.home / "first"
        for folder in (first, machine.default):
            code = machine.run("--prefix", folder, gh=False)
            want(code == 0 and (folder / machine.binary.name).exists(), f"the install in {folder} gave exit {code}")
        want(not (first / machine.binary.name).exists(), "the move left the first copy behind")
        version = latest_release()
        listed = fetch(f"{RELEASES}/download/{version}/bench.txt").decode().strip()
        answers(machine.binary, f"Cadence {version}", listed)
        held = (machine.binary.stat().st_mtime_ns, machine.state.read_bytes(), user_path())
        code = machine.run(gh=False)
        now = (machine.binary.stat().st_mtime_ns, machine.state.read_bytes(), user_path())
        want(code == 0 and now == held, f"a second run gave exit {code}, or changed the install")
        code = machine.run("--uninstall")
        want(code == 0 and not machine.left(), f"the uninstall gave exit {code} and left {machine.left()}")
        want(user_path() == before, "the uninstall did not put the PATH back")

    def upgrade(self):
        """An older version is upgraded to the latest."""
        machine = self.installed(OLD)
        code = machine.run(release="good")
        want(code == 0 and self.is_version(machine, NEW), f"the upgrade gave exit {code}")

    def no_downgrade(self):
        """An older release is installed only when it is asked for by name."""
        machine = self.installed(NEW)
        code = machine.run(release="good", latest=OLD)
        want(code == STOPPED and self.is_version(machine, NEW), f"an older latest release gave exit {code}")
        code = machine.run("--version", OLD, release="good")
        want(code == 0 and self.is_version(machine, OLD), f"--version {OLD} gave exit {code}")

    def corrupt_binary(self):
        """A binary that is not the one listed is refused."""
        files = self.good[NEW]
        changed = {name: data + b"x" for name, data in self.programs(NEW).items()}
        self.serve("corrupt", NEW, files | changed, listed=sums(files))
        self.refused("corrupt", NOT_THE_RELEASE)

    def damaged_sums(self):
        """A checksum file that is missing, or that lists no checksum for the binary, is refused."""
        files = self.good[NEW]
        damaged = {
            "no-binary": sums({"bench.txt": files["bench.txt"]}),
            "not-hex": re.sub(rb"(?m)^[0-9a-f]{64}(?=  cadence)", b"z" * 64, sums(files)),
            "web-page": b"<!DOCTYPE html>\n<html><body>Sign in to continue</body></html>\n",
        }
        for release, listed in damaged.items():
            self.serve(release, NEW, files, listed=listed)
            self.refused(release, NOT_THE_RELEASE)
        self.serve("no-sums", NEW, files)
        del self.server.files[f"/no-sums/{NEW}/SHA256SUMS"]
        self.refused("no-sums", NOT_THE_RELEASE)

    def wrong_bench(self):
        """A binary whose bench or name is not the release's is refused."""
        self.serve("wrong-bench", NEW, self.good[NEW] | {"bench.txt": b"123457\n"})
        self.refused("wrong-bench", NOT_THE_RELEASE)
        old = {self.file(NEW, b): self.good[OLD][self.file(OLD, b)] for b in self.builds}
        self.serve("wrong-name", NEW, self.good[NEW] | old)
        self.refused("wrong-name", NOT_THE_RELEASE)

    def attestation(self):
        """A refusal by gh stops the install, and a gh that cannot check does not."""
        listed = "https://api.github.com/repos/grounzero/cadence/attestations/sha256:0f0f?per_page=30"
        for words in ('Error: verifying with issuer "sigstore.dev"', f"Error: HTTP 404: Not Found ({listed})"):
            self.refused("good", NOT_THE_RELEASE, STAND_IN_GH=words)
        # With no words the stand-in returns 4, as gh does when it is not signed in.
        self.installed(NEW)
        for words in (
            "Error: failed to fetch attestations from grounzero/cadence: dial tcp: lookup api.github.com: no such host",
            'unknown command "attestation" for "gh"',
            "Error: an answer no gh has given",
        ):
            self.installed(NEW, STAND_IN_GH=words)

    def other_server(self):
        """Another download server is refused unless --test-urls allows it, and is never asked."""
        for name in ("RELEASES", "LATEST", "TABLES"):
            self.server.asked.clear()
            machine = Machine(self)
            code = machine.run(**{f"CADENCE_{name}_URL": f"{self.server.url}/good"})
            want(code == STOPPED and not machine.binary.exists(), f"CADENCE_{name}_URL gave exit {code}")
            want(not self.server.asked, f"CADENCE_{name}_URL: the server was asked for {self.server.asked}")

    def cannot_run(self):
        """A build that cannot run gives way to the generic one, and if none runs it stops."""
        machine = self.installed(NEW, STAND_IN="avx512=stops,avx2=stops")
        generic = self.good[NEW][self.file(NEW, self.builds[-1])]
        want(machine.binary.read_bytes() == generic, "the generic build was not the one installed")
        self.refused("good", CANNOT_RUN, STAND_IN="=stops")

    def never_answers(self):
        """A program that never answers is stopped, with everything it started."""
        child = self.work / "child.txt"
        self.refused("good", CANNOT_RUN, STAND_IN="=hangs", STAND_IN_CHILD=str(child))
        number = child.read_text()
        for _ in range(20):
            if not is_alive(number):
                return
            time.sleep(0.5)
        raise Failed(f"its child, process {number}, is still running")

    def foreign_file(self):
        """A file the installer did not put there is neither run nor replaced unasked."""
        machine = Machine(self)
        machine.default.mkdir(parents=True)
        shutil.copy(self.gh / f"gh{EXE}", machine.binary)
        held = machine.binary.read_bytes()
        code = machine.run(release="good")
        want(code == STOPPED, f"exit {code}")
        want(not machine.was_run(machine.binary), "the file was run")
        want(machine.binary.read_bytes() == held, "the file was replaced")
        subprocess.run([machine.binary, "bench"], env=os.environ | machine.env, check=True)
        want(machine.was_run(machine.binary), "a start of the file is not written down, so this shows nothing")
        code = machine.run("--update", release="good")
        want(code == 0 and self.is_version(machine, NEW), f"--update gave exit {code}")

    def move(self, change=b""):
        """Installs a version, adds to its binary if asked, and installs the next in another folder."""
        machine = self.installed(OLD)
        first = machine.binary
        held = first.read_bytes() + change
        first.write_bytes(held)
        want(machine.on_path(), "the install added nothing to the PATH, so this shows nothing")
        machine.binary = machine.home / "second" / first.name
        code = machine.run("--prefix", machine.binary.parent, "--keep-log", release="good")
        want(code == 0 and self.is_version(machine, NEW), f"the move gave exit {code}")
        return machine, first, held

    def moved(self):
        """An install in another folder takes the place of the one before it, and keeps its log if asked."""
        machine, first, _ = self.move()
        want(not first.exists() and not machine.on_path(), "the first copy, or its PATH entry, is still there")
        want(any(machine.home.rglob("install-*.log")), "--keep-log kept no log")
        code = machine.run("--uninstall")
        want(code == 0 and not machine.left(), f"the uninstall gave exit {code} and left {machine.left()}")

    def kept(self):
        """A copy changed since its install is kept when another takes its place, and at the uninstall."""
        machine, first, held = self.move(change=b"x")
        want(first.exists() and first.read_bytes() == held, "the move removed or wrote over the changed copy")
        code = machine.run("--uninstall")
        want(code == 0 and not machine.binary.exists(), f"the uninstall gave exit {code}, or left the new copy")
        want(first.exists() and first.read_bytes() == held, "the uninstall removed or wrote over the changed copy")
        want(machine.on_path(), "the uninstall took the kept copy off the PATH")
        want(not machine.state.exists(), "the uninstall left its record")

    def failed_download(self):
        """A failed download is tried again, and one that goes on failing stops the run."""
        paths = [f"/good/{NEW}/{name}" for name in self.good[NEW]] + [f"/good/{NEW}/SHA256SUMS"]
        self.server.refusals = dict.fromkeys(paths, 1)
        self.installed(NEW)
        self.server.refusals = dict.fromkeys(paths, 1000)
        self.server.asked.clear()
        self.refused("good", NOT_DOWNLOADED)
        self.server.refusals = {}
        tries = self.server.asked.count(paths[-1])
        want(tries == 4, f"the checksum file was asked for {tries} times, not 4")

    def uninstall(self):
        """Uninstall removes what the installer made and leaves a PATH line written by hand."""
        machine = Machine(self)
        profile = machine.home / ".bashrc"
        by_hand = f'# my own\nexport PATH="{machine.default}:$PATH"\n'
        if not WINDOWS:
            profile.write_text(by_hand)
        before = user_path()
        code = machine.run(release="good")
        want(code == 0, f"the install gave exit {code}")
        changed = user_path() != before if WINDOWS else profile.read_text() != by_hand
        want(changed, "the install added nothing to the PATH, so this shows nothing")
        code = machine.run("--uninstall")
        want(code == 0 and not machine.left(), f"the uninstall gave exit {code} and left {machine.left()}")
        # On Windows PowerShell keeps files of its own beside Cadence's.
        want(WINDOWS or {p.name for p in machine.home.rglob("*")} <= {profile.name, machine.starts.name},
             "the uninstall left a folder that the install made")
        want(user_path() == before, "the uninstall did not put the user PATH back")
        want(WINDOWS or profile.read_text() == by_hand, "the uninstall changed what was written by hand")

    def windows_path(self):
        """The Windows user PATH keeps its type and its unexpanded variables."""
        import winreg

        before = user_path()
        try:
            for kind, value in ((winreg.REG_EXPAND_SZ, r"%USERPROFILE%\tools;C:\Tools"), (winreg.REG_SZ, r"C:\Tools")):
                set_user_path(value, kind)
                machine = Machine(self)
                code = machine.run(release="good")
                added = (f"{value};{machine.default}", kind)
                want(code == 0 and user_path() == added, f"exit {code}, and the PATH is {user_path()}")
                code = machine.run("--uninstall")
                want(code == 0 and user_path() == (value, kind), f"exit {code}, and the PATH is {user_path()}")
        finally:
            set_user_path(*before)

    def tables(self):
        """A tablebase list that names a path outside its folder is refused."""
        sides = [""] + ["".join(c) for n in (1, 2, 3) for c in itertools.combinations_with_replacement("QRBNP", n)]
        names = [f"K{w}vK{b}" for w in sides for b in sides if 1 <= len(w + b) <= 3][:145]
        listed = {}
        for name in names:
            for kind, folder in (("rtbw", "wdl"), ("rtbz", "dtz")):
                data = f"{name}.{kind}".encode()
                self.server.files[f"/tables/3-4-5-{folder}/{name}.{kind}"] = data
                listed[f"{name}.{kind}"] = data
        self.server.files["/tables/sha256"] = sums(listed)
        # The path is short enough to pass for a table of five pieces, so only the check of names stops it.
        first = next(iter(listed))
        outside = {"../K.rtbw" if name == first else name: data for name, data in listed.items()}
        self.server.files["/outside/sha256"] = sums(outside)
        self.server.files["/outside/K.rtbw"] = listed[first]
        machine = self.installed(NEW)
        for release, expected, count in (("outside", NOT_THE_RELEASE, 0), ("tables", 0, len(listed))):
            code = machine.run("--tables", release="good", CADENCE_TABLES_URL=f"{self.server.url}/{release}")
            held = len(list(machine.home.rglob("*.rtb*")))
            want(code == expected and held == count, f"{release}: exit {code}, with {held} tables")

    def cut_short(self):
        """A script whose download broke off does nothing."""
        lines = self.piped.splitlines(keepends=True)
        for count in (*range(50, len(lines), 50), len(lines) - 1):
            machine = Machine(self)
            code = machine.run(release="good", piped=b"".join(lines[:count]))
            left = machine.left()
            want(code != 0 and not left, f"its first {count} lines gave exit {code} and left {left}")

    def other_shell(self):
        """A shell that is not bash stops before it does anything."""
        machine = Machine(self)
        code = machine.run(release="good", shell="dash")
        want(code == STOPPED and not machine.left(), f"exit {code}, and it left {machine.left()}")

    def source(self):
        """--source builds the newest +n tag, which calls itself by its commit and passes its bench."""
        listed = git("ls-remote", "--tags", "https://github.com/grounzero/cadence.git")
        # An annotated tag is listed twice, and its second line names the commit.
        lines = re.findall(r"(?m)^(\w{40})\trefs/tags/(\d+\.\d+\.\d+\+\d+)(?:\^\{\})?$", listed)
        based = {tag: at for at, tag in lines}
        want(based, "the repository has no +n tag")
        tag = max(based, key=lambda tag: [int(n) for n in re.split(r"[.+]", tag)])
        machine = Machine(self)
        # The build takes the Rust this machine has, so only the installer's own folders are new.
        home = pathlib.Path.home()
        rust = {"RUSTUP_HOME": home / ".rustup", "CARGO_HOME": home / ".cargo"}
        code = machine.run("--source", "--version", tag, **{k: os.environ.get(k, str(v)) for k, v in rust.items()})
        want(code == 0 and machine.binary.exists(), f"the build of {tag} gave exit {code}")
        bench = fetch(f"https://raw.githubusercontent.com/grounzero/cadence/{based[tag]}/bench.txt")
        answers(machine.binary, f"Cadence {tag.split('+')[0]}-dev-{based[tag][:7]}", bench.decode().strip())


# --- Helpers ------------------------------------------------------------------------------------


def tried(ask):
    """Asks again after a failure, because a runner can lose its network for a moment."""
    for wait in (3, 10, 30):
        try:
            return ask()
        except (OSError, subprocess.SubprocessError):
            time.sleep(wait)
    return ask()


def git(*args):
    return tried(lambda: subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout)


def fetch(url):
    return tried(lambda: urllib.request.urlopen(url, timeout=60).read())


def latest_release():
    """The version that GitHub's latest release redirects to."""
    return tried(lambda: urllib.request.urlopen(f"{RELEASES}/latest", timeout=60).url.rsplit("/", 1)[1])


def answers(binary, name, nodes):
    """Wants an installed engine to give this name and to count these nodes in its bench."""
    said = subprocess.run([binary], input="uci\nquit\n", capture_output=True, text=True, check=True).stdout
    want(f"id name {name}" in said.splitlines(), f"the binary does not call itself {name}")
    said = subprocess.run([binary, "bench"], capture_output=True, text=True, check=True).stdout
    got = said.split("\n")[-2].split()[0]
    want(got == nodes, f"the bench counts {got} nodes and the release says {nodes}")


def is_alive(number):
    if WINDOWS:
        listed = subprocess.run(["tasklist", "/FI", f"PID eq {number}"], capture_output=True, text=True, check=True)
        return number in listed.stdout.split()
    return subprocess.run(["ps", "-p", number], capture_output=True, check=False).returncode == 0


def user_path():
    """The Windows user PATH as the registry holds it, less any empty entry, with its type."""
    if not WINDOWS:
        return None
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
        try:
            value, kind = winreg.QueryValueEx(key, "Path")
        except FileNotFoundError:
            return None, None
        return ";".join(entry for entry in value.split(";") if entry), kind


def set_user_path(value, kind):
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment", access=winreg.KEY_SET_VALUE) as key:
        if value is not None:
            winreg.SetValueEx(key, "Path", 0, kind, value)
        else:
            winreg.DeleteValue(key, "Path")


def main():
    script, what, *named = sys.argv[1:]
    tests = Tests(script)
    checks = {"light": [tests.real_release], "source": [tests.source]}.get(what)
    if checks is None:
        tests.prepare()
        checks = [
            tests.real_release, tests.upgrade, tests.no_downgrade, tests.corrupt_binary, tests.damaged_sums,
            tests.wrong_bench, tests.attestation, tests.other_server, tests.cannot_run, tests.never_answers,
            tests.foreign_file, tests.moved, tests.kept, tests.failed_download, tests.uninstall, tests.tables,
        ]
        checks += [tests.windows_path] if WINDOWS else []
        checks += [tests.cut_short, tests.other_shell] if script == "sh" else []
    checks = [check for check in checks if not named or check.__name__ in named]
    failed = []
    for check in checks:
        tests.said, start = [], time.monotonic()
        try:
            check()
            result = "passed"
        except (Failed, OSError, subprocess.SubprocessError) as error:
            failed.append(check.__name__)
            result = f"FAILED: {error}"
            print("\n".join(tests.said))
        print(f"{check.__name__}: {result}, {time.monotonic() - start:.0f} s. {check.__doc__}", flush=True)
    if failed:
        sys.exit(f"::error::{len(failed)} of {len(checks)} failed: {', '.join(failed)}")
    print(f"all {len(checks)} passed" if checks else sys.exit("no check has that name"))


if __name__ == "__main__":
    main()
