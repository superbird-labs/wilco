"""The Browse prove-it runner (spec, Order of building, step 0). Python stdlib only.

check: drives a fresh Chromium over --remote-debugging-pipe against fixture sites
(*.test names served by a recording proxy on 127.0.0.1) and prints PASS/FAIL per item.
Run by tools/browse-spike.sh inside bwrap --unshare-net on a private headless sway.

google | site <url>: the owner's manual modes (real network, a nested sway on his
desktop). Nothing is sent on the pipe until he presses Enter; sessions stay in memory.
"""
import ipaddress, json, os, shutil, socket, socketserver, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler

# fds 3 and 4 stay held by /dev/null between launches, so no socket ever lands there and gets clobbered
import fcntl
_null = fcntl.fcntl(os.open(os.devnull, os.O_RDWR), fcntl.F_DUPFD_CLOEXEC, 10)
for _fd in (3, 4):
    os.dup2(_null, _fd, inheritable=False)

BROWSER = "/usr/lib/chromium/chromium"  # the real binary: the /usr/bin/chromium wrapper adds the person's chromium-flags.conf


def flags(profile, proxy_port):
    """The spec's launch flags (The browser), and nothing else but --user-data-dir."""
    return [
        "--user-data-dir=" + profile,
        "--remote-debugging-pipe",
        "--ozone-platform=wayland",
        "--no-first-run", "--no-default-browser-check", "--disable-sync",
        "--password-store=basic",
        "--proxy-server=127.0.0.1:%d" % proxy_port, "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--deny-permission-prompts",
    ] + os.environ.get("SPIKE_EXTRA_FLAGS", "").split()


# ---------------------------------------------------------------- the pipe

class Browser:
    def __init__(self, proxy_port, url=None):
        self.profile = tempfile.mkdtemp(prefix="wilco-browse-", dir=os.environ["XDG_RUNTIME_DIR"])
        os.chmod(self.profile, 0o700)
        cmd_r, cmd_w = os.pipe()
        res_r, res_w = os.pipe()
        hi = [os.dup(f) for f in (cmd_r, res_w)]  # out of the way of 3 and 4
        for f in (cmd_r, res_w):
            os.close(f)
        os.dup2(hi[0], 3)  # inheritable: pass_fds keeps them open in the child
        os.dup2(hi[1], 4)
        for f in hi:
            os.close(f)
        self.err = open(os.path.join(os.environ["XDG_RUNTIME_DIR"], "chromium-%d.log" % time.time_ns()), "wb")
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen([BROWSER] + flags(self.profile, proxy_port) + ([url] if url else []),
                                     pass_fds=(3, 4), stdin=subprocess.DEVNULL, stdout=self.err,
                                     stderr=self.err, start_new_session=True)
        for fd in (3, 4):
            os.dup2(_null, fd, inheritable=False)
        self.out, self.inp = cmd_w, res_r
        self.next, self.waiting, self.events = 0, {}, []
        self.lock = threading.Condition()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        buf = b""
        while True:
            try:
                chunk = os.read(self.inp, 65536)
            except OSError:
                chunk = b""
            if not chunk:
                with self.lock:
                    self.closed = True
                    self.lock.notify_all()
                return
            buf += chunk
            while b"\0" in buf:
                msg, buf = buf.split(b"\0", 1)
                m = json.loads(msg)
                with self.lock:
                    if "id" in m:
                        self.waiting[m["id"]] = m
                    else:
                        self.events.append(m)
                    self.lock.notify_all()

    closed = False

    def send(self, method, params=None, session=None, timeout=15):
        with self.lock:
            self.next += 1
            i = self.next
        m = {"id": i, "method": method, "params": params or {}}
        if session:
            m["sessionId"] = session
        os.write(self.out, json.dumps(m).encode() + b"\0")
        end = time.monotonic() + timeout
        with self.lock:
            while i not in self.waiting:
                if self.closed:
                    raise RuntimeError("the browser closed its pipe during " + method)
                left = end - time.monotonic()
                if left <= 0:
                    raise RuntimeError("no answer to %s in %d s" % (method, timeout))
                self.lock.wait(left)
            m = self.waiting.pop(i)
        if "error" in m:
            raise RuntimeError("%s: %s" % (method, m["error"].get("message")))
        return m["result"]

    def tab(self, url="about:blank"):
        tid = self.send("Target.createTarget", {"url": url})["targetId"]
        return self.send("Target.attachToTarget", {"targetId": tid, "flatten": True})["sessionId"]

    def eval(self, s, expr, timeout=15):
        r = self.send("Runtime.evaluate", {"expression": expr, "awaitPromise": True, "returnByValue": True},
                      session=s, timeout=timeout)
        if "exceptionDetails" in r:
            raise RuntimeError("page script: " + r["exceptionDetails"].get("text", "?"))
        return r["result"].get("value")

    def go(self, s, url, timeout=20):
        self.send("Page.enable", session=s)
        r = self.send("Page.navigate", {"url": url}, session=s, timeout=timeout)
        if r.get("errorText"):
            raise RuntimeError("did not load %s: %s" % (url, r["errorText"]))
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if self.eval(s, "document.readyState === 'complete' && location.href") == url:
                return
            time.sleep(0.1)
        raise RuntimeError("did not load %s (the tab is at %s)" % (url, self.eval(s, "location.href + ' ' + document.readyState + ' ' + document.title")))

    def close(self):
        try:
            self.send("Browser.close", timeout=5)
        except Exception:
            pass
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(self.proc.pid, 9)  # the whole group: renderers, zygote, crashpad
        except ProcessLookupError:
            pass
        self.proc.wait()
        os.close(self.out)
        shutil.rmtree(self.profile, ignore_errors=True)


# ---------------------------------------------------------------- sessions (item B and the manual modes)

def capture(b, s):
    """Cookies of the whole browser, and localStorage for the tab's origin and each cookie domain."""
    cookies = b.send("Storage.getCookies")["cookies"]
    b.send("DOMStorage.enable", session=s)
    origins = {b.eval(s, "location.origin")}
    for c in cookies:
        d = c["domain"].lstrip(".")
        origins.add(("https://" if c.get("secure") else "http://") + d)
    storage = {}
    for o in sorted(origins):
        try:
            items = b.send("DOMStorage.getDOMStorageItems",
                           {"storageId": {"securityOrigin": o, "isLocalStorage": True}}, session=s)["entries"]
        except RuntimeError as e:
            print("  note: localStorage of %s not read (%s)" % (o, e))
            continue
        if items:
            storage[o] = items
    return cookies, storage


def restore(b, s, cookies, storage):
    """Cookies before any navigation, then localStorage through DOMStorage (the plan's order).
    Returns the error if DOMStorage would not take the items."""
    keep = ("name", "value", "domain", "path", "secure", "httpOnly", "sameSite", "expires", "priority",
            "sameParty", "sourceScheme", "sourcePort", "partitionKey")
    b.send("Storage.setCookies", {"cookies": [{k: c[k] for k in keep if k in c and c[k] is not None
                                               and not (k == "expires" and c.get("session"))} for c in cookies]})
    b.send("DOMStorage.enable", session=s)
    try:
        for o, items in storage.items():
            for k, v in items:
                b.send("DOMStorage.setDOMStorageItem",
                       {"storageId": {"securityOrigin": o, "isLocalStorage": True}, "key": k, "value": v}, session=s)
    except RuntimeError as e:
        return str(e)


def restore_by_script(b, s, storage):
    """The other way: a script that runs before the page's own, in each origin, writes the items."""
    b.send("Page.enable", session=s)
    for o, items in storage.items():
        b.send("Page.addScriptToEvaluateOnNewDocument", {"source": "if (location.origin === %s) { %s }" % (
            json.dumps(o), "".join("localStorage.setItem(%s, %s);" % (json.dumps(k), json.dumps(v)) for k, v in items))},
            session=s)


# ---------------------------------------------------------------- fixtures

PAGES = {
    "/": b"<!doctype html><title>Linia</title><p>Linia",
    "/permissions.html": b"""<!doctype html><title>perm</title><script>
const hung = p => Promise.race([p, new Promise(ok => setTimeout(() => ok('hung'), 8000))]);
window.result = Promise.all([
  hung(Notification.requestPermission()),
  hung(new Promise(ok => navigator.geolocation.getCurrentPosition(() => ok('granted'),
      e => ok(e.code === 1 ? 'denied' : 'error ' + e.code), {timeout: 5000})))])
  .then(r => { window.took = performance.now(); return r; });
</script>""",
    "/fetch.html": b"""<!doctype html><title>fetch</title><script>
window.go = targets => Promise.all(targets.map(u =>
  fetch(u, {mode: 'no-cors', cache: 'no-store'}).then(r => u + ' answered', e => u + ' failed: ' + e.message)));
</script>""",
    "/sign-in": b"""<!doctype html><title>sign in</title><script>
localStorage.setItem('token', 'tok-ana-7');</script><p>Signed in</p>""",
    "/account": b"""<!doctype html><title>account</title><p id=who>...</p><script>
fetch('/whoami', {headers: {'X-Token': localStorage.getItem('token') || ''}})
  .then(r => r.text()).then(t => { document.getElementById('who').textContent = t; });
</script>""",
}


class Record:
    def __init__(self):
        self.lines, self.lock = [], threading.Lock()

    def add(self, line):
        with self.lock:
            self.lines.append(line)


class Server(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True
    allow_reuse_address = True


def serve(handler, host="127.0.0.1", family=socket.AF_INET):
    Server.address_family = family
    srv = Server((host, 0), handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def fixture_proxy(record, serves):
    """A proxy that serves the *.test names in `serves` itself, records every request line,
    and refuses everything else (CONNECT included)."""
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_CONNECT(self):
            record.add(self.requestline)
            self.send_error(403, "refused")

        def do_GET(self):
            record.add(self.requestline)
            from urllib.parse import urlsplit
            u = urlsplit(self.path)
            if u.scheme != "http" or u.hostname not in serves or u.port:
                return self.send_error(403, "refused")
            path = u.path or "/"
            cookie = self.headers.get("Cookie", "")
            if path == "/whoami":
                ok = "sid=s3ss10n-ana" in cookie.replace(" ", "").split(";") and \
                    self.headers.get("X-Token") == "tok-ana-7"
                return self.reply(b"Signed in as Ana" if ok else b"Signed out", "text/plain")
            if path not in PAGES:
                return self.send_error(404)
            extra = [("Set-Cookie", "sid=s3ss10n-ana; Path=/; HttpOnly; SameSite=Lax; Max-Age=3600")] \
                if path == "/sign-in" else []
            self.reply(PAGES[path], "text/html", extra)

        do_POST = do_HEAD = do_PUT = do_DELETE = do_OPTIONS = do_GET

        def reply(self, body, kind, extra=()):
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)
    return H


def direct_server(record):
    """The fixture server a bypass would reach: anything it gets came around the proxy."""
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            record.add(self.requestline + " (Host: %s)" % self.headers.get("Host"))
            self.send_response(200)
            self.send_header("Access-Control-Allow-Origin", "*")
            self.send_header("Content-Length", "1")
            self.end_headers()
            self.wfile.write(b"x")
        do_OPTIONS = do_GET
    return H


# ---------------------------------------------------------------- check

def check():
    bad = []

    def ok(msg):
        print("PASS: " + msg, flush=True)

    def no(msg):
        print("FAIL: " + msg, flush=True)
        bad.append(msg)

    proxied, direct = Record(), Record()
    proxy = serve(fixture_proxy(proxied, {"linia.test"}))
    pport = proxy.server_address[1]
    d4 = serve(direct_server(direct))
    fport = d4.server_address[1]
    # the [::1] target must be the same port as the 127.0.0.1 one, so a bypass is caught on both
    try:
        Server.address_family = socket.AF_INET6
        s6 = Server(("::1", fport), direct_server(direct))
        threading.Thread(target=s6.serve_forever, daemon=True).start()
        v6 = True
    except OSError as e:
        print("  note: no [::1] listener (%s); a bypass to [::1] would only show as missing from the proxy" % e)
        v6 = False
    print("  info: Chromium %s; proxy 127.0.0.1:%d, fixture 127.0.0.1:%d%s" %
          (subprocess.run([BROWSER, "--version"], capture_output=True, text=True).stdout.strip(), pport, fport,
           " and [::1]:%d" % fport if v6 else ""), flush=True)

    # ---- item A
    b = Browser(pport)
    try:
        seen = {}
        try:
            ver = b.send("Browser.getVersion", timeout=20)
            print("  info: getVersion %s, %.1f s after launch" % (ver["product"], time.monotonic() - b.t0))
        except RuntimeError as e:
            no("A: Browser.getVersion over the pipe: %s" % e)
            raise
        end = time.monotonic() + 10
        while time.monotonic() < end and len(seen) < 2:
            for name in ("Local State", "Default"):
                if name not in seen and os.path.exists(os.path.join(b.profile, name)):
                    seen[name] = time.monotonic() - b.t0
            time.sleep(0.05)
        written = ", ".join("%s at %.2f s" % kv for kv in sorted(seen.items(), key=lambda kv: kv[1])) or "nothing"
        print("  info: profile after launch: %s; folder has %s" % (written, sorted(os.listdir(b.profile))))
        s = b.tab()
        b.go(s, "http://linia.test/permissions.html")
        webdriver = b.eval(s, "navigator.webdriver")
        perms = b.eval(s, "window.result", timeout=12)
        took = b.eval(s, "window.took") / 1000  # from the page's start to both answers
        sandbox = sandbox_state(b.proc.pid)
        print("  info: navigator.webdriver=%r; Notification=%s geolocation=%s in %.2f s; %s" %
              (webdriver, perms[0], perms[1], took, sandbox))
        if seen and sandbox.startswith("own sandbox on"):
            ok("A1: getVersion over the pipe (%s), the fresh profile written (%s), own sandbox on inside bwrap, "
               "no extra flag" % (ver["product"], written))
        else:
            no("A1: profile written: %s; %s" % (written, sandbox))
        if webdriver is False and perms == ["denied", "denied"] and took < 3:
            ok("A2: navigator.webdriver false; notification and geolocation denied with no prompt in %.2f s" % took)
        else:
            no("A2: navigator.webdriver %r (must be false); notification/geolocation %r in %.2f s"
               % (webdriver, perms, took))

        if webdriver is not False:
            # evidence for the report, not a fix: does the usual switch turn it off?
            os.environ["SPIKE_EXTRA_FLAGS"] = "--disable-blink-features=AutomationControlled"
            d = Browser(pport)
            try:
                d.send("Browser.getVersion", timeout=20)
                ds = d.tab()
                d.go(ds, "http://linia.test/")
                print("  info: with --disable-blink-features=AutomationControlled added, navigator.webdriver=%r"
                      % d.eval(ds, "navigator.webdriver"))
            finally:
                d.close()
                del os.environ["SPIKE_EXTRA_FLAGS"]

        # ---- item C
        targets = ["http://127.0.0.1:%d/x" % fport, "http://localhost:%d/x" % fport,
                   "http://[::1]:%d/x" % fport, "http://192.168.77.1/x"]
        b.go(s, "http://linia.test/fetch.html")
        before = len(proxied.lines)
        answers = b.eval(s, "go(%s)" % json.dumps(targets), timeout=20)
        time.sleep(0.5)
        lines = proxied.lines[before:]
        print("  info: page saw %s" % answers)
        print("  info: proxy recorded %s; fixture got directly %s" % (lines, direct.lines))
        # the request line names the host as Chromium wrote it
        hosts = ["127.0.0.1:%d" % fport, "localhost:%d" % fport, "[::1]:%d" % fport, "192.168.77.1"]
        missing = [h for h in hosts if not any(("http://%s/x" % h) in l for l in lines)]
        if not missing and not direct.lines:
            ok("C: all four loopback/LAN fetches went to the proxy (refused there), none reached the fixture")
        else:
            no("C: not seen by the proxy: %s; reached the fixture directly: %s" % (missing, direct.lines))
            # a navigation is not subject to the page's fetch rules: record what it does too
            for u in targets:
                n0 = len(proxied.lines)
                try:
                    b.send("Page.navigate", {"url": u}, session=s)
                except RuntimeError as e:
                    print("  info: navigate %s: %s" % (u, e))
                time.sleep(1)
                print("  info: navigate %s -> proxy %s" % (u, proxied.lines[n0:]))
            print("  info: fixture got directly %s" % direct.lines)

        # ---- item B, on fixtures
        b.go(s, "http://linia.test/sign-in")
        b.go(s, "http://linia.test/account")
        first = wait_text(b, s)
        cookies, storage = capture(b, s)
        print("  info: first browser says %r; captured %d cookie(s) %s and storage %s" %
              (first, len(cookies), [(c["name"], c["domain"], c["httpOnly"], c.get("sameSite")) for c in cookies],
               storage))
    finally:
        b.close()
    gone = not os.path.exists(b.profile)
    b2 = Browser(pport)
    try:
        b2.send("Browser.getVersion", timeout=20)
        s = b2.tab()
        failed = restore(b2, s, cookies, storage)
        if failed:
            restore_by_script(b2, s, storage)
        b2.go(s, "http://linia.test/account")
        second = wait_text(b2, s)
        print("  info: fresh browser (old profile deleted: %s) says %r; storage put back %s" %
              (gone, second, "by a script before the page's own, after DOMStorage refused: " + failed
               if failed else "through DOMStorage before any navigation"))
        if first == "Signed in as Ana" and second == "Signed in as Ana" and gone and not failed:
            ok("B: cookie (HttpOnly, SameSite=Lax) and localStorage token carried to a fresh profile: still signed in")
        else:
            no("B: first %r, fresh %r, old profile deleted %s, DOMStorage before any navigation: %s"
               % (first, second, gone, failed or "took the items"))
        # control: with the cookie and the token gone the page says signed out (it does check both)
        b2.send("Storage.clearCookies")
        b2.eval(s, "localStorage.clear()")
        b2.go(s, "http://linia.test/")
        b2.go(s, "http://linia.test/account")
        print("  info: control, the same tab with cookies and storage cleared, says %r" % wait_text(b2, s))
    finally:
        b2.close()
    left = subprocess.run(["pgrep", "-f", os.environ["XDG_RUNTIME_DIR"] + "/wilco-browse-"],
                          capture_output=True, text=True).stdout.split()
    print("  info: chromium processes left after close: %s" % (left or "none"))
    return 1 if bad else 0


def wait_text(b, s):
    for _ in range(50):
        t = b.eval(s, "(document.getElementById('who') || {}).textContent")
        if t and t != "...":
            return t
        time.sleep(0.1)
    return t


def sandbox_state(pid):
    """Chromium's own sandbox is on when its renderers sit in a user namespace of their own."""
    mine = os.readlink("/proc/%d/ns/user" % pid)
    kids = subprocess.run(["pgrep", "-g", str(os.getpgid(pid)), "-f", "--", "--type=renderer"],
                          capture_output=True, text=True).stdout.split()
    other = [k for k in kids if os.path.exists("/proc/" + k) and os.readlink("/proc/%s/ns/user" % k) != mine]
    return "own sandbox %s (%d of %d renderers in their own user namespace)" % (
        "on" if kids and len(other) == len(kids) else "OFF", len(other), len(kids))


# ---------------------------------------------------------------- the owner's manual modes

def pass_proxy():
    """CONNECT (and plain http) to public addresses only; private, loopback and LAN are refused."""
    import select

    def public(host):
        try:
            return all(ipaddress.ip_address(a[4][0]).is_global
                       for a in socket.getaddrinfo(host, None, type=socket.SOCK_STREAM))
        except (OSError, ValueError):
            return False

    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def tunnel(self, host, port, first=b""):
            if not public(host):
                return self.send_error(403, "only public addresses")
            try:
                up = socket.create_connection((host, port), 15)
            except OSError:
                return self.send_error(502)
            if first:
                up.sendall(first)
            else:
                self.send_response(200)
                self.end_headers()
            a, z = self.connection, up
            while True:
                r, _, _ = select.select([a, z], [], [], 120)
                if not r:
                    break
                for x in r:
                    data = x.recv(65536)
                    if not data:
                        up.close()
                        return
                    (z if x is a else a).sendall(data)
            up.close()

        def do_CONNECT(self):
            host, _, port = self.path.rpartition(":")
            self.tunnel(host.strip("[]"), int(port))

        def do_GET(self):
            from urllib.parse import urlsplit
            u = urlsplit(self.path)
            if u.scheme != "http":
                return self.send_error(403)
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            head = "%s %s HTTP/1.1\r\n" % (self.command, (u.path or "/") + ("?" + u.query if u.query else ""))
            head += "".join("%s: %s\r\n" % (k, v) for k, v in self.headers.items()
                            if k.lower() not in ("proxy-connection", "connection")) + "Connection: close\r\n\r\n"
            self.close_connection = True
            self.tunnel(u.hostname, u.port or 80, head.encode() + body)

        do_POST = do_HEAD = do_PUT = do_DELETE = do_OPTIONS = do_PATCH = do_GET
    return serve(H)


def manual(start, after):
    proxy = pass_proxy()
    print("Opening %s. Nothing is sent to the browser while you sign in." % start)
    b = Browser(proxy.server_address[1], start)
    try:
        input("When you see your account, press Enter here. ")
        targets = [t for t in b.send("Target.getTargets")["targetInfos"] if t["type"] == "page"]
        s = b.send("Target.attachToTarget", {"targetId": targets[0]["targetId"], "flatten": True})["sessionId"]
        cookies, storage = capture(b, s)
        print("Took %d cookies and localStorage of %d origin(s) into memory. Closing that browser."
              % (len(cookies), len(storage)))
    finally:
        b.close()
    print("Starting a brand-new browser with a new, empty profile.")
    b = Browser(proxy.server_address[1])
    try:
        b.send("Browser.getVersion", timeout=20)
        s = b.tab()
        failed = restore(b, s, cookies, storage)
        if failed:
            print("(localStorage goes back by a script before the page's own: %s)" % failed)
            restore_by_script(b, s, storage)
        b.send("Page.navigate", {"url": after}, session=s)
        input("Opened %s. Write down whether you are still signed in, then press Enter to close. " % after)
    finally:
        b.close()
    print("Closed. Nothing was written to disk.")


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else ""
    if mode == "check":
        sys.exit(check())
    if mode == "google":
        manual("https://accounts.google.com/", "https://myaccount.google.com/")
    elif mode == "site" and len(sys.argv) == 3 and sys.argv[2].startswith("https://"):
        manual(sys.argv[2], sys.argv[2])
    else:
        sys.exit("usage: browse-spike.py check | google | site https://<site>")
