"""Alternate two release builds on one machine and report paired latency changes."""

import argparse
import json
import math
import os
import subprocess
import sys
from itertools import pairwise
from pathlib import Path
from statistics import median

PEER = Path(__file__).with_name("bench_peer.py")


def percentile(values, p):
    if p == 50:
        return median(values)
    return sorted(values)[math.ceil(len(values) * p / 100) - 1]


def compare(base, candidate, p, limit):
    """Require both a material paired change and agreement across launches."""
    ratios = [
        percentile(new, p) / percentile(old, p) for old, new in zip(base, candidate, strict=True)
    ]
    change = median(ratios) - 1
    slower = sum(ratio > 1 for ratio in ratios)
    flagged = len(ratios) >= 4 and slower >= math.ceil(0.75 * len(ratios)) and change > limit
    return change, slower, flagged


def report(rounds):
    lines = [
        "## RPC latency on TCP loopback",
        "",
        "| Operation | Percentile | Base µs | Candidate µs | Change in medians "
        "| Median paired change | Slower rounds |",
        "|---|---|---:|---:|---:|---:|---:|",
    ]
    warnings = []
    names = dict.fromkeys(name for pair in rounds for run in pair.values() for name in run)
    for name in names:
        base = [pair["base"][name] for pair in rounds if name in pair.get("base", {})]
        candidate = [pair["candidate"][name] for pair in rounds if name in pair["candidate"]]
        for p, limit in [(50, 0.15), (95, 0.30)]:
            if p == 95 and min(map(len, base + candidate)) < 20:
                continue
            row = [name, f"p{p}"]
            times = [
                median(percentile(r, p) for r in runs) if runs else None
                for runs in (base, candidate)
            ]
            row.extend(f"{t:.1f}" if t is not None else "—" for t in times)
            if len(base) == len(candidate) == len(rounds):
                change, slower, flagged = compare(base, candidate, p, limit)
                row += [
                    f"{times[1] / times[0] - 1:+.1%}",
                    f"{change:+.1%}",
                    f"{slower}/{len(rounds)}",
                ]
                if flagged:
                    warnings.append(f"{name} p{p} slowed by {change:.1%} across paired runs")
                    row[-2] = f"**{row[-2]}**"
            else:
                row += ["—", "—", "—"]
                if base and not candidate:
                    warnings.append(f"Candidate lacks the {name} benchmark")
            lines.append("| " + " | ".join(row) + " |")
    lines += [
        "",
        "Times are medians across launches. Change in medians compares those two times.",
        "The regression check uses the median of the percentage changes within each pair.",
        "A dash indicates an unavailable comparison. Positive changes mean higher latency.",
    ]
    return "\n".join(lines), warnings


def stream_summary(calls):
    """One largest observed gap per call, including both request and completion."""
    spans = []
    counts = [0, 0, 0]
    for sent, received in calls:
        if len(sent) != 65 or len(received) != 66:
            raise ValueError("expected 64 traced replies")
        spans.append((sent[-1] - sent[0]) / 1000)
        gap, i = max((b - a, i) for i, (a, b) in enumerate(pairwise(received)))
        if gap > 1_000_000:
            counts[0 if i == 0 else 2 if i == 64 else 1] += 1
    return (
        f"{len(calls)} calls, median owner submission span {median(spans):.1f} µs, "
        f"longest gap over 1 ms before first reply {counts[0]}, "
        f"between replies {counts[1]}, after last reply {counts[2]}"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-python", help="Python with the baseline release build installed")
    parser.add_argument("--rounds", type=int, default=6)
    parser.add_argument("--samples", type=int, default=500, help="Unary calls per round")
    parser.add_argument(
        "--stream-gap-us",
        type=int,
        default=0,
        help="Also measure a stream with this Python busy wait between yields on both builds",
    )
    parser.add_argument(
        "--trace-stream",
        type=Path,
        metavar="FILE",
        help="After timing, trace 64 individual submissions and receives in fresh peers (JSON ns)",
    )
    parser.add_argument("--output", type=Path, default=Path("rpc-performance.json"))
    parser.add_argument("--fail-on-regression", action="store_true")
    args = parser.parse_args()
    if args.trace_stream and args.trace_stream.resolve() == args.output.resolve():
        parser.error("trace and timing outputs must be different files")
    if args.stream_gap_us < 0:
        parser.error("the stream gap cannot be negative")
    if args.samples < 1 or args.rounds < 1:
        parser.error("rounds and samples must be positive")
    if args.fail_on_regression and (not args.base_python or args.rounds < 4 or args.samples < 500):
        parser.error("strict comparison needs a base, at least 4 rounds and 500 samples")
    builds = {"candidate": sys.executable}
    if args.base_python:
        builds["base"] = args.base_python

    def run(output, trace=False):
        rounds = []
        count = max(1, args.samples // 5) if trace else args.samples
        env = {
            **os.environ,
            "SYNQ_BENCH_GAP_US": str(0 if trace else args.stream_gap_us),
            "SYNQ_BENCH_TRACE": str(int(trace)),
        }
        for index in range(args.rounds):
            pair = {}
            for label in builds if index % 2 else reversed(builds):
                phase = "Trace" if trace else "Round"
                print(f"{phase} {index + 1}/{args.rounds}  {label}", file=sys.stderr, flush=True)
                raw = subprocess.check_output(
                    [builds[label], str(PEER), str(count)], text=True, timeout=150, env=env
                )
                pair[label] = json.loads(raw)
            rounds.append(pair)
            output.write_text(json.dumps(rounds) + "\n")
        return rounds

    rounds = run(args.output)
    table, warnings = report(rounds)
    if args.trace_stream:
        traces = run(args.trace_stream, trace=True)
        table += "\n\n### Separate unpaced stream trace\n"
        for label in builds:
            calls = [call for pair in traces for call in pair[label]]
            table += f"\n- {label} — {stream_summary(calls)}"
    print(table)
    if summary := os.getenv("GITHUB_STEP_SUMMARY"):
        with Path(summary).open("a") as f:
            print(table, file=f)
    for message in warnings:
        print(f"::warning::{message}" if os.getenv("GITHUB_ACTIONS") else message)
    return int(bool(warnings) and args.fail_on_regression)


if __name__ == "__main__":
    sys.exit(main())
