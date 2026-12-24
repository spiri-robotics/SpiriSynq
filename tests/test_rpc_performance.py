"""Exercise the real harness with small samples. Timing assertions use synthetic runs."""

import json
import subprocess
import sys

import pytest

from scripts.bench_rpc import compare, report, stream_summary


def test_sustained_regression_and_one_noisy_run():
    base = [[100] * 100] * 6
    noisy = [[900] * 100] + base[1:]
    assert compare(base, noisy, 50, 0.15) == (0, 1, False)
    assert compare(base, [[130]] * 4 + base[:2], 50, 0.15)[2] is False
    assert compare(base, [[130]] * 5 + base[:1], 50, 0.15)[2] is True
    assert compare(base, [[90]] * 6, 50, 0.15)[2] is False


def test_overall_and_paired_changes_can_differ():
    rounds = [
        {"base": {"add": [old]}, "candidate": {"add": [new]}}
        for old, new in [(50, 60), (100, 105), (110, 132)]
    ]
    table, _ = report(rounds)
    assert "add | p50 | 100.0 | 105.0 | +5.0% | +20.0% | 3/3" in table


def test_tail_latency_can_regress_while_the_median_stays_flat():
    pair = {
        "base": {"ping": [100] * 100},
        "candidate": {"ping": [100] * 90 + [200] * 10, "raw": [123]},
    }
    table, warnings = report([pair] * 6)
    assert "ping | p50 | 100.0 | 100.0" in table
    assert "raw | p50 | — | 123.0" in table
    assert len(warnings) == 1
    assert "ping p95" in warnings[0]


def test_stream_trace_distinguishes_first_middle_and_terminal_gaps():
    sent = list(range(65))
    calls = []
    for i in (0, 20, 20, 64):
        received = [t + (2_000_000 if t > i else 0) for t in range(66)]
        calls.append((sent, received))
    calls.append((sent, list(range(66))))
    summary = stream_summary(calls)
    assert "5 calls" in summary
    assert "before first reply 1, between replies 2, after last reply 1" in summary
    with pytest.raises(ValueError, match="64 traced replies"):
        stream_summary([(sent, received[:-1])])


def test_measure_real_peers(tmp_path):
    output = tmp_path / "raw.json"
    traces = tmp_path / "traces.json"
    result = subprocess.run(
        [
            sys.executable,
            "scripts/bench_rpc.py",
            "--rounds",
            "1",
            "--samples",
            "2",
            "--stream-gap-us",
            "8",
            "--trace-stream",
            str(traces),
            "--output",
            str(output),
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=180,
    )
    assert "ping | p50" in result.stdout
    assert "Separate unpaced stream trace" in result.stdout
    (call,) = json.loads(traces.read_text())[0]["candidate"]
    sent, received = call
    assert len(sent) == 65 and len(received) == 66
    assert sorted(sent) == sent and sorted(received) == received
    assert received[0] <= sent[0] <= sent[-1] <= received[-1]
    samples = json.loads(output.read_text())[0]["candidate"]
    assert set(samples) == {
        "ping",
        "add",
        "64 integers",
        "first of 64",
        "64 integers (8 µs Python pause)",
        "1 B write",
        "1 MiB write",
        "64 MiB read",
    }
    assert len(samples["ping"]) == 2
    assert all(t > 0 for values in samples.values() for t in values)
