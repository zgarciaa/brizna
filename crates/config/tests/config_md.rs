//! `docs/config.md` against `Config`: every key, enum value and default.
//!
//! The keys come from `Config`'s own `Deserialize`, run on a deserializer
//! that records the fields each struct asks for, so a key added to the
//! config fails here until it is documented.

use brizna_config::Config;
use serde::de::value::{Error, MapDeserializer, StrDeserializer};
use serde::de::{DeserializeSeed, Deserializer, Error as _, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, forward_to_deserialize_any};
use std::collections::BTreeMap;

/// The reference, with LF line ends (a checkout may have CRLF).
fn doc() -> String {
    include_str!("../../../docs/config.md").replace('\r', "")
}

/// A key `Config` reads.
#[derive(Debug, Default)]
struct Key {
    /// The values of an enum.
    values: &'static [&'static str],
    /// No default: left out, it is `None`.
    optional: bool,
}

/// Deserializes the value at `path`, recording the keys under it.
struct Probe<'a> {
    path: String,
    optional: bool,
    keys: &'a mut BTreeMap<String, Key>,
}

impl Probe<'_> {
    fn leaf(&mut self, values: &'static [&'static str]) {
        self.keys.insert(self.path.clone(), Key { values, optional: self.optional });
    }
}

/// The fields of the struct at `path`, one after another.
struct Fields<'a> {
    path: String,
    names: std::slice::Iter<'static, &'static str>,
    current: &'static str,
    keys: &'a mut BTreeMap<String, Key>,
}

impl<'de> MapAccess<'de> for Fields<'_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        let Some(name) = self.names.next() else { return Ok(None) };
        self.current = name;
        let name: StrDeserializer<Error> = name.into_deserializer();
        seed.deserialize(name).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let path = match self.path.as_str() {
            "" => self.current.to_string(),
            p => format!("{p}.{}", self.current),
        };
        seed.deserialize(Probe { path, optional: false, keys: self.keys })
    }
}

/// A list of one element, at the path of the list: strings make the list a
/// key, tables make each of their fields one (`shells.name`).
struct OneElement<'a>(Option<Probe<'a>>);

impl<'de> SeqAccess<'de> for OneElement<'_> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        self.0.take().map(|p| seed.deserialize(p)).transpose()
    }
}

impl<'de> Deserializer<'de> for Probe<'_> {
    type Error = Error;

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_map(Fields { path: self.path, names: fields.iter(), current: "", keys: self.keys })
    }

    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        _name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.leaf(variants);
        let first: StrDeserializer<Error> = variants[0].into_deserializer();
        visitor.visit_enum(first)
    }

    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.optional = true;
        visitor.visit_some(self)
    }

    fn deserialize_bool<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.leaf(&[]);
        visitor.visit_bool(true)
    }

    fn deserialize_f32<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.leaf(&[]);
        visitor.visit_f32(1.0)
    }

    fn deserialize_u64<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.leaf(&[]);
        visitor.visit_u64(1)
    }

    fn deserialize_string<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.leaf(&[]);
        visitor.visit_str("x")
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_seq(OneElement(Some(self)))
    }

    fn deserialize_map<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        self.leaf(&[]);
        visitor.visit_map(MapDeserializer::<_, Error>::new(std::iter::empty::<((), ())>()))
    }

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Error> {
        Err(Error::custom(format!("{}: a type this test does not know: add it to `Probe`", self.path)))
    }

    forward_to_deserialize_any! {
        i8 i16 i32 i64 i128 u8 u16 u32 u128 f64 char str bytes byte_buf
        unit unit_struct newtype_struct tuple tuple_struct identifier ignored_any
    }
}

/// A row of a key table in `docs/config.md`.
struct Row {
    path: String,
    /// The default as TOML; `None` when it says `unset` or `required`.
    default: Option<String>,
    required: bool,
    /// In a list of tables: ``## `[[section]]` ``.
    list: bool,
    text: String,
}

/// The rows of every key table: under `## Top-level keys` and each
/// ``## `[section]` `` or ``## `[[section]]` ``, except `[keys]`, whose
/// tables list actions and key names (`keymap.rs` in `brizna-app` checks
/// them).
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    let mut section = String::new();
    let mut list = false;
    for line in doc().lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let name = h.strip_prefix("`[").and_then(|s| s.strip_suffix("]`")).unwrap_or("");
            list = name.starts_with('[');
            section = name.trim_matches(['[', ']']).to_string();
            continue;
        }
        if section == "keys" || !line.starts_with("| `") {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 5, "key, type, default, applies, what it does: {line}");
        let key = cells[0].trim_matches('`');
        rows.push(Row {
            path: if section.is_empty() { key.to_string() } else { format!("{section}.{key}") },
            default: (!matches!(cells[2], "unset" | "required")).then(|| cells[2].trim_matches('`').to_string()),
            required: cells[2] == "required",
            list,
            text: line.to_string(),
        });
    }
    rows
}

fn config_keys() -> BTreeMap<String, Key> {
    let mut keys = BTreeMap::new();
    Config::deserialize(Probe { path: String::new(), optional: false, keys: &mut keys }).unwrap();
    keys
}

#[test]
fn every_key_is_documented() {
    let mut keys = config_keys();
    // The probe sees nested keys, options and enums.
    assert!(keys.contains_key("font.size") && keys["shell.program"].optional);
    assert_eq!(keys["theme"].values, ["dark", "light", "system"]);
    // Lists: of strings, a key; of tables, their fields.
    assert!(keys.contains_key("shell.args") && keys.contains_key("shells.name") && !keys.contains_key("shells"));

    assert!(keys.remove("keys").is_some() && doc().contains("\n## `[keys]`\n"), "the [keys] section");
    let rows = rows();
    for (path, key) in &keys {
        let found: Vec<&Row> = rows.iter().filter(|r| r.path == *path).collect();
        assert_eq!(found.len(), 1, "docs/config.md needs one row for `{path}`");
        for v in key.values {
            assert!(found[0].text.contains(&format!("`\"{v}\"`")), "docs/config.md: `{path}` does not list \"{v}\"");
        }
        let unset = found[0].default.is_none() && !found[0].required;
        assert_eq!(unset, key.optional, "docs/config.md: the default of `{path}`");
    }
    for r in &rows {
        assert!(keys.contains_key(&r.path), "docs/config.md documents `{}`, which is no key", r.path);
    }
}

#[test]
fn the_documented_defaults_are_the_defaults() {
    // Dotted keys, so the order of the sections does not matter.
    let rows = rows();
    let toml: String = rows
        .iter()
        .filter(|r| !r.list)
        .filter_map(|r| Some(format!("{} = {}\n", r.path, r.default.as_ref()?)))
        .collect();
    assert_eq!(brizna_config::parse(&toml).unwrap(), Config::default(), "{toml}");

    // A list of tables is empty by default; an entry needs the required keys
    // (strings), and the defaults it leaves out are the documented ones.
    let (required, others): (Vec<&Row>, Vec<&Row>) = rows.iter().filter(|r| r.list).partition(|r| r.required);
    let entry = |skip: Option<&str>, defaults: bool| {
        let key = |r: &Row| r.path.split_once('.').unwrap().1.to_string();
        let mut t = "[[shells]]\n".to_string();
        for r in required.iter().filter(|r| Some(r.path.as_str()) != skip) {
            t += &format!("{} = \"x\"\n", key(r));
        }
        for r in others.iter().filter(|_| defaults) {
            t += &r.default.as_ref().map_or(String::new(), |d| format!("{} = {d}\n", key(r)));
        }
        brizna_config::parse(&t)
    };
    assert!(!required.is_empty() && required.iter().chain(&others).all(|r| r.path.starts_with("shells.")));
    assert_eq!(entry(None, false).unwrap(), entry(None, true).unwrap());
    for r in &required {
        assert!(entry(Some(&r.path), true).is_err(), "`{}` is not required", r.path);
    }
}

#[test]
fn the_examples_parse() {
    let mut examples = 0;
    for block in doc().split("```toml\n").skip(1) {
        let text = block.split("```").next().unwrap();
        if let Err(e) = brizna_config::parse(text) {
            panic!("docs/config.md: {e}\n{text}");
        }
        examples += 1;
    }
    assert!(examples > 0);
}
