// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::Point;

#[test]
fn reads_tin_surfaces() {
    let xml = r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units><Metric linearUnit="meter"/></Units>
  <Surfaces>
    <Surface name="EG" desc="Existing ground">
      <Definition surfType="TIN">
        <Pnts>
          <P id="1">0 0 10</P>
          <P id="2">0 10 10</P>
          <P id="3">10 0 20</P>
          <P id="4">10 10 20</P>
          <P id="5">20 20</P>
        </Pnts>
        <Faces>
          <F>1 2 3</F>
          <F>2 4 3</F>
          <F i="1">3 4 1</F>
          <F>1 2 99</F>
        </Faces>
      </Definition>
    </Surface>
    <Surface name="Grid"><Definition surfType="grid"/></Surface>
  </Surfaces>
</LandXML>"#;
    let x = civil_landxml::parse(xml).unwrap();
    assert_eq!(x.surfaces.len(), 1);
    let s = &x.surfaces[0];
    assert_eq!((s.name.as_str(), s.desc.as_deref()), ("EG", Some("Existing ground")));
    assert_eq!((s.tin.vertices.len(), s.tin.triangles.len()), (4, 2));
    assert!((s.tin.elevation_at(Point::new(5.0, 2.0)).unwrap() - 15.0).abs() < 1e-9);
    // Counter-clockwise in plan.
    for t in &s.tin.triangles {
        let [a, b, c] = t.map(|i| s.tin.vertices[i as usize]);
        assert!((b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0]) > 0.0);
    }
    let w = x.warnings.join("\n");
    assert!(w.contains("point 5 has no elevation") && w.contains("1 face") && w.contains("grid surface"), "{w}");
}
