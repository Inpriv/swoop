#!/usr/bin/env python3
"""Checks `swoop update` against a small GitHub of its own, with stand-ins for pacman,
sudo and makepkg. Run it as a normal user; nothing on this computer is changed."""
import hashlib, http.server, json, os, shutil, signal, subprocess as sp, sys, tempfile, threading, time
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("SWOOP_BIN", ROOT + "/target/release/swoop")
only, fails = sys.argv[1:], 0
if os.geteuid() == 0: sys.exit("run this as a normal user")

DAEMON = """#!%s
import json, os, socket
p = os.environ["SWOOP_SOCKET"]; s = socket.socket(socket.AF_UNIX); s.bind(p); s.listen()
open(os.environ["T"] + "/log", "a").write("swoopd VERSION started\\n")
while True:
    c = s.accept()[0]; m = json.loads(c.makefile().readline() or "{}"); c.close()
    if m.get("cmd") == "quit": os.remove(p); break
""" % sys.executable

class World:
    def __init__(w, version="9.9.9", package=None, owner="swoop", running=False):
        w.d = tempfile.mkdtemp(); w.version = version; w.package = package
        for x in ("bin", "tools", "www", "new"): os.makedirs(f"{w.d}/{x}")
        shutil.copy(BIN, w.d + "/bin/swoop"); w.put("bin/swoopd", DAEMON.replace("VERSION", "old"))
        # What an installed update looks like.
        w.put("new/swoop", f"#!/bin/sh\necho swoop {version}\n"); w.put("new/swoopd", DAEMON.replace("VERSION", version))
        install = f'cp --remove-destination {w.d}/new/* {w.d}/bin/\n'
        w.put("tools/pacman", f'#!/bin/sh\necho "pacman $@" >> $T/log\ncase "$1" in -Qqo) {"echo " + owner if owner else "exit 1"};; -U) {install};; esac\n')
        w.put("tools/sudo", '#!/bin/sh\nexec "$@"\n')
        w.put("tools/makepkg", f'#!/bin/sh\necho "makepkg $@ in $(pwd) $(grep ^pkgver PKGBUILD) $(ls src 2>/dev/null)" >> $T/log\nmkdir -p src; touch src/built\n[ -n "$FAIL" ] && exit 4\n{install}')
        w.put("tools/systemctl", "#!/bin/sh\nexit 3\n")
        w.src = w.d + "/src"; os.makedirs(w.src + "/packaging"); w.commit(version)
        w.env = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
        w.env |= {"T": w.d, "PATH": f"{w.d}/tools:{os.environ['PATH']}", "XDG_CACHE_HOME": w.d + "/cache", "XDG_STATE_HOME": w.d, "XDG_CONFIG_HOME": w.d, "SWOOP_SOCKET": w.d + "/sock", "XDG_CURRENT_DESKTOP": "sway"}
        w.serve(); w.old = sp.Popen([w.d + "/bin/swoopd"], env=w.env) if running else None
        time.sleep(0.4 if running else 0)
    def put(w, name, text): open(f"{w.d}/{name}", "w").write(text); os.chmod(f"{w.d}/{name}", 0o755)
    def commit(w, v):
        g = lambda *a: sp.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-C", w.src, *a], check=True, capture_output=True)
        if not os.path.exists(w.src + "/.git"): g("init", "-q", "-b", "main"); open(w.src + "/.gitignore", "w").write("/packaging/src\n")
        open(w.src + "/packaging/PKGBUILD", "w").write(f"pkgname=swoop\npkgver={v}\n"); g("add", "-A"); g("commit", "-q", "-m", v)
    def serve(w):
        class H(http.server.BaseHTTPRequestHandler):
            def log_message(s, *_): pass
            def out(s, code, b, kind="text/plain"): s.send_response(code); s.send_header("content-type", kind); s.send_header("content-length", str(len(b))); s.end_headers(); s.wfile.write(b)
            def do_GET(s): s.go(b"")
            def do_POST(s): s.go(s.rfile.read(int(s.headers["content-length"])))
            def go(s, body):
                path, _, q = s.path.partition("?")
                if path == "/PKGBUILD": return s.out(200, open(w.src + "/packaging/PKGBUILD", "rb").read())
                if path == f"/releases/v{w.version}" and w.package:
                    n = f"swoop-{w.version}-1-{os.uname().machine}.pkg.tar.zst"; sha = hashlib.sha256(b"the package").hexdigest()
                    return s.out(200, json.dumps({"assets": [{"name": n, "digest": "sha256:" + sha, "browser_download_url": f"http://127.0.0.1:{w.port}/{n}"}]}).encode())
                if path.endswith(".zst"): return s.out(200, w.package)
                if path.startswith("/repo.git/"):
                    e = {**os.environ, "GIT_PROJECT_ROOT": w.src + "/.git", "GIT_HTTP_EXPORT_ALL": "1", "PATH_INFO": path[9:], "QUERY_STRING": q, "REQUEST_METHOD": s.command, "CONTENT_TYPE": s.headers.get("content-type", ""), "CONTENT_LENGTH": str(len(body)), "HTTP_CONTENT_ENCODING": s.headers.get("content-encoding", ""), "GIT_PROTOCOL": s.headers.get("git-protocol", "")}
                    head, _, data = sp.run(["git", "http-backend"], input=body, env=e, capture_output=True).stdout.partition(b"\r\n\r\n")
                    kind = next(l.split(b": ")[1].decode() for l in head.split(b"\r\n") if l.lower().startswith(b"content-type")); return s.out(200, data, kind)
                s.out(404, b"")
        w.web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); w.port = w.web.server_port; w.env["SWOOP_UPDATE_FROM"] = f"http://127.0.0.1:{w.port}"
        threading.Thread(target=w.web.serve_forever, daemon=True).start()
    def run(w, *a, stdin=None, **env):
        r = sp.run([w.d + "/bin/swoop", "update", *a], env=w.env | env, input=stdin, capture_output=True, text=True, timeout=60)
        return r.returncode, r.stdout + r.stderr
    def log(w): return open(w.d + "/log").read() if os.path.exists(w.d + "/log") else ""
    def close(w):
        w.web.shutdown()
        sp.run([sys.executable, "-c", "import os,socket;s=socket.socket(socket.AF_UNIX);s.connect(os.environ['SWOOP_SOCKET']);s.sendall(b'{\"cmd\":\"quit\"}\\n')"], env=w.env, stderr=sp.DEVNULL)
        shutil.rmtree(w.d, ignore_errors=True)

def up_to_date(new):
    v = sp.run([BIN, "--version"], capture_output=True, text=True).stdout.split()[1]; w = new(version=v)
    assert w.run("-y") == (0, f"Swoop {v} is the newest version\n"), w.run("-y"); assert "makepkg" not in w.log()
def only_looks(new):
    w = new(); c, o = w.run("--check"); assert c == 0 and "9.9.9 is out" in o and not w.log(), o + w.log()
def ready_made(new):
    w = new(package=b"the package", running=True); c, o = w.run("-y"); l = w.log()
    assert c == 0 and "Swoop is now 9.9.9" in o, o
    assert "pacman -U --noconfirm" in l and "makepkg" not in l, l
    assert l.index("old started") < l.index("pacman -U") < l.index("9.9.9 started"), l
    assert w.old.wait(5) == 0 and not [f for f in os.listdir(w.d + "/cache/swoop") if f.endswith(".zst")]
def tampered(new):
    w = new(package=b"something else"); c, o = w.run("-y")
    assert c == 1 and "not the one that was published" in o and "pacman -U" not in w.log(), o + w.log()
    assert not os.listdir(w.d + "/cache/swoop")
def from_source(new):
    w = new(); c, o = w.run("-y"); l = w.log()
    assert c == 0 and "Swoop is now 9.9.9" in o and "swoopd" not in l, o + l
    assert "makepkg -sif --nocheck --noconfirm" in l and "/cache/swoop/source/packaging pkgver=9.9.9" in l, l
    # The next one starts from what the last one left.
    shutil.copy(BIN, w.d + "/bin/x"); os.replace(w.d + "/bin/x", w.d + "/bin/swoop"); w.version = "9.9.10"; w.commit("9.9.10")
    w.put("new/swoop", "#!/bin/sh\necho swoop 9.9.10\n"); c, o = w.run("-y")
    assert c == 0 and "Swoop is now 9.9.10" in o and "pkgver=9.9.10 built" in w.log(), o + w.log()
def build_fails(new):
    w = new(running=True); c, o = w.run("-y", FAIL="1")
    assert c == 1 and "makepkg stopped with an error" in o and "9.9.9 started" not in w.log() and w.old.poll() is None, o
def asks_first(new):
    w = new(); c, o = w.run(stdin=""); assert c == 1 and "add -y" in o and "makepkg" not in w.log(), o
    for say, did in (("n\n", False), ("\n", True)):
        m, s = os.openpty(); p = sp.Popen([w.d + "/bin/swoop", "update"], env=w.env, stdin=s, stdout=s, stderr=s); time.sleep(0.8); os.write(m, say.encode()); assert p.wait(20) == 0
        assert ("makepkg" in w.log()) == did, say
def other_install(new):
    w = new(owner=None); c, o = w.run("-y"); assert c == 1 and "not installed as a package" in o, o

for name, f in list(globals().items()):
    if not callable(f) or name == "World" or getattr(f, "__module__", "") != "__main__" or only and name not in only: continue
    made = []
    def new(**k): made.append(World(**k)); return made[-1]
    try: f(new); print("pass ", name)
    except Exception as e: fails += 1; print("FAIL ", name, "\n     ", type(e).__name__, str(e)[:900])
    for w in made: w.close()
print("\nall good" if not fails else f"\n{fails} failed"); sys.exit(bool(fails))
