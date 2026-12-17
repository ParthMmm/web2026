#!/usr/bin/env python3
"""Measure local JPEG workflows. Originals are read-only; reports omit source paths."""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import time


def require_display():
    # A locked/asleep display can leave the window key but stop all frame delivery.
    state = subprocess.check_output([
        "swift", "-e",
        'import CoreGraphics; '
        'let s = CGSessionCopyCurrentDictionary() as? [String: Any]; '
        'let locked = (s?["CGSSessionScreenIsLocked"] as? Bool) ?? false; '
        'let ready = s != nil && !locked && CGDisplayIsActive(CGMainDisplayID()) != 0 '
        '&& CGDisplayIsAsleep(CGMainDisplayID()) == 0; '
        'print(ready ? "ready" : "blocked")',
    ], text=True, timeout=30).strip()
    if state != "ready":
        raise RuntimeError("GUI benchmark blocked: unlock the Mac and wake its display first")


def uploads_passed(result):
    # An upload run must send at least one photo's files while it measures, and stop none.
    # Photos already in the cloud before the run do not count: they transfer nothing.
    uploads = result.get("uploads")
    return (
        type(uploads) is dict
        and uploads.get("failed") == 0
        and type(uploads.get("transferred")) is int and uploads["transferred"] >= 1
    )


def gui_passed(result, count, cold):
    intervals = result.get("present_interval_samples")
    frames = result.get("presented_frames")
    draws = result.get("draw_samples")
    trace_draws = result.get("trace_draw_events")
    superseded = result.get("superseded_draw_events")
    pending = result.get("pending_draw_events")
    complete = (
        result.get("frame_timing_complete") is True
        and type(intervals) is int and intervals > 100
        and type(frames) is int and frames == intervals + 1
        and type(superseded) is int and superseded >= 0
        and type(pending) is int and pending == 0
        and type(draws) is int and draws == frames + superseded
        and type(trace_draws) is int and trace_draws == draws
    )
    within_budgets = all(
        type(result.get(key)) in (int, float)
        and math.isfinite(result[key]) and 0 <= result[key] <= limit
        for key, limit in result["budgets"].items()
    )
    return (
        complete and within_budgets
        and result.get("photos") == count and result.get("failed") == 0
        and result.get("preview_ready_samples", 0) >= 3
        and result.get("preview_attempts") == result.get("preview_ready_samples") == result.get("preview_decoded_samples")
        and result.get("preview_failures") == 0 and result.get("decode_failures") == 0
        and (cold or result.get("preview_cache_hits") == result.get("preview_attempts"))
    )


def record_duration(metric, started):
    # A perf.budget reading for `factory metrics`, written only where the factory CLI is installed.
    # A reading that fails to write is dropped: it never changes the run's result or exit code.
    factory = Path.home() / ".local/share/factory/bin/factory"
    if not os.access(factory, os.X_OK):
        return
    try:
        sha = subprocess.run(
            ["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True, text=True, timeout=10, check=True,
        ).stdout.strip()
        subprocess.run([
            str(factory), "metrics", "record-budget", "--repo", "ParthMmm/web2026", "--sha", sha,
            "--metric", metric, "--kind", "check", "--unit", "ms",
            "--value", str(round((time.monotonic() - started) * 1000)),
        ], capture_output=True, timeout=30)
    except Exception:
        pass


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("folder", type=Path)
parser.add_argument("--count", type=int, default=20)
parser.add_argument("--seconds", type=int, default=30)
parser.add_argument("--output", type=Path, required=True, help="New directory outside Git, or benchmarks/local/")
parser.add_argument("--mode", choices=["gui", "pipeline"], default="gui")
parser.add_argument("--uploads", action="store_true", help="Upload each photo while the GUI runs; needs PHOTO_API_URL and the owner token")
args = parser.parse_args()
if args.count < 1 or args.seconds < 10:
    parser.error("count must be positive and seconds at least 10")
if args.uploads and (args.mode != "gui" or not os.environ.get("PHOTO_API_URL")):
    parser.error("--uploads needs --mode gui and PHOTO_API_URL")
root = Path(__file__).resolve().parent
started = time.monotonic()
if args.mode == "gui":
    require_display()
args.output.mkdir(parents=True, exist_ok=False)
files = []
for directory, children, names in os.walk(args.folder):
    children[:] = sorted(d for d in children if not d.endswith((".photoslibrary", ".photolibrary")) and d != "Photo Booth Library")
    files.extend(Path(directory) / name for name in sorted(names) if Path(name).suffix.lower() in (".jpg", ".jpeg") and not (Path(directory) / name).is_symlink())
files.sort()
if not files:
    parser.error("No JPEGs found")
count = min(args.count, len(files))
# Sample across the folder tree instead of benchmarking one consecutive burst.
selected = [files[i * len(files) // count] for i in range(count)]
sizes = [path.stat().st_size for path in selected]
metadata = {
    "hardware": subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
    "ram_bytes": int(subprocess.check_output(["sysctl", "-n", "hw.memsize"], text=True)),
    "os": subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip(),
    "window_activation": "disabled for GUI benchmarks",
    "window_behavior": "non-activating pop-up-level Rune panel keeps frames coming without focus",
    "presentation_visibility": "not measured; minimization or display restrictions can still stop delivery",
    "vips": subprocess.check_output(["vips", "--version"], text=True).strip(),
    "photos": count, "input_bytes": sum(sizes), "median_jpeg_bytes": statistics.median(sizes),
    "cache_definition": "cold = empty library; warm = library already holds every photo, its grid derivative and the exact requested large previews, fresh process; OS file cache not flushed",
    "scope": "fixed-duration browsing window; cold import may still be running" if args.mode == "gui" else "complete thumbnail import",
    "uploads": "cold run only: each photo uploads as a private draft while the window runs" if args.uploads else "off",
}

def run(name, command, env):
    if args.mode == "gui":
        require_display()
    stdout_path = args.output / (name + ".stdout")
    stderr_path = args.output / (name + ".stderr")
    with stdout_path.open("w") as stdout, stderr_path.open("w") as stderr:
        process = subprocess.Popen(command, stdout=stdout, stderr=stderr, env=env)
        started = time.monotonic()
        peak_rss = 0
        try:
            while process.poll() is None:
                rows = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss="], text=True)
                processes = [tuple(map(int, row.split())) for row in rows.splitlines() if row.strip()]
                family = {process.pid}
                while True:
                    expanded = family | {pid for pid, parent, _ in processes if parent in family}
                    if expanded == family:
                        break
                    family = expanded
                peak_rss = max(peak_rss, sum(rss * 1024 for pid, _, rss in processes if pid in family))
                deadline = args.seconds + 30 if args.mode == "gui" else max(60, count * 10)
                if time.monotonic() - started > deadline:
                    raise TimeoutError(name)
                time.sleep(0.1)  # Sample app + native encoder child RSS, not just the parent.
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)
        if process.returncode:
            raise RuntimeError(f"{name} exited {process.returncode}; inspect {stderr_path}")
    result = json.loads(stdout_path.read_text().splitlines()[-1])
    result["sampled_family_peak_rss_bytes"] = peak_rss or None
    if args.mode == "gui":
        preview_budget = 1500 if name == "cold" else 200
        result["budgets"] = {
            "draw_p95_ms": 8.33, "present_interval_p95_ms": 20,
            "present_interval_p99_ms": 33.34, "preview_ready_p95_ms": preview_budget,
            "sampled_family_peak_rss_bytes": 512 * 1024 * 1024,
            "last_render_age_ms": 250, "max_render_gap_ms": 250,
            "first_present_ms": 250, "last_present_age_ms": 250, "max_present_gap_ms": 250,
            "thumbnail_cache_peak_entries": 160, "preview_cache_peak_entries": 2,
            "thumbnail_peak_in_flight": 4, "preview_peak_in_flight": 1,
        }
        result["passed"] = gui_passed(result, count, name == "cold") and (not args.uploads or uploads_passed(result))

    print(name, json.dumps(result), flush=True)
    return result

results = {"environment": metadata, "runs": {}}
target_dir = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
pipeline_binary = str(target_dir / "release/benchmark-pipeline")
for pipeline in (["gui"] if args.mode == "gui" else ["pipeline"]):
    library = (args.output / (pipeline + "-library")).resolve()
    # The server already holds every photo the cold run uploaded, so a warm upload run would
    # transfer nothing. An upload run measures the cold state alone.
    for state in (["cold"] if args.uploads else ["cold", "warm"]):
        if pipeline == "gui" and state == "warm":
            # Match the GUI benchmark script's deterministic request times and rows.
            rows = (count + 3) // 4
            indices = sorted({((second * 4) % rows) * 4 for second in range(1, args.seconds - 1, 3)})
            warming_env = dict(os.environ, PHOTO_PREWARM_INDICES=",".join(map(str, indices)))
            warming = subprocess.run(
                [pipeline_binary, str(library)] + [str(p.resolve()) for p in selected],
                env=warming_env, check=True, capture_output=True, text=True, timeout=max(120, count * 10),
            )
            results["warm_preparation"] = json.loads(warming.stdout.splitlines()[-1])
            (args.output / "report.json").write_text(json.dumps(results, indent=2) + "\n")
        env = dict(os.environ, PHOTO_LIBRARY_DIR=str(library), PHOTO_BENCH_SECONDS=str(args.seconds))
        if args.uploads:
            env["PHOTO_BENCH_UPLOADS"] = "1"
        command = [str(target_dir / "release/photo-desktop")] if pipeline == "gui" else [pipeline_binary, str(library)]
        name = state if pipeline == "gui" else pipeline + "-" + state
        results["runs"][name] = run(name, command + [str(p.resolve()) for p in selected], env)
        (args.output / "report.json").write_text(json.dumps(results, indent=2) + "\n")
# Whole-run duration, including warm preparation, apart for each mode and photo count.
record_duration(f"desktop.benchmark.{args.mode}{'-uploads' if args.uploads else ''}.{count}.duration", started)
if args.mode == "gui" and not all(r["passed"] for r in results["runs"].values()):
    raise SystemExit("Performance gate failed; inspect report.json")
