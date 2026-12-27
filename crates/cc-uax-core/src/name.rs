use crate::reader::{FSTRING_LENGTH_BYTES, RawName, Reader, seek_to_table};
use crate::version::ue4;
use anyhow::{Result, bail};

/// `FNameEntrySerialized` writes `uint16 DummyHashes[2]` after the string
/// (`UnrealNames.cpp`).
const NAME_HASH_BYTES: u64 = 4;

pub struct NameMap {
    pub names: Vec<String>,
}

impl NameMap {
    pub fn parse(reader: &mut Reader, offset: i32, count: i32, ue4_version: i32) -> Result<Self> {
        let has_hashes = ue4_version >= ue4::VER_UE4_NAME_HASHES_SERIALIZED;
        let min_entry_bytes = FSTRING_LENGTH_BYTES + if has_hashes { NAME_HASH_BYTES } else { 0 };
        if !seek_to_table(reader, "name table", offset, count, min_entry_bytes)? {
            return Ok(NameMap { names: Vec::new() });
        }

        let mut names = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let s = reader.read_fstring()?;
            if has_hashes {
                reader.skip(NAME_HASH_BYTES)?;
            }
            names.push(s);
        }
        Ok(NameMap { names })
    }

    fn get(&self, index: i32) -> Option<&str> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.names.get(i))
            .map(|s| s.as_str())
    }

    /// Whether `raw` names an entry of this table with a non-negative suffix.
    /// Lets a decoder that is guessing a layout reject bytes that are not a name.
    pub fn is_valid(&self, raw: RawName) -> bool {
        raw.is_valid_for(self.names.len())
    }

    /// Validate even when the caller does not materialize a display string.
    pub fn read_checked_raw(&self, reader: &mut Reader, end: u64, field: &str) -> Result<RawName> {
        let offset = reader.pos();
        let raw = reader.read_raw_name_within(end, field)?;
        if !self.is_valid(raw) {
            bail!(
                "{field} at offset {offset} has invalid FName (index {}, number {}, name count {})",
                raw.index,
                raw.number,
                self.names.len()
            );
        }
        Ok(raw)
    }

    /// The display placeholder from `resolve_raw` must never become decoded evidence.
    pub fn read_checked(&self, reader: &mut Reader, end: u64, field: &str) -> Result<String> {
        Ok(self.resolve_raw(self.read_checked_raw(reader, end, field)?))
    }

    pub fn resolve(&self, index: i32, number: i32) -> String {
        let base = self
            .get(index)
            .map(|s| s.to_owned())
            .unwrap_or_else(|| format!("<invalid_name#{index}>"));
        if number == 0 {
            base
        } else {
            format!("{base}_{}", number as i64 - 1)
        }
    }

    pub fn resolve_raw(&self, raw: RawName) -> String {
        self.resolve(raw.index, raw.number)
    }
}
