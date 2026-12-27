use anyhow::{Result, bail};
use byteorder::{LittleEndian, ReadBytesExt};
use std::io::{Cursor, Read, Seek, SeekFrom};

/// Serialized size of an `FName` reference (name index + number). Counts and
/// windows are checked against this before a name is read.
pub const RAW_NAME_BYTES: u64 = 8;

/// The `int32` length that precedes every `FString` payload, and therefore the
/// smallest number of bytes an `FString` array entry can occupy.
pub const FSTRING_LENGTH_BYTES: u64 = 4;

/// Largest count this parser will honour from an export payload before using it
/// to allocate or to drive a loop.
///
/// Header tables are bounded by the file instead (see [`seek_to_table`]): a real
/// package can legitimately declare more names than this, but no single property
/// value can.
pub const MAX_DYNAMIC_COUNT: i32 = 1_000_000;

/// Rejects a count read from package bytes that is negative, or that cannot be
/// satisfied by `available` bytes at `min_entry_bytes` each.
///
/// This arithmetic is the one thing every count check shares. It had three copies
/// with three different strengths, which is how the metadata maps ended up
/// without the payload cap the property decoders enforce.
pub fn ensure_count_fits(
    count: i32,
    available: u64,
    min_entry_bytes: u64,
    label: &str,
) -> Result<()> {
    if count < 0 {
        bail!("{label} count out of range: {count}");
    }
    if (count as u64).saturating_mul(min_entry_bytes) > available {
        bail!("{label} count out of range: {count}");
    }
    Ok(())
}

/// [`ensure_count_fits`] plus the [`MAX_DYNAMIC_COUNT`] cap, for any count read
/// from inside an export payload.
pub fn validate_dynamic_count(
    count: i32,
    available: u64,
    min_entry_bytes: u64,
    label: &str,
) -> Result<()> {
    if count > MAX_DYNAMIC_COUNT {
        bail!("{label} count out of range: {count}");
    }
    ensure_count_fits(count, available, min_entry_bytes, label)
}

/// Validates a header-declared table and seeks to it, or reports why it cannot be
/// read.
///
/// Every summary table repeats the same checks in the same order, and the two that
/// grew their own copies (`CompressedChunks`, `AdditionalPackagesToCook`) are
/// exactly the two that ended up with weaker guards. `Ok(false)` means the table
/// is legitimately empty and the reader was not moved.
pub fn seek_to_table(
    reader: &mut Reader,
    label: &str,
    offset: i32,
    count: i32,
    min_entry_bytes: u64,
) -> Result<bool> {
    if count < 0 {
        bail!("{label} count out of range: {count}");
    }
    if count == 0 {
        return Ok(false);
    }
    if offset <= 0 {
        bail!("{label} offset must be positive when the count is {count}");
    }
    // Name the table in the seek error too: "seek out of range" alone does not
    // say which header table pointed off the end of the file.
    if let Err(error) = reader.seek(offset as u64) {
        bail!("{label} seek failed: {error:#}");
    }
    // Checked after the seek: `remaining()` is relative to the table's start.
    ensure_count_fits(count, reader.remaining(), min_entry_bytes, label)?;
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid(pub [u32; 4]);

impl Guid {
    pub fn is_zero(&self) -> bool {
        self.0 == [0, 0, 0, 0]
    }

    pub fn to_hex(self) -> String {
        format!(
            "{:08X}{:08X}{:08X}{:08X}",
            self.0[0], self.0[1], self.0[2], self.0[3]
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawName {
    pub index: i32,
    pub number: i32,
}

impl RawName {
    pub fn is_valid_for(self, count: usize) -> bool {
        self.number >= 0 && usize::try_from(self.index).is_ok_and(|index| index < count)
    }
}

pub struct Reader<'a> {
    cur: Cursor<&'a [u8]>,
    len: u64,
    limit: u64,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader {
            len: data.len() as u64,
            limit: data.len() as u64,
            cur: Cursor::new(data),
        }
    }

    #[inline]
    pub fn pos(&self) -> u64 {
        self.cur.position()
    }

    #[inline]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Exclusive end offset that every read must stay below. It equals [`len`]
    /// until [`with_limit`] narrows it to an export or property value window.
    ///
    /// [`len`]: Reader::len
    /// [`with_limit`]: Reader::with_limit
    #[inline]
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Bytes left before the read limit (the end of the file when no window is
    /// active).
    #[inline]
    pub fn remaining(&self) -> u64 {
        self.limit().saturating_sub(self.pos())
    }

    /// Runs `f` with reads confined to `[.., end)`.
    ///
    /// A decoder working inside a window then cannot read past it by
    /// construction, instead of relying on every call site to check. The limit
    /// can only narrow: a nested call with a larger `end` keeps the outer
    /// window. The previous limit is restored whatever `f` returns, so a failed
    /// decode does not leak its window into the caller. `seek` and `skip` stay
    /// bounded by the file only, because decoders rewind to a value start and the
    /// tag loop repositions after a value.
    pub fn with_limit<T>(&mut self, end: u64, f: impl FnOnce(&mut Self) -> T) -> T {
        let previous = self.limit;
        self.limit = previous.min(end);
        let result = f(self);
        self.limit = previous;
        result
    }

    pub fn seek(&mut self, pos: u64) -> Result<()> {
        if pos > self.len {
            bail!(
                "seek out of range: target {} exceeds length {}",
                pos,
                self.len
            );
        }
        self.cur.seek(SeekFrom::Start(pos))?;
        Ok(())
    }

    pub fn skip(&mut self, n: u64) -> Result<()> {
        let target = self.pos().saturating_add(n);
        self.seek(target)
    }

    /// The single gate every read passes through, checked before anything is
    /// consumed so a refused read leaves the position untouched.
    fn ensure_readable(&self, n: u64) -> Result<()> {
        let pos = self.pos();
        if pos.saturating_add(n) > self.limit {
            bail!(
                "read of {n} byte(s) at offset {pos} crosses the read limit {}",
                self.limit
            );
        }
        Ok(())
    }

    pub fn read_u8(&mut self) -> Result<u8> {
        self.ensure_readable(1)?;
        Ok(self.cur.read_u8()?)
    }

    pub fn read_i8(&mut self) -> Result<i8> {
        self.ensure_readable(1)?;
        Ok(self.cur.read_i8()?)
    }

    pub fn read_u16(&mut self) -> Result<u16> {
        self.ensure_readable(2)?;
        Ok(self.cur.read_u16::<LittleEndian>()?)
    }

    pub fn read_i16(&mut self) -> Result<i16> {
        self.ensure_readable(2)?;
        Ok(self.cur.read_i16::<LittleEndian>()?)
    }

    pub fn read_u32(&mut self) -> Result<u32> {
        self.ensure_readable(4)?;
        Ok(self.cur.read_u32::<LittleEndian>()?)
    }

    pub fn read_i32(&mut self) -> Result<i32> {
        self.ensure_readable(4)?;
        Ok(self.cur.read_i32::<LittleEndian>()?)
    }

    pub fn read_u64(&mut self) -> Result<u64> {
        self.ensure_readable(8)?;
        Ok(self.cur.read_u64::<LittleEndian>()?)
    }

    pub fn read_i64(&mut self) -> Result<i64> {
        self.ensure_readable(8)?;
        Ok(self.cur.read_i64::<LittleEndian>()?)
    }

    pub fn read_f32(&mut self) -> Result<f32> {
        self.ensure_readable(4)?;
        Ok(self.cur.read_f32::<LittleEndian>()?)
    }

    pub fn read_f64(&mut self) -> Result<f64> {
        self.ensure_readable(8)?;
        Ok(self.cur.read_f64::<LittleEndian>()?)
    }

    pub fn read_bool32(&mut self) -> Result<bool> {
        Ok(self.read_i32()? != 0)
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        self.ensure_readable(n as u64)?;
        let mut buf = vec![0u8; n];
        self.cur.read_exact(&mut buf)?;
        Ok(buf)
    }

    pub fn read_guid(&mut self) -> Result<Guid> {
        self.ensure_readable(16)?;
        Ok(Guid([
            self.read_u32()?,
            self.read_u32()?,
            self.read_u32()?,
            self.read_u32()?,
        ]))
    }

    pub fn read_io_hash(&mut self) -> Result<[u8; 20]> {
        let bytes = self.read_bytes(20)?;
        let mut b = [0u8; 20];
        b.copy_from_slice(&bytes);
        Ok(b)
    }

    pub fn read_raw_name(&mut self) -> Result<RawName> {
        self.ensure_readable(RAW_NAME_BYTES)?;
        Ok(RawName {
            index: self.read_i32()?,
            number: self.read_i32()?,
        })
    }

    /// Fails unless `bytes` more bytes fit inside `end`.
    ///
    /// Decoders working inside a bounded window (an export payload, a declared
    /// tagged-property range, a property value) must check every read against
    /// that window rather than against the end of the file, or a variable-length
    /// field near the boundary silently reads unrelated bytes.
    pub fn ensure_within(&self, end: u64, bytes: u64, what: &str) -> Result<()> {
        let pos = self.pos();
        if pos.saturating_add(bytes) > end {
            bail!("{what} at byte {pos} needs {bytes} byte(s) but the window ends at {end}");
        }
        Ok(())
    }

    pub fn read_u8_within(&mut self, end: u64, what: &str) -> Result<u8> {
        self.ensure_within(end, 1, what)?;
        self.read_u8()
    }

    pub fn read_i8_within(&mut self, end: u64, what: &str) -> Result<i8> {
        self.ensure_within(end, 1, what)?;
        self.read_i8()
    }

    pub fn read_u16_within(&mut self, end: u64, what: &str) -> Result<u16> {
        self.ensure_within(end, 2, what)?;
        self.read_u16()
    }

    pub fn read_i16_within(&mut self, end: u64, what: &str) -> Result<i16> {
        self.ensure_within(end, 2, what)?;
        self.read_i16()
    }

    pub fn read_u32_within(&mut self, end: u64, what: &str) -> Result<u32> {
        self.ensure_within(end, 4, what)?;
        self.read_u32()
    }

    pub fn read_i32_within(&mut self, end: u64, what: &str) -> Result<i32> {
        self.ensure_within(end, 4, what)?;
        self.read_i32()
    }

    pub fn read_u64_within(&mut self, end: u64, what: &str) -> Result<u64> {
        self.ensure_within(end, 8, what)?;
        self.read_u64()
    }

    pub fn read_i64_within(&mut self, end: u64, what: &str) -> Result<i64> {
        self.ensure_within(end, 8, what)?;
        self.read_i64()
    }

    pub fn read_f32_within(&mut self, end: u64, what: &str) -> Result<f32> {
        self.ensure_within(end, 4, what)?;
        self.read_f32()
    }

    pub fn read_f64_within(&mut self, end: u64, what: &str) -> Result<f64> {
        self.ensure_within(end, 8, what)?;
        self.read_f64()
    }

    pub fn read_bool32_within(&mut self, end: u64, what: &str) -> Result<bool> {
        Ok(self.read_i32_within(end, what)? != 0)
    }

    pub fn read_guid_within(&mut self, end: u64, what: &str) -> Result<Guid> {
        self.ensure_within(end, 16, what)?;
        self.read_guid()
    }

    pub fn read_raw_name_within(&mut self, end: u64, what: &str) -> Result<RawName> {
        self.ensure_within(end, RAW_NAME_BYTES, what)?;
        self.read_raw_name()
    }

    /// An `FString` whose length prefix *and* payload must both fit inside `end`.
    /// A negative length counts UTF-16 code units, so the payload is twice as long.
    pub fn read_fstring_within(&mut self, end: u64, what: &str) -> Result<String> {
        self.ensure_within(end, 4, what)?;
        let len = self.read_i32()?;
        let payload = if len >= 0 {
            len as u64
        } else {
            (len.unsigned_abs() as u64).saturating_mul(2)
        };
        self.ensure_within(end, payload, what)?;
        let value = self.read_fstring_of_length(len)?;
        Ok(value)
    }

    pub fn read_fstring(&mut self) -> Result<String> {
        let len = self.read_i32()?;
        self.read_fstring_of_length(len)
    }

    /// An `FUtf8String`/`FAnsiString` (`TString<UTF8CHAR>`/`TString<ANSICHAR>`,
    /// UE5.5+): the same length prefix as `FString`, but the count is always in
    /// bytes and UE treats a negative one as a corrupt archive
    /// (`String.cpp.inl`, `operator<<` for non-TCHAR element types).
    pub fn read_narrow_string_within(&mut self, end: u64, what: &str) -> Result<String> {
        self.ensure_within(end, 4, what)?;
        let len = self.read_i32()?;
        if len < 0 {
            bail!("{what}: narrow string length {len} is negative");
        }
        self.ensure_within(end, len as u64, what)?;
        self.read_fstring_of_length(len)
    }

    fn read_fstring_of_length(&mut self, len: i32) -> Result<String> {
        if len == 0 {
            return Ok(String::new());
        }
        if len > 0 {
            let n = len as usize;
            if n as u64 > self.remaining() {
                bail!("FString (ANSI) length out of range: {}", len);
            }
            let mut buf = self.read_bytes(n)?;
            if buf.last() == Some(&0) {
                buf.pop();
            }
            Ok(String::from_utf8_lossy(&buf).into_owned())
        } else {
            let n = len.unsigned_abs() as usize;
            if (n as u64).saturating_mul(2) > self.remaining() {
                bail!("FString (UTF-16) length out of range: {}", len);
            }
            let mut units = Vec::with_capacity(n);
            for _ in 0..n {
                units.push(self.read_u16()?);
            }
            if units.last() == Some(&0) {
                units.pop();
            }
            Ok(String::from_utf16_lossy(&units))
        }
    }
}
