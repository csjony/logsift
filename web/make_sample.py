"""Writes site/sample.log: an hour of mixed JSON, logfmt and plain-text logs from a
small shop, with a payment outage at 14:20, and site/server.log: the same kind of hour on a web server, where
someone tries ssh passwords and the kernel kills the app for its memory. Seeded, so the files are
the same every run."""

import json
import random
from datetime import datetime, timedelta, timezone

rng = random.Random(11)
start = datetime(2026, 12, 1, 14, 0, tzinfo=timezone.utc)
routes = ["/api/orders", "/api/cart", "/api/products", "/api/checkout", "/healthz"]
lines = []
t = start
while t < start + timedelta(hours=1):
    t += timedelta(seconds=rng.uniform(0.2, 1.6))
    if t >= start + timedelta(hours=1):
        break
    ts = t.strftime("%Y-%m-%dT%H:%M:%SZ")
    outage = start + timedelta(minutes=20) <= t < start + timedelta(minutes=26)
    kind = rng.random()
    if kind < 0.5:
        route = rng.choice(routes)
        post = route == "/api/checkout"
        if outage and post and rng.random() < 0.85:
            status = 502
        elif post:
            status = 201
        else:
            status = 404 if route == "/api/products" and rng.random() < 0.06 else 200
        ms = rng.randint(4, 90) if status < 500 else rng.randint(900, 3000)
        if status < 500 and route != "/healthz" and rng.random() < 0.03:
            ms = rng.randint(400, 1400)
        level = "error" if status >= 500 else ("warn" if ms >= 400 else "info")
        lines.append(json.dumps({"time": ts, "level": level, "msg": f"{'POST' if route == '/api/checkout' else 'GET'} {route} {status} in {ms}ms",
                                 "route": route, "status": status, "request_id": f"req-{rng.randrange(16**6):06x}", "service": "api"}))
    elif kind < 0.8:
        order = rng.randint(10000, 99999)
        if outage and rng.random() < 0.8:
            lines.append(f'ts={ts} level=error service=payments msg="charge for order {order} failed: upstream timeout after 3000ms" order={order} provider=cardpay')
        else:
            lines.append(f'ts={ts} level=info service=payments msg="charged order {order}" order={order} amount={rng.randint(5, 400)}.{rng.randint(0, 99):02d} provider=cardpay')
    else:
        job = rng.randint(100, 999)
        worker = rng.randint(1, 3)
        stamp = t.strftime("%Y-%m-%d %H:%M:%S,") + f"{rng.randint(0, 999):03d}"
        if rng.random() < 0.15:
            lines.append(f"{stamp} WARN [worker-{worker}] retry {rng.randint(1, 3)} for job {job}")
        else:
            lines.append(f"{stamp} INFO [worker-{worker}] job {job} finished in {rng.randint(1, 40)}s")
open("site/sample.log", "w").write("\n".join(lines) + "\n")
print(len(lines), "lines")

# The web server. Documentation addresses only (RFC 5737).
rng = random.Random(23)
visitors = [f"203.0.113.{n}" for n in range(10, 60)]
agents = ["Mozilla/5.0 (X11; Linux x86_64) Firefox/133.0", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X)",
          "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0"]
events = []
killed, back = start + timedelta(minutes=37, seconds=12), start + timedelta(minutes=41, seconds=3)


def syslog(t, text):
    events.append((t, f"{t:%b} {t.day:2d} {t:%H:%M:%S} web1 {text}"))


def access(t, ip, request, status, size, agent):
    events.append((t, f'{ip} - - [{t:%d/%b/%Y:%H:%M:%S} +0000] "{request}" {status} {size} "-" "{agent}"'))


t = start
while t < start + timedelta(hours=1):
    t += timedelta(seconds=rng.uniform(0.3, 3))
    if t >= start + timedelta(hours=1):
        break
    ip = rng.choice(visitors)
    path = rng.choice(["/", "/products", f"/products/{rng.randint(1, 400)}", "/cart", "/api/stock", "/app.css"])
    if killed <= t < back and path != "/app.css":
        access(t, ip, f"GET {path} HTTP/2.0", 502, 157, rng.choice(agents))
        events.append((t, f"{t:%Y/%m/%d %H:%M:%S} [error] 812#812: *{rng.randint(4000, 9000)} connect() failed (111: Connection refused) "
                          f'while connecting to upstream, client: {ip}, server: shop.example, request: "GET {path} HTTP/2.0", '
                          f'upstream: "http://127.0.0.1:3000{path}", host: "shop.example"'))
    else:
        access(t, ip, f"GET {path} HTTP/2.0", 200, rng.randint(900, 48000), rng.choice(agents))
t = start + timedelta(minutes=8)
while t < start + timedelta(minutes=23):
    t += timedelta(seconds=rng.uniform(1, 6))
    user = rng.choice(["root", "root", "root", "invalid user admin", "invalid user oracle", "invalid user test"])
    syslog(t, f"sshd[{rng.randint(20000, 30000)}]: Failed password for {user} from 198.51.100.23 port {rng.randint(30000, 60000)} ssh2")
for path in ["/wp-login.php", "/.env", "/.git/config", "/phpmyadmin/", "/wp-admin/setup.php"]:
    t += timedelta(seconds=rng.uniform(1, 3))
    access(t, "198.51.100.23", f"GET {path} HTTP/1.1", 404, 153, "curl/8.5.0")
syslog(killed, "kernel: error: Out of memory: Killed process 4411 (node) total-vm:2104320kB, anon-rss:931204kB")
syslog(killed + timedelta(seconds=1), "systemd[1]: shop.service: Main process exited, code=killed, status=9/KILL")
syslog(back, "systemd[1]: Started shop.service - The shop's web app.")
syslog(start + timedelta(minutes=40, seconds=20), "sshd[30411]: Accepted publickey for deploy from 203.0.113.9 port 50122 ssh2")
events.sort(key=lambda e: e[0])
open("site/server.log", "w").write("\n".join(line for _, line in events) + "\n")
print(len(events), "server lines")
