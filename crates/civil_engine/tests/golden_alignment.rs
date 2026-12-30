// SPDX-License-Identifier: LGPL-2.1-or-later
//! Compare the alignment port with golden values from Road's Python
//! (`tools/ref_dump.py`, files in `tests/golden/`).
//!
//! Road's sides are mirrored (see `Side`): its "left" normal is our
//! `Side::Right`, and its offsets have the opposite sign.

use civil_engine::alignment::{Alignment, AlignmentData, Element, Increments, Rotation, Side};
use civil_engine::Point;
use serde_json::Value;

const TOL: f64 = 1e-6;
const CASES: &[&str] = &["lcl_cw", "lcl_ccw_equation", "big_arc", "scs_cw", "scs_ccw_two"];

fn load(name: &str) -> Value {
    let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn pt(v: &Value) -> Point {
    Point::new(f(&v[0]), f(&v[1]))
}

#[track_caller]
fn close(what: &str, got: f64, want: f64) {
    assert!((got - want).abs() <= TOL, "{what}: got {got}, want {want}");
}

#[track_caller]
fn close_pt(what: &str, got: Point, want: Point) {
    close(&format!("{what}.n"), got.n, want.n);
    close(&format!("{what}.e"), got.e, want.e);
}

fn build(g: &Value) -> Alignment {
    let data: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
    Alignment::new(&data).unwrap()
}

#[test]
fn properties() {
    for &name in CASES {
        let g = load(name);
        let a = build(&g);
        close(&format!("{name} length"), a.length, f(&g["length"]));
        close(&format!("{name} sta_start"), a.sta_start, f(&g["sta_start"]));
        close(&format!("{name} sta_end"), a.sta_end(), f(&g["sta_end"]));
        let want = g["elements"].as_array().unwrap();
        assert_eq!(a.elements.len(), want.len());
        for (i, (e, w)) in a.elements.iter().zip(want).enumerate() {
            let at = |k: &str| format!("{name} element {i} {k}");
            assert_eq!(e.type_name(), w["Type"].as_str().unwrap());
            close(&at("staStart"), e.sta_start(), f(&w["staStart"]));
            close(&at("length"), e.length(), f(&w["length"]));
            match e {
                Element::Line(l) => close(&at("dir"), l.direction, f(&w["dir"])),
                // totalX/Y, tanLong/Short and chord differ on purpose (see spiral.rs).
                Element::Spiral(sp) => {
                    let rot = if w["rot"] == "ccw" { Rotation::Ccw } else { Rotation::Cw };
                    assert_eq!(sp.rotation, rot);
                    for (k, v) in [
                        ("constant", sp.constant),
                        ("theta", sp.theta),
                        ("dirStart", sp.dir_start),
                        ("dirEnd", sp.dir_end),
                    ] {
                        close(&at(k), v, f(&w[k]));
                    }
                }
                Element::Curve(c) => {
                    let rot = if w["rot"] == "ccw" { Rotation::Ccw } else { Rotation::Cw };
                    assert_eq!(c.rotation, rot);
                    for (k, v) in [
                        ("radius", c.radius),
                        ("delta", c.delta),
                        ("chord", c.chord),
                        ("tangent", c.tangent),
                        ("midOrd", c.mid_ord),
                        ("external", c.external),
                        ("dirStart", c.dir_start),
                        ("dirEnd", c.dir_end),
                    ] {
                        close(&at(k), v, f(&w[k]));
                    }
                    close_pt(&at("PI"), c.pi.unwrap(), pt(&w["PI"]));
                    let pis = w["pi_points"].as_array().unwrap();
                    assert_eq!(c.pi_points.len(), pis.len(), "{}", at("pi_points"));
                    for (j, (p, q)) in c.pi_points.iter().zip(pis).enumerate() {
                        close_pt(&at(&format!("pi_points[{j}]")), *p, pt(q));
                    }
                }
            }
        }
    }
}

#[test]
fn points_and_normals() {
    for &name in CASES {
        let g = load(name);
        let a = build(&g);
        for p in g["points"].as_array().unwrap() {
            let s = f(&p["station"]);
            let what = format!("{name} @{s}");
            if p["point"].is_null() {
                assert!(a.point_at_station(s).is_err(), "{what}: expected error");
                continue;
            }
            close_pt(&what, a.point_at_station(s).unwrap(), pt(&p["point"]));
            let (o, v) = a.orthogonal_at_station(s, Side::Right).unwrap();
            close_pt(&format!("{what} left point"), o, pt(&p["left_point"]));
            close_pt(&format!("{what} left"), v, pt(&p["left"]));
        }
    }
}

#[test]
fn station_offset() {
    for &name in CASES {
        let g = load(name);
        let a = build(&g);
        for probe in g["station_offset"].as_array().unwrap() {
            let q = pt(&probe["point"]);
            let what = format!("{name} staoff {q:?}");
            let r = &probe["result"];
            // A curve centre is equally far from the whole arc and from the
            // ends of the spirals beside it: any of them is a right answer.
            let is_centre = a.elements.iter().any(|e| matches!(e, Element::Curve(c) if c.center.distance(q) < TOL));
            if is_centre && a.elements.iter().any(|e| matches!(e, Element::Spiral(_))) {
                continue;
            }
            match a.station_offset(q) {
                // Road never rejects a point on a spiral: past an end it snaps to it.
                None => assert!(
                    r[0].is_null() || at_spiral_end(&a, f(&r[0])),
                    "{what}: got None, want {r}"
                ),
                Some((s, o)) => {
                    assert!(!r[0].is_null(), "{what}: got ({s}, {o}), want None");
                    let road_sta = f(&r[0]);
                    let fixed = road_station_fixed(&a, road_sta);
                    close(&format!("{what} station"), s, fixed);
                    if fixed == road_sta {
                        close(&format!("{what} offset"), o, -f(&r[1]));
                    } else {
                        // Road's offset is from the wrong foot too: check that ours leads back to q.
                        let (foot, right) = a.orthogonal_at_station(s, Side::Right).unwrap();
                        close_pt(&format!("{what} rebuilt"), Point::new(foot.n + o * right.n, foot.e + o * right.e), q);
                    }
                }
            }
        }
    }
}

/// Road projects onto an exit spiral (radius growing) from its end, so it
/// reports the distance from the end as if from the start. Mirror it back.
fn road_station_fixed(a: &Alignment, road: f64) -> f64 {
    for e in &a.elements {
        if let Element::Spiral(sp) = e {
            let s0 = sp.sta_start;
            if sp.radius_end > sp.radius_start && road >= s0 && road <= s0 + sp.length {
                return s0 + sp.length - (road - s0);
            }
        }
    }
    road
}

fn at_spiral_end(a: &Alignment, station: f64) -> bool {
    a.elements.iter().any(|e| {
        matches!(e, Element::Spiral(_))
            && ((station - e.sta_start()).abs() < TOL || (station - e.sta_start() - e.length()).abs() < TOL)
    })
}

#[test]
fn station_conversions() {
    for &name in CASES {
        let g = load(name);
        let a = build(&g);
        for c in g["conversions"].as_array().unwrap() {
            let s = f(&c["station"]);
            close(&format!("{name} to_internal({s})"), a.station_to_internal(s), f(&c["internal"]));
            close(&format!("{name} to_station({s})"), a.internal_to_station(s), f(&c["back"]));
        }
    }
}

#[test]
fn generate_stations() {
    let mixed = Increments { line: 20.0, curve: 5.0, spiral: 10.0 };
    for &name in CASES {
        let g = load(name);
        let a = build(&g);
        for (key, inc) in [("stations_default", Increments::default()), ("stations_mixed", mixed)] {
            let got = a.generate_stations(None, None, inc, true).unwrap();
            let want: Vec<f64> = g[key].as_array().unwrap().iter().map(f).collect();
            assert_eq!(got.len(), want.len(), "{name} {key}: {got:?} vs {want:?}");
            for (x, y) in got.iter().zip(&want) {
                close(&format!("{name} {key}"), *x, *y);
            }
        }
    }
}
