// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::profile::{Source, VCurve};

#[test]
fn reads_profiles() {
    let xml = r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units><Metric linearUnit="meter" angularUnit="decimal degrees" directionUnit="decimal degrees"/></Units>
  <Alignments>
    <Alignment name="CL" staStart="0" length="500">
      <CoordGeom><Line><Start>0 0</Start><End>0 500</End></Line></CoordGeom>
      <Profile name="CL">
        <ProfSurf name="EG" surfRef="Existing">
          <PntList2D>0 100 50 101.5 120 99 500 104</PntList2D>
        </ProfSurf>
        <ProfAlign name="FG">
          <PVI>0 100</PVI>
          <ParaCurve length="80">150 103</ParaCurve>
          <UnsymParaCurve lengthIn="40" lengthOut="60">300 99</UnsymParaCurve>
          <CircCurve radius="2000">420 102</CircCurve>
          <PVI>500 101</PVI>
        </ProfAlign>
        <ProfAlign name="Bad"><PVI>10 1</PVI><PVI>5 2</PVI></ProfAlign>
      </Profile>
    </Alignment>
  </Alignments>
</LandXML>"#;
    let x = civil_landxml::parse(xml).unwrap();
    assert_eq!(x.profiles.len(), 2, "{:?}", x.warnings);
    let by = |n: &str| x.profiles.iter().find(|p| p.name == n).unwrap();
    let eg = by("EG");
    assert_eq!((eg.name.as_str(), eg.alignment.as_str(), eg.pvis.len()), ("EG", "CL", 4));
    assert_eq!(eg.source, Source::Surface { surface: "Existing".into(), offset: 0.0 });
    let fg = by("FG");
    assert_eq!(fg.source, Source::Layout);
    assert_eq!(fg.pvis[1].curve, Some(VCurve::Parabola { length: Some(80.0), k: None }));
    assert_eq!(fg.pvis[2].curve, Some(VCurve::Unsymmetric { length_in: 40.0, length_out: 60.0 }));
    assert_eq!(fg.pvis[3].curve, Some(VCurve::Circular { length: None, radius: Some(2000.0) }));
    let p = fg.profile().unwrap();
    assert!((p.elevation_at(0.0).unwrap() - 100.0).abs() < 1e-9 && (p.elevation_at(500.0).unwrap() - 101.0).abs() < 1e-9);
    assert!(x.warnings.iter().any(|w| w.contains("'Bad'")), "{:?}", x.warnings);
}
