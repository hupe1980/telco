// Must-fail fixture for check-purity. A comment naming std::fs or f64 is fine.
use std::collections::HashMap;
pub fn now() -> std::time::SystemTime { std::time::SystemTime::now() }
pub fn read() -> Vec<u8> { std::fs::read("x").unwrap() }
pub fn price() -> f64 { 0.19 }
pub fn raw(p: *const u8) -> u8 { unsafe { *p } }
