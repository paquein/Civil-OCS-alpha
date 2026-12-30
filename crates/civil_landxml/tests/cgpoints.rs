// SPDX-License-Identifier: LGPL-2.1-or-later
#[test]
fn reads_cgpoints_and_groups() {
    let xml = r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units><Metric linearUnit="meter" angularUnit="decimal degrees" directionUnit="decimal degrees"/></Units>
  <CgPoints>
    <CgPoint name="1" code="EP">5000.0 2000.0 101.5</CgPoint>
    <CgPoint name="2" desc="TOP">5010.0 2005.0 102.0</CgPoint>
    <CgPoint name="CP1">5020.0 2010.0</CgPoint>
    <CgPoint name="bad"></CgPoint>
    <CgPoints name="Edges">
      <CgPoint pntRef="1"/>
      <CgPoint pntRef="CP1"/>
    </CgPoints>
  </CgPoints>
</LandXML>"#;
    let x = civil_landxml::parse(xml).unwrap();
    assert_eq!(x.points.len(), 3);
    assert_eq!((x.points[0].number, x.points[0].desc.as_str(), x.points[0].elevation), (1, "EP", Some(101.5)));
    assert_eq!(x.points[1].desc, "TOP");
    assert_eq!((x.points[2].number, x.points[2].name.as_deref(), x.points[2].elevation), (0, Some("CP1"), None));
    assert_eq!(x.point_groups, vec![("Edges".to_string(), vec!["1".to_string(), "CP1".to_string()])]);
    assert!(x.alignments.is_empty());
    assert!(!x.warnings.iter().any(|w| w.contains("Alignments")), "{:?}", x.warnings);
}
