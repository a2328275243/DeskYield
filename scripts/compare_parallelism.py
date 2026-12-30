"""Compare the peak of four disposable Cargo build scripts at two job limits.
No client configuration, external dependencies or network access is required
by the Rust fixtures. The Python observer requires psutil.
"""
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
import psutil

SOURCE = """
use std::{fs,thread,time::Duration};
fn main() {
    println!("cargo:rerun-if-changed=marker");
    let mut memory=vec![0u8;56*1024*1024];
    for (i,chunk) in memory.chunks_mut(4096).enumerate(){chunk[0]=(i%211) as u8;}
    fs::write("active.pid",std::process::id().to_string()).unwrap();
    for _ in 0..25 {
        thread::sleep(Duration::from_millis(40));
        std::hint::black_box(&memory);
    }
    for (i,chunk) in memory.chunks(4096).enumerate(){assert_eq!(chunk[0],(i%211) as u8);}
    fs::remove_file("active.pid").unwrap();
    fs::write("done",b"ok").unwrap();
}
"""


def trial(root, jobs, run):
    for done in root.glob("worker*/done"):
        done.unlink()
    env = {**os.environ, "CARGO_BUILD_JOBS": str(jobs), "CARGO_NET_OFFLINE": "true",
           "CARGO_TARGET_DIR": str(root / "target")}
    for path in root.glob("worker*/marker"):
        path.write_text(str(run), encoding="utf-8")
    start = time.monotonic()
    build = subprocess.Popen(["cargo", "build", "--workspace", "--quiet", "--offline"], cwd=root, env=env)
    peak = count = 0
    while build.poll() is None:
        total = alive = 0
        for mark in root.glob("worker*/active.pid"):
            try:
                proc = psutil.Process(int(mark.read_text().strip()))
                if not Path(proc.exe()).resolve().is_relative_to(root):
                    continue
                info = proc.memory_info()
                total += getattr(info, "private", info.rss)
                alive += 1
            except (OSError, psutil.Error, ValueError):
                pass
        count, peak = max(count, alive), max(peak, total)
        time.sleep(0.03)
    done = list(root.glob("worker*/done"))
    assert build.returncode == 0 and len(done) == 4 and all(p.read_bytes() == b"ok" for p in done)
    assert 0 < count <= jobs
    return {"jobs": jobs, "peakWorkers": count, "peakMiB": round(peak / 1048576, 2),
            "seconds": round(time.monotonic() - start, 2), "completed": 4}


if __name__ == "__main__":
    temp = Path(tempfile.gettempdir()).resolve()
    root = Path(tempfile.mkdtemp(prefix="dy-cargo-lab-", dir=temp)).resolve()
    if root.parent != temp or not root.name.startswith("dy-cargo-lab-"):
        raise RuntimeError("Unexpected temporary path")
    try:
        (root / "Cargo.toml").write_text('[workspace]\nmembers=["worker*"]\nresolver="2"\n', encoding="utf-8")
        for i in range(4):
            folder = root / f"worker{i}"
            (folder / "src").mkdir(parents=True)
            (folder / "src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (folder / "Cargo.toml").write_text(
                f'[package]\nname="dy_fixture_{i}"\nversion="0.1.0"\nedition="2021"\n', encoding="utf-8")
            (folder / "marker").touch()
            (folder / "build.rs").write_text(SOURCE, encoding="utf-8")
        trial(root, 2, 0)
        results = [trial(root, n, i + 1) for i, n in enumerate((4, 2, 4, 2))]
        print(json.dumps(results, indent=2))
    finally:
        if root.parent == temp and root.name.startswith("dy-cargo-lab-") and root.resolve() == root:
            shutil.rmtree(root)
