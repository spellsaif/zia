#!/usr/bin/env python3
"""Repeatable loopback HTTP comparison; not the original PR #17 harness.

Linux only. Zia uses native isolated workers, Node uses cluster processes,
Bun uses independent processes listening with reusePort. Runs identical
workloads at each concurrency; saves raw wrk output to stdout. No historical
numbers are generated or implied by this file.
"""
import argparse
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import tempfile
import time

from bench_keepalive import find_free_port, wait_for_port

COMMON = '''
function reply(url, header, method, body, workload) {
  switch (workload) {
    case "plaintext": return ["ok", "text/plain"];
    case "json": return [JSON.stringify({ ok: true }), "application/json"];
    case "url-headers": {
      const u = new URL(url, "http://127.0.0.1");
      return [JSON.stringify({ path: u.pathname, q: u.searchParams.get("q"),
        agent: header("user-agent") }), "application/json"];
    }
    case "post-json": return [JSON.stringify(JSON.parse(body)), "application/json"];
  }
}
'''

def server_sources(port, workers, workload):
    cfg = f"const port = {port}, workload = {workload!r};\n"
    web_handler = '''
async function handle(req) {
  const body = workload === "post-json" ? await req.text() : "";
  const [data, type] = reply(req.url, key => req.headers.get(key), req.method, body, workload);
  return new Response(data, {headers: {"content-type": type}});
}
'''
    zia = cfg + COMMON + web_handler + 'Zia.serve({hostname:"127.0.0.1", port}, handle);\n'
    bun = cfg + COMMON + web_handler + 'Bun.serve({hostname:"127.0.0.1", port, reusePort:true, development:false, fetch:handle});\n'
    node = cfg + COMMON + f'''
const cluster = require("node:cluster"), http = require("node:http");
if ({workers} > 1 && cluster.isPrimary) {{
  for (let i = 0; i < {workers}; i++) cluster.fork();
}} else {{
  http.createServer(async (req,res) => {{
    let body = "";
    if (workload === "post-json") {{
      for await (const chunk of req) body += chunk;
    }}
    const [data,type] = reply(req.url, key => req.headers[key] ?? null, req.method, body, workload);
    res.writeHead(200, {{"content-type":type, "content-length":Buffer.byteLength(data)}});
    res.end(data);
  }}).listen(port, "127.0.0.1");
}}
'''
    return {"zia": zia, "node": node, "bun": bun}

def wrk_command(port, a, workload, duration):
    target = f"http://127.0.0.1:{port}/"
    command = ["wrk", f"-t{a.threads}", f"-c{a.connections}", f"-d{duration}", "--latency"]
    if workload == "url-headers":
        target += "?q=zia"
        command += ["-H", "User-Agent: zia-bench"]
    if workload == "post-json":
        command += ["-s", str(a.lua)]
    return command + [target]

def stop_all(procs):
    for proc in procs:
        try:
            os.killpg(proc.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    for proc in procs:
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()

def benchmark(runtime, workers, workload, a, folder):
    port = find_free_port()
    file = folder / (runtime + ".js")
    file.write_text(server_sources(port, workers, workload)[runtime])
    if runtime == "zia":
        commands = [[str(a.zia), "serve", f"--workers={workers}", str(file)]]
    elif runtime == "node":
        commands = [["node", str(file)]]
    else:
        commands = [["bun", str(file)] for _ in range(workers)]
    procs = []
    print(f"\n=== {runtime} | {workers} server workers | {workload} ===", flush=True)
    for command in commands:
        print("launch:", " ".join(command), flush=True)
    try:
        for command in commands:
            procs.append(subprocess.Popen(command, stdout=subprocess.DEVNULL, start_new_session=True))
        wait_for_port(port)
        # Allow all server processes to bind before warmup.
        time.sleep(1)
        if any(p.poll() is not None for p in procs):
            raise RuntimeError("server process exited before benchmark")
        subprocess.run(wrk_command(port, a, workload, "2s"), stdout=subprocess.DEVNULL, check=True)
        subprocess.run(wrk_command(port, a, workload, a.duration), check=True)
    finally:
        stop_all(procs)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--zia", type=Path, default=Path("target/release/zia"))
    p.add_argument("--workers", nargs="+", type=int, choices=[1, 4], default=[1, 4])
    p.add_argument("--workloads", nargs="+", choices=["plaintext", "json", "url-headers", "post-json"], default=["plaintext", "json", "url-headers", "post-json"])
    p.add_argument("--threads", type=int, default=2)
    p.add_argument("--connections", type=int, default=64)
    p.add_argument("--duration", default="5s")
    a = p.parse_args()
    if not (os.name == "posix" and os.uname().sysname == "Linux"):
        p.error("Linux required for matching reusePort behavior")
    a.zia = a.zia.resolve()
    for name in ("wrk", "node", "bun"):
        if not shutil.which(name):
            p.error(f"{name} is required")
    if not a.zia.is_file():
        p.error("build Zia with cargo build --release -p zia-cli")
    print("host_cores:", os.cpu_count(), "threads:", a.threads, "connections:", a.connections, "duration:", a.duration, flush=True)
    for command in ([str(a.zia), "--version"], ["node", "--version"], ["bun", "--version"], ["wrk", "--version"]):
        subprocess.run(command, check=False)
    with tempfile.TemporaryDirectory(prefix="zia-multicore-") as tmp:
        folder = Path(tmp)
        a.lua = folder / "post.lua"
        a.lua.write_text('wrk.method = "POST"\nwrk.body = \'{"ok":true}\'\nwrk.headers["Content-Type"] = "application/json"\n')
        for workload in a.workloads:
            for workers in a.workers:
                for runtime in ("zia", "node", "bun"):
                    benchmark(runtime, workers, workload, a, folder)

if __name__ == "__main__":
    main()
