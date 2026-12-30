#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
"""Write golden values from Road's Python geometry code for the Rust tests.

Usage (from the repo root, scratch = a directory in the session scratchpad):

    unzip -q "../FreeCad Road/Road-main.zip" 'Road-main/freecad/road/*' -d "$scratch"
    uv run --no-project --with scipy python -I tools/ref_dump.py \
        "$scratch/Road-main/freecad" crates/civil_engine/tests/golden

Road keeps LandXML points in file order, (northing, easting), and so does
civil_engine. Every case below is written in that frame.
"""

import json
import math
import sys
from pathlib import Path

road_root, out_dir = Path(sys.argv[1]), Path(sys.argv[2])
sys.path.insert(0, str(road_root))

from road.geometry.alignment.alignment import Alignment  # noqa: E402


def polar(p, angle, dist):
    """Point at `dist` from `p` along math angle `angle` in the (N, E) frame."""
    return (p[0] + dist * math.cos(angle), p[1] + dist * math.sin(angle))


def line_curve_line(start, azimuth_deg, l1, radius, delta_deg, rot, l2):
    """CoordGeom for tangent, circular curve, tangent.

    In the (N, E) frame the azimuth is the math angle, and a true clockwise
    curve turns the direction angle up (Road's 'cw' convention).
    """
    a = math.radians(azimuth_deg)
    delta = math.radians(delta_deg)
    sign = 1.0 if rot == "cw" else -1.0
    p1 = polar(start, a, l1)
    center = polar(p1, a + sign * math.pi / 2, radius)
    start_angle = a - sign * math.pi / 2
    p2 = polar(center, start_angle + sign * delta, radius)
    a2 = a + sign * delta
    p3 = polar(p2, a2, l2)
    return [
        {"Type": "Line", "Start": start, "End": p1},
        {"Type": "Curve", "rot": rot, "Start": p1, "Center": center, "End": p2},
        {"Type": "Line", "Start": p2, "End": p3},
    ]


CASES = {
    "lcl_cw": {
        "name": "lcl_cw",
        "staStart": 1000.0,
        "CoordGeom": line_curve_line((5000.0, 2000.0), 30.0, 120.0, 200.0, 40.0, "cw", 150.0),
    },
    "lcl_ccw_equation": {
        "name": "lcl_ccw_equation",
        "staStart": 0.0,
        "CoordGeom": line_curve_line((100.0, 300.0), 135.0, 80.0, 150.0, 65.0, "ccw", 200.0),
        # Gap equation on the last tangent: 300 back = 350 ahead.
        "StaEquation": [{"staBack": 300.0, "staAhead": 350.0, "staInternal": 300.0}],
    },
    "big_arc": {
        "name": "big_arc",
        "staStart": 0.0,
        "CoordGeom": line_curve_line((0.0, 0.0), 0.0, 40.0, 50.0, 200.0, "cw", 40.0),
    },
}


def frange(a, b, step):
    out, x = [], a
    while x <= b + 1e-9:
        out.append(x)
        x += step
    return out


def dump(case):
    al = Alignment(case)
    sta0, sta1 = al.get_sta_start(), al.get_sta_end()

    sample = sorted(set(frange(sta0, sta1, 7.3) + [sta1]))
    points = []
    for s in sample:
        try:
            p = al.get_point_at_station(s)
            (o, v) = al.get_orthogonal_at_station(s, "left")
            points.append({"station": s, "point": p, "left_point": o, "left": v})
        except ValueError:
            points.append({"station": s, "point": None})

    # Station/offset probes: off both sides of sampled points, plus points
    # past the ends and near the curve centre.
    probes = []
    for s in sample[::2]:
        try:
            p, v = al.get_orthogonal_at_station(s, "left")
        except ValueError:
            continue
        for off in (-12.5, 0.0, 7.25):
            probes.append((p[0] + off * v[0], p[1] + off * v[1]))
    first, last = al.elements[0], al.elements[-1]
    probes.append(polar(first.start_point, first.direction + math.pi, 25.0))
    probes.append(polar(last.end_point, last.direction, 25.0))
    curves = [e for e in al.elements if e.get_type() == "Curve"]
    if curves:
        probes.append(tuple(curves[0].center_point))
    staoff = [{"point": q, "result": list(al.get_station_offset(q))} for q in probes]

    conversions = []
    for s in frange(sta0 - 5.0, sta1 + 5.0, 12.5):
        conversions.append({
            "station": s,
            "internal": al.station_to_internal(s),
            "back": al.internal_to_station(s),
        })

    return {
        "input": case,
        "length": al.get_length(),
        "sta_start": sta0,
        "sta_end": sta1,
        "elements": [e.to_dict() for e in al.elements],
        "points": points,
        "station_offset": staoff,
        "conversions": conversions,
        "stations_default": al.generate_stations(),
        "stations_mixed": al.generate_stations(increments={"Line": 20.0, "Curve": 5.0}),
    }


# from_pis: only at 90° deflections, where Road's simple-curve tangent
# (R / tan(Δ/2)) equals the correct R · tan(Δ/2). See build.rs.
FROM_PIS = [
    {"point": (0.0, 0.0)},
    {"point": (200.0, 0.0), "radius": 100.0},
    {"point": (200.0, 300.0), "radius": 50.0},
    {"point": (500.0, 300.0)},
]


def dump_from_pis(pis):
    al = Alignment.from_pis(pis)
    return {"pis": pis, "elements": [e.to_dict() for e in al.elements]}


def raw_coord_geom(pis):
    """The CoordGeom Road's from_pis builds, before Alignment fills it in."""
    geom, prev_end = [], pis[0]["point"]
    for i in range(1, len(pis) - 1):
        seg = Alignment._create_segment_geometry(pis[i - 1], pis[i], pis[i + 1], prev_end)
        geom.extend(seg)
        if seg:
            prev_end = seg[-1]["End"]
    geom.append({"Type": "Line", "Start": prev_end, "End": pis[-1]["point"]})
    return geom


def no_inf(v):
    """JSON has no infinity: write it as LandXML does."""
    if isinstance(v, float) and math.isinf(v):
        return "INF"
    if isinstance(v, dict):
        return {k: no_inf(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [no_inf(x) for x in v]
    return v


# Spiral-curve-spiral from PIs, with equal spiral lengths at each PI: Road's
# builder is right only for those (it ignores the shift between unequal
# spirals) and only with spirals (its simple-curve tangent is R / tan(Δ/2)).
SPIRAL_CASES = {
    "scs_cw": (1000.0, [
        {"point": (5000.0, 2000.0)},
        {"point": (5300.0, 2000.0), "radius": 200.0, "spiral_in": 60.0, "spiral_out": 60.0},
        {"point": polar((5300.0, 2000.0), math.radians(50.0), 400.0)},
    ]),
    "scs_ccw_two": (0.0, [
        {"point": (100.0, 300.0)},
        {"point": polar((100.0, 300.0), math.radians(135.0), 350.0), "radius": 150.0, "spiral_in": 40.0, "spiral_out": 40.0},
        {"point": polar(polar((100.0, 300.0), math.radians(135.0), 350.0), math.radians(65.0), 500.0),
         "radius": 300.0, "spiral_in": 80.0, "spiral_out": 80.0},
        {"point": polar(polar(polar((100.0, 300.0), math.radians(135.0), 350.0), math.radians(65.0), 500.0),
                        math.radians(140.0), 300.0)},
    ]),
}


out_dir.mkdir(parents=True, exist_ok=True)
path = out_dir / "from_pis_90.json"
path.write_text(json.dumps(dump_from_pis(FROM_PIS), indent=1))
print(f"wrote {path}")
for name, case in CASES.items():
    path = out_dir / f"{name}.json"
    path.write_text(json.dumps(dump(case), indent=1))
    print(f"wrote {path}")
for name, (sta, pis) in SPIRAL_CASES.items():
    case = {"name": name, "staStart": sta, "CoordGeom": raw_coord_geom(pis)}
    data = dump(case)
    data["pis"] = pis
    path = out_dir / f"{name}.json"
    path.write_text(json.dumps(no_inf(data), indent=1))
    print(f"wrote {path}")
