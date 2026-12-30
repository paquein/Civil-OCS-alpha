// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::alignment::Alignment;

fn doc(units: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units>{units}</Units>
  <CgPoints><CgPoint name="1">1000 2000 300</CgPoint></CgPoints>
  <Alignments><Alignment name="A" staStart="100" length="1000">
    <CoordGeom>
      <Line staStart="100" length="500"><Start>0 0</Start><End>0 500</End></Line>
      <Curve rot="cw" crvType="arc" radius="400" length="500"><Start>0 500</Start><Center>-400 500</Center><End>-400 900</End></Curve>
    </CoordGeom>
    <Profile name="A"><ProfAlign name="FG"><PVI>100 10</PVI><ParaCurve length="200">500 20</ParaCurve><PVI>900 12</PVI></ProfAlign></Profile>
  </Alignment></Alignments>
  <Surfaces><Surface name="S"><Definition surfType="TIN">
    <Pnts><P id="1">0 0 10</P><P id="2">0 100 10</P><P id="3">100 0 20</P></Pnts><Faces><F>1 2 3</F></Faces>
  </Definition></Surface></Surfaces>
</LandXML>"#
    )
}

#[test]
fn feet_become_metres() {
    let m = civil_landxml::parse(&doc(r#"<Metric linearUnit="meter" angularUnit="decimal degrees" directionUnit="decimal degrees"/>"#)).unwrap();
    let f = civil_landxml::parse(&doc(r#"<Imperial linearUnit="foot" angularUnit="decimal degrees" directionUnit="decimal degrees"/>"#)).unwrap();
    let us = civil_landxml::parse(&doc(r#"<Imperial linearUnit="USSurveyFoot"/>"#)).unwrap();
    assert!(f.warnings.iter().any(|w| w.contains("foot")), "{:?}", f.warnings);
    for (x, k) in [(&f, 0.3048), (&us, 1200.0 / 3937.0)] {
        let (am, af) = (Alignment::new(&m.alignments[0]).unwrap(), Alignment::new(&x.alignments[0]).unwrap());
        assert!((af.length - am.length * k).abs() < 1e-9 && (af.sta_start - am.sta_start * k).abs() < 1e-9);
        for t in [0.0, 0.25, 0.6, 1.0] {
            let (pm, pf) = (am.point_at_station(am.sta_start + t * am.length).unwrap(), af.point_at_station(af.sta_start + t * af.length).unwrap());
            assert!((pf.n - pm.n * k).abs() < 1e-9 && (pf.e - pm.e * k).abs() < 1e-9, "{t}");
        }
        assert!((x.points[0].northing - 1000.0 * k).abs() < 1e-9 && (x.points[0].elevation.unwrap() - 300.0 * k).abs() < 1e-9);
        assert!((x.surfaces[0].tin.vertices[2][2] - 20.0 * k).abs() < 1e-9);
        let (pm, pf) = (m.profiles[0].profile().unwrap(), x.profiles[0].profile().unwrap());
        assert!((pf.elevation_at(450.0 * k).unwrap() - pm.elevation_at(450.0).unwrap() * k).abs() < 1e-9);
    }
    assert!(civil_landxml::parse(&doc(r#"<Metric linearUnit="furlong"/>"#)).is_err());
}
