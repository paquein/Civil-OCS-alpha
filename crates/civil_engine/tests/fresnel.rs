//! fresnel.rs against scipy.special.fresnel (tools/fresnel_dump.py).

use civil_engine::alignment::fresnel::fresnel;
use serde_json::Value;

#[test]
fn matches_scipy() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/fresnel.json");
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut worst = 0.0f64;
    for row in g["rows"].as_array().unwrap() {
        let r: Vec<f64> = row.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let (s, c) = fresnel(r[0]);
        let err = (s - r[1]).abs().max((c - r[2]).abs());
        worst = worst.max(err);
        assert!(err < 1e-12, "t={} S={s} vs {} C={c} vs {}", r[0], r[1], r[2]);
    }
    eprintln!("worst error {worst:e}");
}
