//! Shared wire guards for the CLI, Studio and MCP. A duplicate option ID
//! changes the model. Reject it before conversion to serde_json::Value.
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::fmt;

struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON with unique field names")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut obj: M) -> Result<Unique, M::Error> {
                let mut map = serde_json::Map::new();
                while let Some(key) = obj.next_key::<String>()? {
                    if map.contains_key(&key) {
                        return Err(M::Error::custom("Duplicate JSON field or option ID"));
                    }
                    map.insert(key, obj.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(map)))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element::<Unique>()? {
                    out.push(item.0)
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_str<E: Error>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_bool<E: Error>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_i64<E: Error>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_u64<E: Error>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_f64<E: Error>(self, value: f64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_unit<E: Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        d.deserialize_any(Read)
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice::<Unique>(bytes)
        .map(|v| v.0)
        .map_err(|e| e.to_string())
}

#[test]
fn reject_duplicate_ids_before_decoding_the_model() {
    assert!(parse(br#"{"menu":{"groups":[{"a":[1],"\u0061":[7]}]}}"#).is_err());
    let bytes = br#"{"input":[0,1,-42,1.25,true,null,{"label":"x"}]}"#;
    assert_eq!(
        parse(bytes).unwrap(),
        serde_json::from_slice::<Value>(bytes).unwrap()
    );
}
