//! Refuse non-finite numbers before they are written (Hunt 49).
//!
//! `serde_json` writes a NaN or an infinity as `null`, with no error. A
//! field that is a plain `f64` then fails to load (`invalid type: null,
//! expected f64`), so the whole file (a surface, a profile) is unreadable
//! and the next command that needs it reports it damaged. The old file was
//! already replaced. [`json`] checks first and refuses, naming the object
//! and the field, and the writer never reaches the file.
//!
//! The check is a second serializer that writes nothing: it walks the value
//! once and stops at the first float that is not finite.

use serde::ser::{self, Serialize};

/// The path of the first non-finite number in `v` (field names joined with
/// `.`; a list adds nothing), or `None` when every number is finite.
pub fn first_non_finite<T: Serialize + ?Sized>(v: &T) -> Option<String> {
    let mut c = Checker { path: Vec::new(), found: None };
    let _ = v.serialize(&mut c);
    c.found
}

/// `v` as JSON text (indented if `pretty`), or an error naming `what` and
/// the field when a number in it is NaN or infinite.
pub fn json<T: Serialize + ?Sized>(v: &T, pretty: bool, what: &str) -> Result<String, String> {
    if let Some(at) = first_non_finite(v) {
        let at = if at.is_empty() { String::new() } else { format!(" (field {at})") };
        return Err(format!("Cannot save {what}: a number in it is not finite (NaN or infinity){at}. Nothing was written."));
    }
    let r = if pretty { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) };
    r.map_err(|e| e.to_string())
}

/// Table text (`.csv`) for `what`, or an error naming the row and column
/// when a cell reads `NaN` or `inf`: `format!` spells a bad number that way
/// and the reader then refuses the whole table.
pub fn csv(text: String, what: &str) -> Result<String, String> {
    for (r, line) in text.lines().enumerate() {
        for (c, cell) in line.split(',').enumerate() {
            let t = cell.trim().trim_start_matches(['+', '-']);
            if t.eq_ignore_ascii_case("nan") || t.eq_ignore_ascii_case("inf") || t.eq_ignore_ascii_case("infinity") {
                return Err(format!("Cannot save {what}: line {}, column {} is not a finite number ('{}'). Nothing was written.", r + 1, c + 1, cell.trim()));
            }
        }
    }
    Ok(text)
}

struct Checker {
    path: Vec<&'static str>,
    found: Option<String>,
}

#[derive(Debug)]
struct Stop;
impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped")
    }
}
impl std::error::Error for Stop {}
impl ser::Error for Stop {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Stop
    }
}

impl Checker {
    fn float(&mut self, v: f64) -> Result<(), Stop> {
        if v.is_finite() {
            return Ok(());
        }
        self.found = Some(self.path.join("."));
        Err(Stop)
    }
}

/// Every compound shape is walked the same way.
struct Walk<'a>(&'a mut Checker);

macro_rules! skip {
    ($($f:ident($t:ty)),* $(,)?) => { $(fn $f(self, _: $t) -> Result<(), Stop> { Ok(()) })* };
}

impl<'a> ser::Serializer for &'a mut Checker {
    type Ok = ();
    type Error = Stop;
    type SerializeSeq = Walk<'a>;
    type SerializeTuple = Walk<'a>;
    type SerializeTupleStruct = Walk<'a>;
    type SerializeTupleVariant = Walk<'a>;
    type SerializeMap = Walk<'a>;
    type SerializeStruct = Walk<'a>;
    type SerializeStructVariant = Walk<'a>;

    skip!(serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32), serialize_i64(i64), serialize_i128(i128),
        serialize_u8(u8), serialize_u16(u16), serialize_u32(u32), serialize_u64(u64), serialize_u128(u128), serialize_char(char),
        serialize_str(&str), serialize_bytes(&[u8]));

    fn serialize_f32(self, v: f32) -> Result<(), Stop> {
        self.float(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<(), Stop> {
        self.float(v)
    }
    fn serialize_none(self) -> Result<(), Stop> {
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Stop> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Stop> {
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Stop> {
        Ok(())
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, _: &'static str) -> Result<(), Stop> {
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Result<(), Stop> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(self, _: &'static str, _: u32, _: &'static str, v: &T) -> Result<(), Stop> {
        v.serialize(self)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_tuple(self, _: usize) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
    fn serialize_struct_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Walk<'a>, Stop> {
        Ok(Walk(self))
    }
}

impl Walk<'_> {
    fn item<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        v.serialize(&mut *self.0)
    }
    fn field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), Stop> {
        self.0.path.push(key);
        let r = v.serialize(&mut *self.0);
        // On a hit the path is already copied out; leave it as found.
        if r.is_ok() {
            self.0.path.pop();
        }
        r
    }
}

impl ser::SerializeSeq for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeTuple for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeTupleStruct for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeTupleVariant for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeMap for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Stop> {
        self.item(v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeStruct for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), Stop> {
        self.field(key, v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}
impl ser::SerializeStructVariant for Walk<'_> {
    type Ok = ();
    type Error = Stop;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Result<(), Stop> {
        self.field(key, v)
    }
    fn end(self) -> Result<(), Stop> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies hunt: a composer file saved and loaded with nothing changed
    /// came back with numbers one bit off (`-0.10500000000000001` read as
    /// `-0.105`), since serde_json's default parser is not exact. Every
    /// save would drift; `float_roundtrip` makes the read exact.
    #[test]
    fn numbers_read_back_exactly_as_written() {
        for v in [-0.10500000000000001_f64, -10.606060607478707, -0.20112914609489962, 10.606060607701627, 0.1 + 0.2] {
            let text = json(&v, false, "x").unwrap();
            assert_eq!(serde_json::from_str::<f64>(&text).unwrap().to_bits(), v.to_bits(), "{text}");
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value.as_f64().unwrap().to_bits(), v.to_bits(), "{text} via Value");
        }
    }

    #[derive(serde::Serialize)]
    struct Inner {
        z: f64,
    }
    #[derive(serde::Serialize)]
    struct Outer {
        name: String,
        pts: Vec<[f64; 2]>,
        inner: Vec<Inner>,
        opt: Option<f64>,
    }

    fn sample(z: f64, x: f64) -> Outer {
        Outer { name: "A".into(), pts: vec![[0.0, 1.0], [x, 2.0]], inner: vec![Inner { z }], opt: Some(1.0) }
    }

    #[test]
    fn finite_values_pass_and_match_serde_json() {
        let v = sample(1.5, 2.0);
        assert_eq!(first_non_finite(&v), None);
        assert_eq!(json(&v, false, "x").unwrap(), serde_json::to_string(&v).unwrap());
        assert_eq!(json(&v, true, "x").unwrap(), serde_json::to_string_pretty(&v).unwrap());
    }

    #[test]
    fn a_table_cell_that_reads_nan_or_inf_is_refused() {
        assert!(csv("a,b\n1,2.5\n-3,\n".into(), "t").is_ok());
        for bad in ["NaN", "inf", "-inf", "+Infinity"] {
            let e = csv(format!("a,b\n1,{bad}\n"), "table T").unwrap_err();
            assert!(e.contains("table T") && e.contains("line 2, column 2"), "{e}");
        }
    }

    #[test]
    fn a_nan_or_infinity_is_found_and_named() {
        assert_eq!(first_non_finite(&sample(f64::NAN, 2.0)).as_deref(), Some("inner.z"));
        assert_eq!(first_non_finite(&sample(1.0, f64::INFINITY)).as_deref(), Some("pts"));
        assert_eq!(first_non_finite(&sample(1.0, f64::NEG_INFINITY)).as_deref(), Some("pts"));
        let mut o = sample(1.0, 2.0);
        o.opt = Some(f64::NAN);
        assert_eq!(first_non_finite(&o).as_deref(), Some("opt"));
        assert_eq!(first_non_finite(&f64::NAN).as_deref(), Some(""));
        let e = json(&sample(f64::NAN, 2.0), false, "surface 'Ground'").unwrap_err();
        assert!(e.contains("surface 'Ground'") && e.contains("inner.z") && e.contains("Nothing was written"), "{e}");
    }

    /// What the check guards against: serde_json writes the NaN as `null` and
    /// the same type then cannot be read back.
    #[test]
    fn serde_json_alone_writes_a_file_it_cannot_read() {
        #[derive(serde::Serialize, serde::Deserialize)]
        struct P {
            z: f64,
        }
        let text = serde_json::to_string(&P { z: f64::NAN }).unwrap();
        assert_eq!(text, r#"{"z":null}"#);
        assert!(serde_json::from_str::<P>(&text).is_err());
        assert!(json(&P { z: f64::NAN }, false, "p").is_err());
    }
}
