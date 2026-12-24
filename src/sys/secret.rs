//! API keys, encrypted per Windows user with DPAPI.
use anyhow::Result;
use std::path::Path;
pub fn get(_dir: &Path, _name: &str) -> Option<String> { None }
pub fn set(_dir: &Path, _name: &str, _value: &str) -> Result<()> { super::unsupported() }
