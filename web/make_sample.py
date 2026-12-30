"""Writes site/sample.log: an hour of mixed JSON, logfmt and plain-text logs from a
small shop, with a payment outage at 14:20. Seeded, so the file is the same every run."""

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
