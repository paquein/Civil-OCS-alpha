// SPDX-License-Identifier: LGPL-2.1-or-later
//! A LandXML chain of two curves with no tangent between them (compound or
//! reverse) round-trips through the PI table as one PI with two curves.

use std::f64::consts::PI;

use civil_engine::alignment::build::{from_pis, same_geometry, to_pi_table, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, Element};
use civil_engine::Point;
use civil_landxml::write::{write, Stamp};

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn stamp() -> Stamp {
    Stamp { date: "2026-11-03".into(), time: "06:00:00".into() }
}

#[test]
fn landxml_compound_and_reverse_curves_round_trip_as_one_pi() {
    let deg = |x: f64| x.to_radians();
    for (name, d1, d2, r1, r2) in [
        ("compound", deg(30.0), deg(25.0), 200.0, 300.0),
        ("reverse", deg(30.0), -deg(20.0), 200.0, 250.0),
    ] {
        // Two curves meeting with no tangent between them: PI1 turns d1 from
        // the first tangent, PI2 turns d2 more, and their tangent lengths add
        // up to the PI spacing.
        let pi1 = p(1000.0, 500.0);
        let t1 = r1 * (d1.abs() / 2.0).tan();
        let t2 = r2 * (d2.abs() / 2.0).tan();
        let pi2 = pi1.polar(d1, t1 + t2);
        let pis = [
            Pi::new(pi1.polar(PI, t1 + 2000.0), None),
            Pi::new(pi1, Some(r1)),
            Pi::new(pi2, Some(r2)),
            Pi::new(pi2.polar(d1 + d2, t2 + 2000.0), None),
        ];
        let a = Alignment::new(&AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert!(
            matches!(&a.elements[..], [Element::Line(_), Element::Curve(_), Element::Curve(_), Element::Line(_)]),
            "{name}: {:?}",
            a.elements.iter().map(Element::type_name).collect::<Vec<_>>()
        );

        // LandXML out and back: the reader gets the same two-curve chain.
        let xml = write(name, std::slice::from_ref(&a), &stamp());
        let parsed = civil_landxml::parse(&xml).unwrap();
        assert!(parsed.warnings.is_empty(), "{name}: {:?}", parsed.warnings);
        let back = Alignment::new(&parsed.alignments[0]).unwrap();
        assert!(same_geometry(&a, &back, 1e-9), "{name}: the LandXML round trip");

        // The PI table keeps the pair as one PI with two curves.
        let table = to_pi_table(&back).unwrap();
        assert_eq!(table.len(), 3, "{name}: one row for the pair");
        let m = table[1];
        assert!((m.radius.unwrap() - r1).abs() < 1e-9, "{name}: the first radius");
        assert!((m.radius2.unwrap() - r2).abs() < 1e-9, "{name}: the second radius");
        assert!((m.turn1 - d1).abs() < 1e-9, "{name}: the first curve's turn");

        // And that row builds the geometry the file describes.
        let rebuilt = Alignment::new(&AlignmentData { name: Some(name.into()), coord_geom: from_pis(&table).unwrap(), ..Default::default() }).unwrap();
        assert!(same_geometry(&back, &rebuilt, 1e-6), "{name}: the PI table round trip");
    }
}
