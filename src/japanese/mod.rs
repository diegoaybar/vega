//! Japanese study support: word splitting with readings, romaji, and JMdict
//! lookups that understand conjugated forms.

pub mod deinflect;
pub mod dict;
pub mod kanji;
pub mod romaji;
#[cfg(target_os = "macos")]
pub mod tokenize;
