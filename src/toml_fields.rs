use std::fmt;

use toml::{Table, Value};

#[derive(Debug)]
pub(crate) struct FieldError {
    field: String,
    reason: String,
}

impl FieldError {
    pub(crate) fn new(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for FieldError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.field, self.reason)
    }
}

pub(crate) fn required<'a, T>(
    table: &'a Table,
    prefix: &str,
    key: &str,
    expected: &str,
    convert: fn(&'a Value) -> Option<T>,
) -> Result<T, FieldError> {
    let value = table
        .get(key)
        .ok_or_else(|| FieldError::new(format!("{prefix}{key}"), "missing required field"))?;
    convert(value)
        .ok_or_else(|| FieldError::new(format!("{prefix}{key}"), format!("expected {expected}")))
}

pub(crate) fn check_keys(table: &Table, prefix: &str, allowed: &[&str]) -> Result<(), FieldError> {
    if let Some(key) = table.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(FieldError::new(format!("{prefix}{key}"), "unknown field"));
    }
    Ok(())
}
