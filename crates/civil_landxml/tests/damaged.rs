// SPDX-License-Identifier: LGPL-2.1-or-later
//! Damaged LandXML files (a hand-edited or half-written export): `parse`
//! returns an error for a file that isn't XML, and skips bad elements with
//! a warning instead of panicking. A panic in the plugin would kill it.

#[test]
fn malformed_xml_is_an_error() {
    for xml in ["", "<LandXML", "not xml at all", "<?xml version=\"1.0\"?><LandXML><Alignments>"] {
        assert!(civil_landxml::parse(xml).is_err(), "{xml:?}");
    }
}

#[test]
fn bad_elements_are_skipped_with_a_warning() {
    let cases = [
        // A surface whose faces name points that aren't there.
        r#"<?xml version="1.0"?><LandXML>
            <Surfaces><Surface name="S"><Definition>
              <Pnts><P id="1">1 2</P><P id="2">0 0 0</P></Pnts>
              <Faces><F>1 2 3</F><F>1 1 1</F></Faces>
            </Definition></Surface></Surfaces></LandXML>"#,
        // A line missing its end, and a curve with no radius text.
        r#"<?xml version="1.0"?><LandXML>
            <Alignments><Alignment name="A"><CoordGeom>
              <Line><Start>0 0</Start><End>1</End></Line>
              <Curve rot="cw"><Start>0 0</Start><Center>1 1</Center><End>2 2</End></Curve>
            </CoordGeom></Alignment></Alignments></LandXML>"#,
        // A profile whose PVI text is not two numbers.
        r#"<?xml version="1.0"?><LandXML>
            <Alignments><Alignment name="A"><Profile><ProfAlign>
              <PVI>1</PVI><PVI>a b</PVI><ParaCurve length="x">1 2</ParaCurve>
            </ProfAlign></Profile></Alignment></Alignments></LandXML>"#,
        // An unknown units block, and no body at all.
        r#"<?xml version="1.0"?><LandXML><Units><Foo bar="1"/></Units></LandXML>"#,
        r#"<?xml version="1.0"?><LandXML/>"#,
    ];
    for xml in cases {
        // The point: no panic. Whatever it refuses is named in a warning.
        let _ = civil_landxml::parse(xml);
    }
    let got = civil_landxml::parse(cases[0]).unwrap();
    assert!(got.surfaces.is_empty(), "a surface with no sound face is not made");
    assert!(got.warnings.iter().any(|w| w.contains("S")), "{:?}", got.warnings);
}
