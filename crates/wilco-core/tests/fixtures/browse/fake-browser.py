"""A stand-in for Chromium in the launch tests: reads CDP on fd 3, answers on fd 4. On Windows
it reads and answers on the pipe handles --remote-debugging-io-pipes=<read>,<write> names, as
Chromium does there.

Its options are arguments, since launch passes the browser almost no environment:
--fake-pids=<file>: gets this process's pid, its forked sleeping child's, and that of a child
that leaves the group with setsid and names the profile, as Chromium's crashpad does.
--fake-env=<file>: gets this process's environment as JSON.
--fake-profile: writes "<profile>/Local State" and takes the profile's lock as Chromium does,
letting the lock go when it is closed.
--fake-silent: never answers.
--fake-answers: answers every other call with an empty result, enough to open the crew on it.
--fake-log=<file>: gets each call's method, one a line, as it comes.
--fake-cookie=<value>: Storage.getCookies answers with one cookie for linia.test holding it.
--fake-refuse=<method>: that method is answered with an error.
--fake-close-takes=<secs>: on Browser.close, writes "<profile>/Default/Cookies" that long after
answering, then ends, as Chromium finishes writing a profile.
--fake-start-takes=<secs>: waits that long before it starts, as a slow Chromium does.
--fake-lock: never lets the profile's lock go, as a killed Chromium leaves it.
"""
import json, os, sys, time

def opt(name):
    return next((a.split("=", 1)[1] for a in sys.argv[1:] if a.startswith(name + "=")), None)


profile = opt("--user-data-dir")
if opt("--fake-start-takes"):
    time.sleep(float(opt("--fake-start-takes")))
CDP_IN, CDP_OUT = 3, 4
if opt("--remote-debugging-io-pipes"):
    import msvcrt
    r, w = (int(h) for h in opt("--remote-debugging-io-pipes").split(","))
    CDP_IN = msvcrt.open_osfhandle(r, os.O_RDONLY | os.O_BINARY)
    CDP_OUT = msvcrt.open_osfhandle(w, os.O_WRONLY | os.O_BINARY)
silent = "--fake-silent" in sys.argv
if opt("--fake-pids"):
    child = os.fork()
    if child == 0:
        os.close(3)
        os.close(4)
        time.sleep(600)
        os._exit(0)
    escaped = os.fork()
    if escaped == 0:
        os.close(3)
        os.close(4)
        os.setsid()
        os.execv(sys.executable, [sys.executable, "-I", "-c", "import time; time.sleep(600)",
                                  "--database=" + os.path.join(profile, "Crash Reports")])
    with open(opt("--fake-pids"), "w") as f:
        f.write("%d %d %d\n" % (os.getpid(), child, escaped))
if opt("--fake-env"):
    with open(opt("--fake-env"), "w") as f:
        json.dump(dict(os.environ), f)
LOCKS = ["SingletonLock", "lockfile"]
if "--fake-profile" in sys.argv:
    open(os.path.join(profile, "Local State"), "w").write("{}")
    for name in LOCKS:
        open(os.path.join(profile, name), "w").write(str(os.getpid()))

buf = b""
while True:
    chunk = os.read(CDP_IN, 65536)
    if not chunk:
        break
    buf += chunk
    while b"\0" in buf:
        msg, buf = buf.split(b"\0", 1)
        m = json.loads(msg)
        if opt("--fake-log"):
            with open(opt("--fake-log"), "a") as f:
                f.write(m["method"] + "\n")
        if silent:
            continue
        if m["method"] == "Browser.getVersion":
            os.write(CDP_OUT, json.dumps({"id": m["id"], "result": {"product": "Fake/1"}}).encode() + b"\0")
        elif m["method"] == "Browser.close":
            os.write(CDP_OUT, json.dumps({"id": m["id"], "result": {}}).encode() + b"\0")
            if opt("--fake-close-takes"):
                time.sleep(float(opt("--fake-close-takes")))
                open(os.path.join(profile, "Default", "Cookies"), "w").write("kept")
            if "--fake-profile" in sys.argv and "--fake-lock" not in sys.argv:
                for name in LOCKS:
                    os.remove(os.path.join(profile, name))
            sys.exit(0)
        elif m["method"] == opt("--fake-refuse"):
            err = {"code": -32000, "message": "Refused by the stand-in"}
            os.write(CDP_OUT, json.dumps({"id": m["id"], "error": err}).encode() + b"\0")
        elif m["method"] == "Storage.getCookies" and opt("--fake-cookie"):
            jar = [{"name": "sid", "value": opt("--fake-cookie"), "domain": "linia.test",
                    "path": "/", "expires": -1, "session": True}]
            os.write(CDP_OUT, json.dumps({"id": m["id"], "result": {"cookies": jar}}).encode() + b"\0")
        elif "--fake-answers" in sys.argv:
            os.write(CDP_OUT, json.dumps({"id": m["id"], "result": {}}).encode() + b"\0")
