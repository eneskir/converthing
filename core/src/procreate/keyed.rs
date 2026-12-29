//! Follows the references of an NSKeyedArchiver property list.

use std::io::Cursor;

use plist::{Dictionary, Value};

use crate::error::{Result, damaged};

pub struct Keyed {
    objects: Vec<Value>,
    root: usize,
}

#[derive(Clone, Copy)]
pub struct Object<'a> {
    archive: &'a Keyed,
    fields: &'a Dictionary,
}

impl Keyed {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let Ok(Value::Dictionary(mut top)) = Value::from_reader(Cursor::new(bytes)) else {
            return damaged("Document.archive is not a property list");
        };
        let root = top
            .get("$top")
            .and_then(Value::as_dictionary)
            .and_then(|t| t.get("root"))
            .and_then(Value::as_uid)
            .map(|uid| uid.get() as usize);
        match (root, top.remove("$objects")) {
            (Some(root), Some(Value::Array(objects))) => Ok(Self { objects, root }),
            _ => damaged("Document.archive has no root object"),
        }
    }

    pub fn root(&self) -> Result<Object<'_>> {
        match self.objects.get(self.root) {
            Some(Value::Dictionary(fields)) => Ok(Object { archive: self, fields }),
            _ => damaged("Document.archive has no root object"),
        }
    }

    fn resolve<'a>(&'a self, value: &'a Value) -> Option<&'a Value> {
        let target = match value {
            Value::Uid(uid) => self.objects.get(uid.get() as usize)?,
            other => other,
        };
        (target.as_string() != Some("$null")).then_some(target)
    }
}

impl<'a> Object<'a> {
    fn value(self, key: &str) -> Option<&'a Value> {
        self.archive.resolve(self.fields.get(key)?)
    }

    pub fn has(self, key: &str) -> bool {
        self.value(key).is_some()
    }

    pub fn object(self, key: &str) -> Option<Object<'a>> {
        let fields = self.value(key)?.as_dictionary()?;
        Some(Object { archive: self.archive, fields })
    }

    pub fn list(self, key: &str) -> Result<Vec<Object<'a>>> {
        let Some(items) = self.object(key).and_then(|o| o.fields.get("NS.objects")).and_then(Value::as_array) else {
            return damaged(format!("the list {key} is missing"));
        };
        let object = |item| Some(Object { archive: self.archive, fields: self.archive.resolve(item)?.as_dictionary()? });
        match items.iter().map(object).collect() {
            Some(objects) => Ok(objects),
            None => damaged(format!("the list {key} is broken")),
        }
    }

    pub fn text(self, key: &str) -> Option<&'a str> {
        match self.value(key)? {
            Value::String(text) => Some(text),
            Value::Dictionary(fields) => fields.get("NS.string")?.as_string(),
            _ => None,
        }
    }

    pub fn data(self, key: &str) -> Option<&'a [u8]> {
        match self.value(key)? {
            Value::Data(bytes) => Some(bytes),
            Value::Dictionary(fields) => fields.get("NS.data")?.as_data(),
            _ => None,
        }
    }

    pub fn flag(self, key: &str) -> bool {
        self.value(key).and_then(Value::as_boolean).unwrap_or(false)
    }

    pub fn integer(self, key: &str) -> Option<i64> {
        self.value(key)?.as_signed_integer()
    }

    pub fn number(self, key: &str) -> Option<f64> {
        let value = self.value(key)?;
        value.as_real().or_else(|| value.as_signed_integer().map(|n| n as f64))
    }
}
