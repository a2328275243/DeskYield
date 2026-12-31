"""Profile an already-running local DeskYield instance and its rendering helpers.

Run from a separate terminal. This script never changes affinity, priority,
application state or the user's processes. Requires Python 3.10+ and psutil.
"""
import argparse
import json
import os
import statistics
import time
from pathlib import Path

import psutil


def quantile(samples, percentile):
    return sorted(samples)[round((len(samples) - 1) * percentile)]


def measure(pid, duration, interval, db_folder, helper=None):
    app = psutil.Process(pid)
    if app.name().lower() not in ("deskyield.exe", "deskyield"):
        raise ValueError("Select the PID of DeskYield.exe")
    if helper == pid:
        raise ValueError("Collector and desktop PIDs must differ")
    if helper is not None:
        collector = psutil.Process(helper)
        if not os.path.samefile(app.exe(), collector.exe()):
            raise ValueError("Collector executable must match the desktop binary")
    metrics = []
    observed = set()
    previous = {}
    t0 = prior = time.perf_counter()
    db_paths = ["desk.db", "desk.db-wal", "desk.db-shm"]

    def db_size():
        if db_folder:
            return sum((db_folder / n).stat().st_size for n in db_paths if (db_folder / n).is_file())
        return 0

    start_db = db_size()
    while app.is_running():
        tick = time.perf_counter()
        now = {}
        rss = private = 0
        processes = [app]
        if helper is not None:
            processes.append(collector)
        # Include the private recovery worker, but exclude benchmark loads
        # and unrelated clients. A collector is an explicit separate PID.
        pending = app.children()
        while pending:
            p = pending.pop()
            try:
                if p.name().lower() == "msedgewebview2.exe":
                    processes.append(p)
                    pending.extend(p.children())
                elif (p.pid != helper and p.name().lower() == app.name().lower()
                      and p.ppid() == app.pid and os.path.samefile(app.exe(), p.exe())
                      and p.cmdline()[1:] == ["--dy-restore"]):
                    processes.append(p)
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                pass
        for p in processes:
            try:
                with p.oneshot():
                    mem = p.memory_info()
                    rss += mem.rss
                    private += mem.private
                    cpu = p.cpu_times()
                    io = p.io_counters()
                    now[(p.pid, p.create_time())] = (cpu.user + cpu.system, io.write_bytes, io.read_bytes)
                    observed.add(p.name())
            except psutil.NoSuchProcess:
                continue
        if previous:
            seconds = max(tick - prior, 0.001)
            diffs = [sum(max(0, row[i] - previous[k][i]) for k, row in now.items() if k in previous)
                     for i in range(3)]
            metrics.append({
                "cpuPct": diffs[0] / (psutil.cpu_count() or 1) * 100 / seconds,
                "privateMiB": private / 1048576,
                "workingSetMiB": rss / 1048576,
                "writeKiBs": diffs[1] / 1024 / seconds,
                "readKiBs": diffs[2] / 1024 / seconds,
                "processes": len(now),
                "hostFreeMiB": psutil.virtual_memory().available / 1048576,
                "elapsedSec": tick - t0,
            })
        if tick - t0 >= duration:
            break
        previous = now
        prior = tick
        time.sleep(max(0, interval - (time.perf_counter() - tick)))
    if not metrics:
        raise RuntimeError("No complete samples")
    summary = {}
    for key in metrics[0]:
        values = [r[key] for r in metrics]
        summary[key] = {k: round(float(v), 3) for k, v in {
            "mean": statistics.mean(values),
            "p95": quantile(values, 0.95),
            "max": max(values),
            "min": min(values),
        }.items()}
    return {
        "samples": len(metrics), "seconds": round(metrics[-1]["elapsedSec"], 2),
        "cores": psutil.cpu_count(), "processNames": sorted(observed),
        "dbFilesDelta": db_size() - start_db if db_folder else None,
        "summary": summary, "measurements": metrics,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pid", type=int)
    parser.add_argument("--seconds", type=float, default=60)
    parser.add_argument("--interval", type=float, default=1)
    parser.add_argument("--db-folder", type=Path)
    parser.add_argument("--collector-pid", type=int)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not 0.25 <= args.interval <= args.seconds:
        parser.error("Choose an interval between 0.25 seconds and the duration")
    result = measure(args.pid, args.seconds, args.interval, args.db_folder, args.collector_pid)
    if args.out:
        args.out.write_text(json.dumps(result, indent=2), encoding="utf-8")
    result.pop("measurements")
    print(json.dumps(result, indent=2))
