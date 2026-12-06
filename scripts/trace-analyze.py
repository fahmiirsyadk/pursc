#!/usr/bin/env python3
"""Zero-dependency analyzer for pursc flight recorder (.p9t) traces."""

import os
import struct
import sys
from collections import Counter, defaultdict

MAGIC = b"P9TR"
TAG_SCHEMA = 0x01
TAG_STR = 0x02
TAG_EVT = 0x03
TAG_TS_RESET = 0x04

FT_U8 = 1
FT_U16 = 2
FT_U32 = 3
FT_U64 = 4
FT_STR = 5

FIELD_STRUCT = {
    FT_U8: ("B", 1),
    FT_U16: ("<H", 2),
    FT_U32: ("<I", 4),
    FT_U64: ("<Q", 8),
    FT_STR: ("<I", 4),
}


def pct(vals, p):
    if not vals:
        return 0
    s = sorted(vals)
    idx = min(len(s) - 1, int(len(s) * p))
    return s[idx]


def fmt_ns(ns):
    if ns >= 1_000_000:
        return f"{ns / 1_000_000:.2f} ms"
    if ns >= 1_000:
        return f"{ns / 1_000:.1f} us"
    return f"{ns} ns"


def parse_trace(path):
    data = open(path, "rb").read()
    if len(data) < 26 or data[:4] != MAGIC:
        raise ValueError(f"{path}: invalid P9TR header")
    version, pid, start_unix_ns, cur_ts = struct.unpack_from("<HIQQ", data, 4)
    if version != 1:
        raise ValueError(f"{path}: unsupported version {version}")

    schemas = {}
    strings = {}
    events = []
    i = 26
    n = len(data)
    min_ts = None
    max_ts = None

    while i < n:
        tag = data[i]
        i += 1
        if tag == TAG_SCHEMA:
            sid, nlen = data[i], data[i + 1]
            i += 2
            sname = data[i : i + nlen].decode("utf-8", errors="replace")
            i += nlen
            nf = data[i]
            i += 1
            fields = []
            for _ in range(nf):
                flen = data[i]
                i += 1
                fname = data[i : i + flen].decode("utf-8", errors="replace")
                i += flen
                ftype = data[i]
                i += 1
                fields.append((fname, ftype))
            schemas[sid] = (sname, fields)
        elif tag == TAG_STR:
            str_id, slen = struct.unpack_from("<IH", data, i)
            i += 6
            strings[str_id] = data[i : i + slen].decode("utf-8", errors="replace")
            i += slen
        elif tag == TAG_TS_RESET:
            (cur_ts,) = struct.unpack_from("<Q", data, i)
            i += 8
        elif tag == TAG_EVT:
            sid = data[i]
            delta = data[i + 1] | (data[i + 2] << 8) | (data[i + 3] << 16)
            i += 4
            cur_ts += delta
            if min_ts is None or cur_ts < min_ts:
                min_ts = cur_ts
            if max_ts is None or cur_ts > max_ts:
                max_ts = cur_ts
            sname, fields = schemas[sid]
            rec = {}
            for fname, ftype in fields:
                fmt, sz = FIELD_STRUCT[ftype]
                (val,) = struct.unpack_from(fmt, data, i)
                i += sz
                if ftype == FT_STR:
                    rec[fname] = strings.get(val, f"<str:{val}>")
                else:
                    rec[fname] = val
            events.append((cur_ts, sname, rec))
        else:
            raise ValueError(f"{path}: unknown record tag {tag:#x} at offset {i - 1}")

    span_ns = 0 if min_ts is None else max(0, max_ts - min_ts)
    return {
        "path": path,
        "pid": pid,
        "size": len(data),
        "start_unix_ns": start_unix_ns,
        "span_ns": span_ns,
        "events": events,
    }


def analyze(paths):
    traces = [parse_trace(p) for p in paths]
    counts = Counter()
    all_http_durs = []
    route_durs = defaultdict(list)
    http_windows = []  # (dur_ns, pid, route, status, start_ts, end_ts, trace_events)
    aff_durs = []
    aff_steps = 0
    alloc_bytes = 0
    alloc_count = 0
    cycle_minor = []
    cycle_major = []

    print("=== Trace Overview ===")
    for tr in traces:
        ev = tr["events"]
        bpe = (tr["size"] / len(ev)) if ev else 0.0
        print(
            f"  {tr['path']} | pid={tr['pid']} | events={len(ev)} | span={fmt_ns(tr['span_ns'])} "
            f"| size={tr['size']} B ({bpe:.1f} B/evt)"
        )
        req_starts = {}
        for ts, sname, rec in ev:
            counts[sname] += 1
            if sname == "HttpReqStart":
                req_starts[rec.get("req_id")] = (ts, f"{rec.get('method', '')} {rec.get('path', '')}")
            elif sname == "HttpReqEnd":
                dur = rec.get("dur_ns", 0)
                rid = rec.get("req_id")
                status = rec.get("status", 0)
                st_info = req_starts.pop(rid, (ts - dur, "<unknown>"))
                route = st_info[1]
                win_start = min(st_info[0], ts - dur)
                all_http_durs.append(dur)
                route_durs[route].append(dur)
                http_windows.append((dur, tr["pid"], route, status, win_start, ts, ev))
            elif sname == "AffFiberRun":
                aff_durs.append(rec.get("dur_ns", 0))
                aff_steps += rec.get("steps", 0)
            elif sname == "AllocChunk":
                alloc_count += 1
                alloc_bytes += rec.get("bytes", 0)
            elif sname == "CycleCollect":
                dur = rec.get("dur_ns", 0)
                if rec.get("major", 0):
                    cycle_major.append(dur)
                else:
                    cycle_minor.append(dur)

    print("\n=== Event Counts by Schema ===")
    for sname, cnt in counts.most_common():
        print(f"  {sname:<18} {cnt}")

    if all_http_durs:
        print("\n=== HTTP Latency Summary ===")
        print(
            f"  ALL ({len(all_http_durs)} reqs): p50={fmt_ns(pct(all_http_durs, 0.50))} "
            f"p90={fmt_ns(pct(all_http_durs, 0.90))} p99={fmt_ns(pct(all_http_durs, 0.99))} "
            f"max={fmt_ns(max(all_http_durs))}"
        )
        for route, durs in sorted(route_durs.items()):
            print(
                f"  {route:<24} n={len(durs):<6} p50={fmt_ns(pct(durs, 0.50))} "
                f"p90={fmt_ns(pct(durs, 0.90))} p99={fmt_ns(pct(durs, 0.99))} max={fmt_ns(max(durs))}"
            )

    if aff_durs:
        print("\n=== AffFiberRun Summary ===")
        print(
            f"  runs={len(aff_durs)} total_steps={aff_steps} "
            f"p50={fmt_ns(pct(aff_durs, 0.50))} p99={fmt_ns(pct(aff_durs, 0.99))} max={fmt_ns(max(aff_durs))}"
        )

    if alloc_count or cycle_minor or cycle_major:
        print("\n=== Allocator & Cycle Collector ===")
        if alloc_count:
            print(f"  AllocChunk: count={alloc_count}, total={alloc_bytes / (1024 * 1024):.2f} MiB")
        if cycle_minor:
            print(
                f"  CycleCollect minor={len(cycle_minor)} "
                f"p99={fmt_ns(pct(cycle_minor, 0.99))} max={fmt_ns(max(cycle_minor))}"
            )
        if cycle_major:
            print(
                f"  CycleCollect major={len(cycle_major)} "
                f"p99={fmt_ns(pct(cycle_major, 0.99))} max={fmt_ns(max(cycle_major))}"
            )

    if http_windows:
        print("\n=== Top 5 Slowest HTTP Requests ===")
        top = sorted(http_windows, key=lambda x: x[0], reverse=True)[:5]
        for idx, (dur, pid, route, status, ws, we, ev) in enumerate(top, 1):
            overlaps = []
            for ts, sname, rec in ev:
                if sname not in ("AllocChunk", "CycleCollect", "AffFiberRun"):
                    continue
                ev_dur = rec.get("dur_ns", 0)
                ev_start = ts - ev_dur
                if ts >= ws and ev_start <= we:
                    if sname == "AllocChunk":
                        overlaps.append(f"AllocChunk({rec.get('bytes', 0)}B, cls={rec.get('size_class', 0)})")
                    elif sname == "CycleCollect":
                        kind = "major" if rec.get("major", 0) else "minor"
                        overlaps.append(f"Cycle({kind}, {fmt_ns(ev_dur)})")
                    else:
                        overlaps.append(f"AffRun({rec.get('steps', 0)} steps, {fmt_ns(ev_dur)})")
            note = ", ".join(overlaps[:6]) + (f" (+{len(overlaps) - 6} more)" if len(overlaps) > 6 else "")
            if not note:
                note = "no overlapping runtime pauses recorded"
            print(f"  #{idx} {route} status={status} pid={pid} dur={fmt_ns(dur)} -> {note}")


def main():
    if len(sys.argv) < 2:
        print(f"Usage: {os.path.basename(sys.argv[0])} <trace.p9t> [...]", file=sys.stderr)
        sys.exit(2)
    analyze(sys.argv[1:])


if __name__ == "__main__":
    main()
