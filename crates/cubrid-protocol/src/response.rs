//! Response parsers for CAS function codes.
//!
//! Each parser takes a raw response payload (starting with `CAS_INFO`) and
//! returns a typed result struct or a [`ProtocolError`].

use crate::codec::PacketReader;
use crate::constants::*;
use crate::error::ProtocolError;
use crate::types::*;
use crate::value::{Collection, CollectionKind, Lob, LobKind, Oid, Value};

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Smallest possible encoding of one column description.
const MIN_COLUMN_BYTES: usize = 31;
/// Encoded size of one result info.
const RESULT_INFO_BYTES: usize = 21;
/// Row index and OID, present in every row before its columns.
const ROW_HEADER_BYTES: usize = SIZE_INT + SIZE_OID;

/// Validate a server-supplied element count before anything is sized from it:
/// it must be non-negative and the remaining bytes must be able to hold it.
fn checked_count(
    reader: &PacketReader<'_>,
    count: i32,
    min_item_bytes: usize,
) -> Result<usize, ProtocolError> {
    checked_count_in(reader.remaining(), count, min_item_bytes)
}

fn checked_count_in(
    available: usize,
    count: i32,
    min_item_bytes: usize,
) -> Result<usize, ProtocolError> {
    usize::try_from(count)
        .ok()
        .filter(|&n| n <= available / min_item_bytes)
        .ok_or_else(|| {
            ProtocolError::InvalidPacket(format!(
                "element count {count} does not fit in {available} bytes"
            ))
        })
}

/// Read the type of a column or of a value that carries its own type.
///
/// Either one byte with the type, or `[0x80 | collection << 5 | charset] [u8 type]`. In the
/// second form a collection's type is in the first byte, and the second byte is the type of
/// its elements. The server picks the form by the protocol version that the client announced:
/// two bytes from 7 on, which these clients announce, and one byte before.
fn parse_type(reader: &mut PacketReader<'_>) -> Result<DataType, ProtocolError> {
    let first = reader.parse_byte()?;
    let code = if first & 0x80 == 0 {
        first
    } else {
        reader.parse_byte()?
    };
    match first & 0xE0 {
        0xA0 => Ok(DataType::Set),
        0xC0 => Ok(DataType::Multiset),
        0xE0 => Ok(DataType::Sequence),
        _ => DataType::from_u8(code).ok_or(ProtocolError::UnsupportedType(code)),
    }
}

/// Parse column metadata entries from the reader.
///
/// Wire format per column:
/// ```text
/// [type]                     — see `parse_type`
/// [i16 scale]
/// [i32 precision]
/// [i32 name_len] [name_bytes]
/// [i32 real_name_len] [real_name_bytes]
/// [i32 table_name_len] [table_name_bytes]
/// [u8 is_not_null]          — 1 for NOT NULL and primary key columns
/// [i32 default_len] [default_bytes]
/// [u8 is_auto_increment]
/// [u8 is_unique_key]
/// [u8 is_primary_key]
/// [u8 is_reverse_index]      — skipped
/// [u8 is_reverse_unique]     — skipped
/// [u8 is_foreign_key]
/// [u8 is_shared]             — skipped
/// ```
pub fn parse_column_metadata(
    reader: &mut PacketReader<'_>,
    count: i32,
) -> Result<Vec<ColumnMetaData>, ProtocolError> {
    let count = checked_count(reader, count, MIN_COLUMN_BYTES)?;
    let mut cols = Vec::with_capacity(count);
    for _ in 0..count {
        let data_type = parse_type(reader)?;

        let scale = reader.parse_short()?;
        let precision = reader.parse_int()?;

        let name_len = reader.parse_int()? as usize;
        let name = reader.parse_null_term_string(name_len)?;
        let real_name_len = reader.parse_int()? as usize;
        let real_name = reader.parse_null_term_string(real_name_len)?;
        let table_name_len = reader.parse_int()? as usize;
        let table_name = reader.parse_null_term_string(table_name_len)?;

        let is_nullable = reader.parse_byte()? == 0;
        let default_len = reader.parse_int()? as usize;
        let default_value = reader.parse_null_term_string(default_len)?;
        let is_auto_increment = reader.parse_byte()? == 1;
        let is_unique_key = reader.parse_byte()? == 1;
        let is_primary_key = reader.parse_byte()? == 1;
        reader.parse_byte()?; // is_reverse_index — skip
        reader.parse_byte()?; // is_reverse_unique — skip
        let is_foreign_key = reader.parse_byte()? == 1;
        reader.parse_byte()?; // is_shared — skip

        cols.push(ColumnMetaData {
            column_type: data_type,
            scale,
            precision,
            name,
            real_name,
            table_name,
            is_nullable,
            default_value,
            is_auto_increment,
            is_unique_key,
            is_primary_key,
            is_foreign_key,
        });
    }
    Ok(cols)
}

/// Parse result-info entries from the reader.
///
/// Wire format per entry:
/// ```text
/// [u8 stmt_type]
/// [i32 result_count]
/// [8 bytes OID]
/// [i32 cache_time_sec]    — skipped
/// [i32 cache_time_usec]   — skipped
/// ```
pub fn parse_result_infos(
    reader: &mut PacketReader<'_>,
    count: i32,
) -> Result<Vec<ResultInfo>, ProtocolError> {
    let count = checked_count(reader, count, RESULT_INFO_BYTES)?;
    let mut infos = Vec::with_capacity(count);
    for _ in 0..count {
        let stmt_type_byte = reader.parse_byte()?;
        let stmt_type = StatementType::from_u8(stmt_type_byte);
        let result_count = reader.parse_int()?;
        let oid = reader.parse_raw_bytes(SIZE_OID)?;
        reader.parse_int()?; // cache_time_sec
        reader.parse_int()?; // cache_time_usec
        infos.push(ResultInfo {
            stmt_type,
            result_count,
            oid,
        });
    }
    Ok(infos)
}

fn parse_zone(
    reader: &mut PacketReader<'_>,
    size: usize,
    fixed: usize,
) -> Result<String, ProtocolError> {
    let length = size.checked_sub(fixed).ok_or_else(|| {
        ProtocolError::InvalidPacket(format!("zoned value of {size} bytes is too short"))
    })?;
    reader.parse_null_term_string(length)
}

/// `[u8 element type] [i32 count]`, then `[i32 size] [value]` for each element.
fn parse_collection(
    reader: &mut PacketReader<'_>,
    size: usize,
    kind: CollectionKind,
) -> Result<Value, ProtocolError> {
    let code = reader.parse_byte()?;
    let element_type = DataType::from_u8(code).ok_or(ProtocolError::UnsupportedType(code))?;
    // A plain `SEQUENCE` column can hold collections. They are not supported: refusing them
    // bounds the recursion.
    if element_type.is_collection() {
        return Err(ProtocolError::UnsupportedType(code));
    }
    let count = reader.parse_int()?;
    // The value's own size bounds the count too, because other values follow it.
    let available = size
        .saturating_sub(SIZE_BYTE + SIZE_INT)
        .min(reader.remaining());
    let count = checked_count_in(available, count, SIZE_INT)?;
    let mut elements = Vec::with_capacity(count);
    for _ in 0..count {
        elements.push(match usize::try_from(reader.parse_int()?) {
            Ok(size) if size > 0 => read_value(reader, element_type, size)?,
            _ => Value::Null,
        });
    }
    Ok(Value::Collection(Collection {
        kind,
        element_type,
        elements,
    }))
}

/// `[i32 type] [i64 content size] [i32 locator size] [locator]`.
fn parse_lob(reader: &mut PacketReader<'_>) -> Result<Value, ProtocolError> {
    let kind = match reader.parse_int()? {
        DB_TYPE_BLOB => LobKind::Blob,
        DB_TYPE_CLOB => LobKind::Clob,
        other => {
            return Err(ProtocolError::InvalidPacket(format!(
                "unknown LOB type {other}"
            )))
        }
    };
    let size = reader.parse_long()?;
    let locator_size = reader.parse_int()?;
    let locator_size = checked_count(reader, locator_size, 1)?;
    let locator = reader.parse_null_term_string(locator_size)?;
    Ok(Value::Lob(Lob {
        kind,
        size,
        locator,
    }))
}

/// Read a single typed column value from the reader.
///
/// `col_type` is the CUBRID data type; `size` is the byte count to read. A value that does
/// not take exactly `size` bytes is an error, so a misread type cannot shift the values
/// that follow it.
pub fn read_value(
    reader: &mut PacketReader<'_>,
    col_type: DataType,
    size: usize,
) -> Result<Value, ProtocolError> {
    let start = reader.position();
    let value = read_unchecked(reader, col_type, size)?;
    let used = reader.position() - start;
    if used != size {
        return Err(ProtocolError::InvalidPacket(format!(
            "a {} value took {used} of {size} bytes",
            col_type.type_name()
        )));
    }
    Ok(value)
}

fn read_unchecked(
    reader: &mut PacketReader<'_>,
    col_type: DataType,
    size: usize,
) -> Result<Value, ProtocolError> {
    match col_type {
        DataType::Char
        | DataType::String
        | DataType::NChar
        | DataType::VarNChar
        | DataType::Enum => {
            let s = reader.parse_null_term_string(size)?;
            Ok(Value::String(s))
        }
        DataType::Numeric => {
            // NUMERIC is transmitted as a null-terminated string
            let s = reader.parse_null_term_string(size)?;
            Ok(Value::String(s))
        }
        DataType::Short => {
            let v = reader.parse_short()?;
            Ok(Value::Short(v))
        }
        DataType::Int => {
            let v = reader.parse_int()?;
            Ok(Value::Int(v))
        }
        DataType::Bigint => {
            let v = reader.parse_long()?;
            Ok(Value::Long(v))
        }
        DataType::Float => {
            let v = reader.parse_float()?;
            Ok(Value::Float(v))
        }
        DataType::Double | DataType::Monetary => {
            let v = reader.parse_double()?;
            Ok(Value::Double(v))
        }
        DataType::Date => {
            let (year, month, day) = reader.parse_date()?;
            Ok(Value::Date { year, month, day })
        }
        DataType::Time => {
            let (hour, minute, second) = reader.parse_time()?;
            Ok(Value::Time {
                hour,
                minute,
                second,
            })
        }
        DataType::Datetime => {
            let (year, month, day, hour, minute, second, ms) = reader.parse_datetime()?;
            Ok(Value::Datetime {
                year,
                month,
                day,
                hour,
                minute,
                second,
                ms,
            })
        }
        DataType::Timestamp => {
            let (year, month, day, hour, minute, second) = reader.parse_timestamp()?;
            Ok(Value::Timestamp {
                year,
                month,
                day,
                hour,
                minute,
                second,
            })
        }
        // The zone text follows the fixed-size fields.
        DataType::TimestampTz | DataType::TimestampLtz => {
            let (year, month, day, hour, minute, second) = reader.parse_timestamp()?;
            let zone = parse_zone(reader, size, 6 * SIZE_SHORT)?;
            Ok(Value::TimestampTz {
                year,
                month,
                day,
                hour,
                minute,
                second,
                zone,
            })
        }
        DataType::DatetimeTz | DataType::DatetimeLtz => {
            let (year, month, day, hour, minute, second, ms) = reader.parse_datetime()?;
            let zone = parse_zone(reader, size, SIZE_DATETIME)?;
            Ok(Value::DatetimeTz {
                year,
                month,
                day,
                hour,
                minute,
                second,
                ms,
                zone,
            })
        }
        DataType::Bit | DataType::VarBit => {
            let bytes = reader.parse_raw_bytes(size)?;
            Ok(Value::Bytes(bytes))
        }
        DataType::Null => Ok(Value::Null),
        DataType::Blob | DataType::Clob => parse_lob(reader),
        DataType::Set => parse_collection(reader, size, CollectionKind::Set),
        DataType::Multiset => parse_collection(reader, size, CollectionKind::Multiset),
        DataType::Sequence => parse_collection(reader, size, CollectionKind::Sequence),
        DataType::Object => Ok(Value::Oid(Oid {
            page: reader.parse_int()?,
            slot: reader.parse_short()?,
            volume: reader.parse_short()?,
        })),
    }
}

/// Parse row data from the reader.
///
/// Wire format per row:
/// ```text
/// [i32 row_index]
/// [8 bytes OID]
/// for each column:
///   [i32 size]  — ≤ 0 means NULL
///   [value_bytes]
/// ```
///
/// For CALL/SP statement types or when the column type is NULL, which is the case for a
/// bound value and for many expressions with one (`SELECT id + ?`), a value that is not NULL
/// starts with its own type (see `parse_type`). JSON from `CALL` and `EVALUATE` is the
/// exception: it comes without a type. Its first character is never a type, so it is an error.
pub fn parse_row_data(
    reader: &mut PacketReader<'_>,
    tuple_count: i32,
    columns: &[ColumnMetaData],
    stmt_type: StatementType,
) -> Result<Vec<Vec<Value>>, ProtocolError> {
    let is_call_type = stmt_type.is_call();
    let min_row_bytes = ROW_HEADER_BYTES + SIZE_INT * columns.len();
    let tuple_count = checked_count(reader, tuple_count, min_row_bytes)?;
    let mut rows = Vec::with_capacity(tuple_count);

    for _ in 0..tuple_count {
        reader.parse_int()?; // row index
        reader.skip(SIZE_OID)?; // OID

        let mut row = Vec::with_capacity(columns.len());
        for col in columns {
            let size = reader.parse_int()?;
            if size <= 0 {
                row.push(Value::Null);
                continue;
            }
            let mut actual_size = size as usize;
            let mut col_type = col.column_type;

            if is_call_type || col_type == DataType::Null {
                let start = reader.position();
                col_type = parse_type(reader)?;
                let prefix = reader.position() - start;
                actual_size = actual_size.checked_sub(prefix).ok_or_else(|| {
                    ProtocolError::InvalidPacket(format!("no room for a type in {size} bytes"))
                })?;
                if actual_size == 0 {
                    row.push(Value::Null);
                    continue;
                }
            }

            row.push(read_value(reader, col_type, actual_size)?);
        }
        rows.push(row);
    }
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Top-level response parsers
// ---------------------------------------------------------------------------

/// Parse a `PrepareAndExecute` (FC=41) response.
///
/// `data` should start with `CAS_INFO` (4 bytes) followed by the response body.
pub fn parse_prepare_and_execute(
    data: &[u8],
    proto_version: i32,
) -> Result<(PrepareAndExecuteResult, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;

    let response_code = reader.parse_int()?;
    if response_code < 0 {
        let (code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError { code, message });
    }

    let query_handle = response_code;
    reader.parse_int()?; // result cache lifetime
    let stmt_type_byte = reader.parse_byte()?;
    let statement_type = StatementType::from_u8(stmt_type_byte);
    let bind_count = reader.parse_int()?;
    reader.parse_byte()?; // is_updatable
    let col_count = reader.parse_int()?;
    let columns = parse_column_metadata(&mut reader, col_count)?;

    let total_tuple_count = reader.parse_int()?;
    reader.parse_byte()?; // cache_reusable
    let result_count = reader.parse_int()?;
    let result_infos = parse_result_infos(&mut reader, result_count)?;

    if proto_version > 1 {
        reader.parse_byte()?; // includes_column_info
    }
    if proto_version > 4 {
        reader.parse_int()?; // shard_id
    }

    let mut tuple_count = 0;
    let mut rows = Vec::new();

    if statement_type.is_select() && reader.remaining() >= SIZE_INT * 2 {
        reader.parse_int()?; // fetch_code
        tuple_count = reader.parse_int()?;
        if tuple_count > 0 {
            rows = parse_row_data(&mut reader, tuple_count, &columns, statement_type)?;
        }
    }

    Ok((
        PrepareAndExecuteResult {
            query_handle,
            statement_type,
            bind_count,
            columns,
            total_tuple_count,
            result_infos,
            tuple_count,
            rows,
        },
        cas_info,
    ))
}

/// Parse a `Prepare` (FC=2) response.
pub fn parse_prepare(data: &[u8]) -> Result<(PrepareResult, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;

    let response_code = reader.parse_int()?;
    if response_code < 0 {
        let (code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError { code, message });
    }

    let query_handle = response_code;
    reader.parse_int()?; // result cache lifetime
    let stmt_type_byte = reader.parse_byte()?;
    let statement_type = StatementType::from_u8(stmt_type_byte);
    let bind_count = reader.parse_int()?;
    reader.parse_byte()?; // is_updatable
    let col_count = reader.parse_int()?;
    let columns = parse_column_metadata(&mut reader, col_count)?;

    Ok((
        PrepareResult {
            query_handle,
            statement_type,
            bind_count,
            columns,
        },
        cas_info,
    ))
}

/// Parse an `Execute` (FC=3) response.
pub fn parse_execute(
    data: &[u8],
    columns: &[ColumnMetaData],
    stmt_type: StatementType,
    proto_version: i32,
) -> Result<(ExecuteResult, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;

    let response_code = reader.parse_int()?;
    if response_code < 0 {
        let (code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError { code, message });
    }

    let total_tuple_count = response_code;
    reader.parse_byte()?; // cache_reusable
    let result_count = reader.parse_int()?;
    let result_infos = parse_result_infos(&mut reader, result_count)?;

    if proto_version > 1 {
        reader.parse_byte()?; // includes_column_info
    }
    if proto_version > 4 {
        reader.parse_int()?; // shard_id
    }

    let mut tuple_count = 0;
    let mut rows = Vec::new();

    if stmt_type.is_select() && reader.remaining() >= SIZE_INT * 2 {
        reader.parse_int()?; // fetch_code
        tuple_count = reader.parse_int()?;
        if tuple_count > 0 && !columns.is_empty() {
            rows = parse_row_data(&mut reader, tuple_count, columns, stmt_type)?;
        }
    }

    Ok((
        ExecuteResult {
            total_tuple_count,
            result_infos,
            tuple_count,
            rows,
        },
        cas_info,
    ))
}

/// Parse a `Fetch` (FC=8) response.
pub fn parse_fetch(
    data: &[u8],
    columns: &[ColumnMetaData],
    stmt_type: StatementType,
) -> Result<(FetchResult, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;

    let response_code = reader.parse_int()?;
    if response_code < 0 {
        let (code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError { code, message });
    }

    let tuple_count = reader.parse_int()?;
    if tuple_count < 0 {
        // A caller advances its cursor by this value.
        return Err(ProtocolError::InvalidPacket(format!(
            "negative tuple count {tuple_count} in FETCH reply"
        )));
    }
    let mut rows = Vec::new();
    if tuple_count > 0 && !columns.is_empty() {
        rows = parse_row_data(&mut reader, tuple_count, columns, stmt_type)?;
    }

    Ok((FetchResult { tuple_count, rows }, cas_info))
}

/// Parse a `GetDbParameter` (FC=4) response for an integer parameter.
pub fn parse_get_db_parameter(data: &[u8]) -> Result<(i32, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;
    let code = reader.parse_int()?;
    if code < 0 {
        let (code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError { code, message });
    }
    Ok((reader.parse_int()?, cas_info))
}

/// The one-row result of `GET TRANSACTION ISOLATION LEVEL`, named as `csql`
/// prints it. CAS sends no value for that statement, only the parameter.
pub fn isolation_level_result(
    level: i32,
) -> Result<(Vec<ColumnMetaData>, Vec<Vec<Value>>), ProtocolError> {
    let name = match level {
        4 => "READ COMMITTED",
        5 => "REPEATABLE READ",
        6 => "SERIALIZABLE",
        other => {
            return Err(ProtocolError::InvalidPacket(format!(
                "unknown isolation level {other}"
            )))
        }
    };
    let column = ColumnMetaData {
        column_type: DataType::String,
        scale: 0,
        precision: 0,
        name: "Result".to_string(),
        real_name: "Result".to_string(),
        table_name: String::new(),
        is_nullable: false,
        default_value: String::new(),
        is_auto_increment: false,
        is_unique_key: false,
        is_primary_key: false,
        is_foreign_key: false,
    };
    Ok((vec![column], vec![vec![Value::String(name.to_string())]]))
}

/// Parse a `GetLastInsertId` (FC=40) response.
pub fn parse_get_last_insert_id(
    data: &[u8],
) -> Result<(String, [u8; SIZE_CAS_INFO]), ProtocolError> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;

    let code = reader.parse_int()?;
    if code < 0 {
        let (err_code, message) = reader.read_error(reader.remaining())?;
        return Err(ProtocolError::ServerError {
            code: err_code,
            message,
        });
    }

    let id = if code > 0 {
        reader.parse_null_term_string(code as usize)?
    } else {
        String::new()
    };

    Ok((id, cas_info))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: build a minimal column metadata blob for one column.
    fn build_column_meta(col_type: u8, name: &str) -> Vec<u8> {
        let mut buf = Vec::new();
        // legacy type (no 0x80 flag)
        buf.push(col_type);
        // scale: i16
        buf.extend_from_slice(&0i16.to_be_bytes());
        // precision: i32
        buf.extend_from_slice(&10i32.to_be_bytes());
        // name
        let name_bytes = name.as_bytes();
        buf.extend_from_slice(&((name_bytes.len() + 1) as i32).to_be_bytes());
        buf.extend_from_slice(name_bytes);
        buf.push(0x00);
        // real_name (same as name)
        buf.extend_from_slice(&((name_bytes.len() + 1) as i32).to_be_bytes());
        buf.extend_from_slice(name_bytes);
        buf.push(0x00);
        // table_name
        let tbl = b"test_table";
        buf.extend_from_slice(&((tbl.len() + 1) as i32).to_be_bytes());
        buf.extend_from_slice(tbl);
        buf.push(0x00);
        // is_not_null
        buf.push(0);
        // default_value (empty)
        buf.extend_from_slice(&1i32.to_be_bytes());
        buf.push(0x00);
        // is_auto_increment
        buf.push(0);
        // is_unique_key
        buf.push(0);
        // is_primary_key
        buf.push(1);
        // is_reverse_index
        buf.push(0);
        // is_reverse_unique
        buf.push(0);
        // is_foreign_key
        buf.push(0);
        // is_shared
        buf.push(0);
        buf
    }

    /// Helper: build a result info blob for one result.
    fn build_result_info(stmt_type: u8, result_count: i32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.push(stmt_type);
        buf.extend_from_slice(&result_count.to_be_bytes());
        buf.extend_from_slice(&[0u8; SIZE_OID]); // OID
        buf.extend_from_slice(&0i32.to_be_bytes()); // cache_time_sec
        buf.extend_from_slice(&0i32.to_be_bytes()); // cache_time_usec
        buf
    }

    #[test]
    fn test_parse_column_metadata_single() {
        let meta_bytes = build_column_meta(DataType::Int as u8, "id");
        let mut reader = PacketReader::new(&meta_bytes);
        let cols = parse_column_metadata(&mut reader, 1).unwrap();
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].column_type, DataType::Int);
        assert_eq!(cols[0].name, "id");
        assert_eq!(cols[0].real_name, "id");
        assert_eq!(cols[0].table_name, "test_table");
        assert!(cols[0].is_nullable);
        assert!(cols[0].is_primary_key);
        assert!(!cols[0].is_auto_increment);
    }

    #[test]
    fn test_parse_column_metadata_legacy_type() {
        let mut meta_bytes = Vec::new();
        // legacy type with 0x80 flag — actual type follows
        meta_bytes.push(0x80 | 0x01); // flag set, junk bits
        meta_bytes.push(DataType::String as u8); // actual type
                                                 // scale
        meta_bytes.extend_from_slice(&0i16.to_be_bytes());
        // precision
        meta_bytes.extend_from_slice(&255i32.to_be_bytes());
        // name
        let name = b"col1";
        meta_bytes.extend_from_slice(&((name.len() + 1) as i32).to_be_bytes());
        meta_bytes.extend_from_slice(name);
        meta_bytes.push(0x00);
        // real_name
        meta_bytes.extend_from_slice(&((name.len() + 1) as i32).to_be_bytes());
        meta_bytes.extend_from_slice(name);
        meta_bytes.push(0x00);
        // table_name
        let tbl = b"t";
        meta_bytes.extend_from_slice(&((tbl.len() + 1) as i32).to_be_bytes());
        meta_bytes.extend_from_slice(tbl);
        meta_bytes.push(0x00);
        // flags
        meta_bytes.push(0); // nullable
        meta_bytes.extend_from_slice(&1i32.to_be_bytes()); // default len
        meta_bytes.push(0x00); // default value
        meta_bytes.push(0); // auto_increment
        meta_bytes.push(0); // unique
        meta_bytes.push(0); // primary
        meta_bytes.push(0); // reverse_index
        meta_bytes.push(0); // reverse_unique
        meta_bytes.push(0); // foreign
        meta_bytes.push(0); // shared

        let mut reader = PacketReader::new(&meta_bytes);
        let cols = parse_column_metadata(&mut reader, 1).unwrap();
        assert_eq!(cols[0].column_type, DataType::String);
        assert_eq!(cols[0].precision, 255);
    }

    #[test]
    fn test_parse_result_infos_single() {
        let info_bytes = build_result_info(StatementType::Insert as u8, 5);
        let mut reader = PacketReader::new(&info_bytes);
        let infos = parse_result_infos(&mut reader, 1).unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].stmt_type, StatementType::Insert);
        assert_eq!(infos[0].result_count, 5);
        assert_eq!(infos[0].oid.len(), SIZE_OID);
    }

    #[test]
    fn test_read_value_int() {
        let data = 42i32.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Int, 4).unwrap();
        assert_eq!(v, Value::Int(42));
    }

    #[test]
    fn test_read_value_string() {
        let mut data = Vec::new();
        data.extend_from_slice(b"hello");
        data.push(0x00);
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::String, 6).unwrap();
        assert_eq!(v, Value::String("hello".to_string()));
    }

    #[test]
    fn test_read_value_double() {
        let data = std::f64::consts::PI.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Double, 8).unwrap();
        assert_eq!(v, Value::Double(std::f64::consts::PI));
    }

    #[test]
    fn test_read_value_date() {
        let mut data = Vec::new();
        data.extend_from_slice(&2024i16.to_be_bytes());
        data.extend_from_slice(&3i16.to_be_bytes());
        data.extend_from_slice(&15i16.to_be_bytes());
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Date, 6).unwrap();
        assert_eq!(
            v,
            Value::Date {
                year: 2024,
                month: 3,
                day: 15
            }
        );
    }

    #[test]
    fn test_read_value_time() {
        let mut data = Vec::new();
        data.extend_from_slice(&10i16.to_be_bytes());
        data.extend_from_slice(&30i16.to_be_bytes());
        data.extend_from_slice(&45i16.to_be_bytes());
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Time, 6).unwrap();
        assert_eq!(
            v,
            Value::Time {
                hour: 10,
                minute: 30,
                second: 45
            }
        );
    }

    #[test]
    fn test_read_value_timestamp() {
        let mut data = Vec::new();
        for v in [2024i16, 3, 15, 10, 30, 45] {
            data.extend_from_slice(&v.to_be_bytes());
        }
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Timestamp, 12).unwrap();
        assert_eq!(
            v,
            Value::Timestamp {
                year: 2024,
                month: 3,
                day: 15,
                hour: 10,
                minute: 30,
                second: 45
            }
        );
    }

    #[test]
    fn test_read_value_datetime() {
        let mut data = Vec::new();
        for v in [2024i16, 3, 15, 10, 30, 45, 123] {
            data.extend_from_slice(&v.to_be_bytes());
        }
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Datetime, 14).unwrap();
        assert_eq!(
            v,
            Value::Datetime {
                year: 2024,
                month: 3,
                day: 15,
                hour: 10,
                minute: 30,
                second: 45,
                ms: 123
            }
        );
    }

    #[test]
    fn test_read_value_bytes() {
        let data = [0xDE, 0xAD, 0xBE, 0xEF];
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Bit, 4).unwrap();
        assert_eq!(v, Value::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]));
    }

    #[test]
    fn test_read_value_null() {
        let data: [u8; 0] = [];
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Null, 0).unwrap();
        assert_eq!(v, Value::Null);
    }

    #[test]
    fn test_read_value_short() {
        let data = 42i16.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Short, 2).unwrap();
        assert_eq!(v, Value::Short(42));
    }

    #[test]
    fn test_read_value_bigint() {
        let data = 1234567890i64.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Bigint, 8).unwrap();
        assert_eq!(v, Value::Long(1234567890));
    }

    #[test]
    fn test_read_value_float() {
        let data = 2.5f32.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Float, 4).unwrap();
        assert_eq!(v, Value::Float(2.5));
    }

    #[test]
    fn test_read_value_monetary() {
        let data = 99.99f64.to_be_bytes();
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Monetary, 8).unwrap();
        assert_eq!(v, Value::Double(99.99));
    }

    #[test]
    fn test_read_value_numeric() {
        let mut data = Vec::new();
        data.extend_from_slice(b"123.45");
        data.push(0x00);
        let mut reader = PacketReader::new(&data);
        let v = read_value(&mut reader, DataType::Numeric, 7).unwrap();
        assert_eq!(v, Value::String("123.45".to_string()));
    }

    #[test]
    fn test_parse_row_data_single_row() {
        let col = ColumnMetaData {
            column_type: DataType::Int,
            scale: 0,
            precision: 10,
            name: "id".to_string(),
            real_name: "id".to_string(),
            table_name: "t".to_string(),
            is_nullable: false,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // row_index
        data.extend_from_slice(&1i32.to_be_bytes());
        // OID (8 bytes)
        data.extend_from_slice(&[0u8; SIZE_OID]);
        // column 1: size=4, value=42
        data.extend_from_slice(&4i32.to_be_bytes());
        data.extend_from_slice(&42i32.to_be_bytes());

        let mut reader = PacketReader::new(&data);
        let rows = parse_row_data(&mut reader, 1, &[col], StatementType::Select).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), 1);
        assert_eq!(rows[0][0], Value::Int(42));
    }

    #[test]
    fn test_parse_row_data_null_column() {
        let col = ColumnMetaData {
            column_type: DataType::String,
            scale: 0,
            precision: 255,
            name: "name".to_string(),
            real_name: "name".to_string(),
            table_name: "t".to_string(),
            is_nullable: true,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // row_index
        data.extend_from_slice(&1i32.to_be_bytes());
        // OID
        data.extend_from_slice(&[0u8; SIZE_OID]);
        // column 1: size=0 (NULL)
        data.extend_from_slice(&0i32.to_be_bytes());

        let mut reader = PacketReader::new(&data);
        let rows = parse_row_data(&mut reader, 1, &[col], StatementType::Select).unwrap();
        assert_eq!(rows[0][0], Value::Null);
    }

    #[test]
    fn test_parse_row_data_multiple_columns() {
        let cols = vec![
            ColumnMetaData {
                column_type: DataType::Int,
                scale: 0,
                precision: 10,
                name: "id".to_string(),
                real_name: "id".to_string(),
                table_name: "t".to_string(),
                is_nullable: false,
                default_value: String::new(),
                is_auto_increment: false,
                is_unique_key: false,
                is_primary_key: false,
                is_foreign_key: false,
            },
            ColumnMetaData {
                column_type: DataType::String,
                scale: 0,
                precision: 255,
                name: "name".to_string(),
                real_name: "name".to_string(),
                table_name: "t".to_string(),
                is_nullable: true,
                default_value: String::new(),
                is_auto_increment: false,
                is_unique_key: false,
                is_primary_key: false,
                is_foreign_key: false,
            },
        ];

        let mut data = Vec::new();
        // row_index
        data.extend_from_slice(&1i32.to_be_bytes());
        // OID
        data.extend_from_slice(&[0u8; SIZE_OID]);
        // column 1: Int(42)
        data.extend_from_slice(&4i32.to_be_bytes());
        data.extend_from_slice(&42i32.to_be_bytes());
        // column 2: String("hello")
        data.extend_from_slice(&6i32.to_be_bytes());
        data.extend_from_slice(b"hello\0");

        let mut reader = PacketReader::new(&data);
        let rows = parse_row_data(&mut reader, 1, &cols, StatementType::Select).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Int(42));
        assert_eq!(rows[0][1], Value::String("hello".to_string()));
    }

    #[test]
    fn test_parse_prepare_success() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code = query handle (positive = success)
        data.extend_from_slice(&10i32.to_be_bytes());
        // result cache lifetime
        data.extend_from_slice(&0i32.to_be_bytes());
        // statement type (SELECT = 21)
        data.push(StatementType::Select as u8);
        // bind count
        data.extend_from_slice(&2i32.to_be_bytes());
        // is_updatable
        data.push(0);
        // column count = 0
        data.extend_from_slice(&0i32.to_be_bytes());

        let (result, cas_info) = parse_prepare(&data).unwrap();
        assert_eq!(cas_info, [0x01, 0x02, 0x03, 0x04]);
        assert_eq!(result.query_handle, 10);
        assert_eq!(result.statement_type, StatementType::Select);
        assert_eq!(result.bind_count, 2);
        assert!(result.columns.is_empty());
    }

    #[test]
    fn test_parse_prepare_error() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // negative response code = error
        data.extend_from_slice(&(-1i32).to_be_bytes());
        // error code
        data.extend_from_slice(&(-200i32).to_be_bytes());
        // error message
        data.extend_from_slice(b"syntax error\0");

        let err = parse_prepare(&data).unwrap_err();
        match err {
            ProtocolError::ServerError { code, message } => {
                assert_eq!(code, -200);
                assert_eq!(message, "syntax error");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_execute_insert() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
        // response code = total_tuple_count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // cache_reusable
        data.push(0);
        // result count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // result info: INSERT, count=1
        data.extend_from_slice(&build_result_info(StatementType::Insert as u8, 1));
        // includes_column_info (proto_version > 1)
        data.push(0);
        // shard_id (proto_version > 4)
        data.extend_from_slice(&0i32.to_be_bytes());

        let (result, cas_info) = parse_execute(&data, &[], StatementType::Insert, 7).unwrap();
        assert_eq!(cas_info, [0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(result.total_tuple_count, 1);
        assert_eq!(result.result_infos.len(), 1);
        assert_eq!(result.result_infos[0].stmt_type, StatementType::Insert);
        assert!(result.rows.is_empty());
    }

    #[test]
    fn test_parse_fetch_success() {
        let col = ColumnMetaData {
            column_type: DataType::Int,
            scale: 0,
            precision: 10,
            name: "id".to_string(),
            real_name: "id".to_string(),
            table_name: "t".to_string(),
            is_nullable: false,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code (positive)
        data.extend_from_slice(&0i32.to_be_bytes());
        // tuple_count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // row data
        data.extend_from_slice(&1i32.to_be_bytes()); // row_index
        data.extend_from_slice(&[0u8; SIZE_OID]); // OID
        data.extend_from_slice(&4i32.to_be_bytes()); // col size
        data.extend_from_slice(&99i32.to_be_bytes()); // value

        let (result, _) = parse_fetch(&data, &[col], StatementType::Select).unwrap();
        assert_eq!(result.tuple_count, 1);
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0][0], Value::Int(99));
    }

    #[test]
    fn test_parse_fetch_empty() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code
        data.extend_from_slice(&0i32.to_be_bytes());
        // tuple_count = 0
        data.extend_from_slice(&0i32.to_be_bytes());

        let (result, _) = parse_fetch(&data, &[], StatementType::Select).unwrap();
        assert_eq!(result.tuple_count, 0);
        assert!(result.rows.is_empty());
    }

    #[test]
    fn test_parse_fetch_error() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // negative response
        data.extend_from_slice(&(-1i32).to_be_bytes());
        // error details
        data.extend_from_slice(&(-500i32).to_be_bytes());
        data.extend_from_slice(b"fetch error\0");

        let err = parse_fetch(&data, &[], StatementType::Select).unwrap_err();
        match err {
            ProtocolError::ServerError { code, message } => {
                assert_eq!(code, -500);
                assert_eq!(message, "fetch error");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_get_last_insert_id_with_value() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // code > 0 = length of ID string
        let id_str = b"42\0";
        data.extend_from_slice(&(id_str.len() as i32).to_be_bytes());
        data.extend_from_slice(id_str);

        let (id, cas_info) = parse_get_last_insert_id(&data).unwrap();
        assert_eq!(id, "42");
        assert_eq!(cas_info, [0x01, 0x02, 0x03, 0x04]);
    }

    #[test]
    fn test_parse_get_last_insert_id_zero() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // code = 0 = no last insert ID
        data.extend_from_slice(&0i32.to_be_bytes());

        let (id, _) = parse_get_last_insert_id(&data).unwrap();
        assert_eq!(id, "");
    }

    #[test]
    fn test_parse_get_last_insert_id_error() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // negative code
        data.extend_from_slice(&(-1i32).to_be_bytes());
        // error
        data.extend_from_slice(&(-300i32).to_be_bytes());
        data.extend_from_slice(b"no insert\0");

        let err = parse_get_last_insert_id(&data).unwrap_err();
        match err {
            ProtocolError::ServerError { code, message } => {
                assert_eq!(code, -300);
                assert_eq!(message, "no insert");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_prepare_and_execute_insert_no_rows() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code = query handle
        data.extend_from_slice(&5i32.to_be_bytes());
        // result cache lifetime
        data.extend_from_slice(&0i32.to_be_bytes());
        // statement type (INSERT = 20)
        data.push(StatementType::Insert as u8);
        // bind count
        data.extend_from_slice(&0i32.to_be_bytes());
        // is_updatable
        data.push(0);
        // column count = 0
        data.extend_from_slice(&0i32.to_be_bytes());
        // total_tuple_count
        data.extend_from_slice(&1i32.to_be_bytes());
        // cache_reusable
        data.push(0);
        // result count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // result info
        data.extend_from_slice(&build_result_info(StatementType::Insert as u8, 1));
        // proto_version > 1: includes_column_info
        data.push(0);

        let (result, cas_info) = parse_prepare_and_execute(&data, 3).unwrap();
        assert_eq!(cas_info, [0x01, 0x02, 0x03, 0x04]);
        assert_eq!(result.query_handle, 5);
        assert_eq!(result.statement_type, StatementType::Insert);
        assert_eq!(result.total_tuple_count, 1);
        assert_eq!(result.result_infos.len(), 1);
        assert!(result.rows.is_empty());
    }

    #[test]
    fn test_parse_prepare_and_execute_error() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // negative response
        data.extend_from_slice(&(-1i32).to_be_bytes());
        // error code + message
        data.extend_from_slice(&(-100i32).to_be_bytes());
        data.extend_from_slice(b"bad sql\0");

        let err = parse_prepare_and_execute(&data, 7).unwrap_err();
        match err {
            ProtocolError::ServerError { code, message } => {
                assert_eq!(code, -100);
                assert_eq!(message, "bad sql");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_prepare_and_execute_select_with_rows() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code = query handle
        data.extend_from_slice(&7i32.to_be_bytes());
        // result cache lifetime
        data.extend_from_slice(&0i32.to_be_bytes());
        // statement type (SELECT = 21)
        data.push(StatementType::Select as u8);
        // bind count
        data.extend_from_slice(&0i32.to_be_bytes());
        // is_updatable
        data.push(0);
        // column count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // column metadata
        data.extend_from_slice(&build_column_meta(DataType::Int as u8, "val"));
        // total_tuple_count
        data.extend_from_slice(&1i32.to_be_bytes());
        // cache_reusable
        data.push(0);
        // result count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // result info
        data.extend_from_slice(&build_result_info(StatementType::Select as u8, 1));

        // proto_version=1, no includes_column_info or shard_id

        // inline fetch data for SELECT
        // fetch_code
        data.extend_from_slice(&0i32.to_be_bytes());
        // tuple_count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // row: index + OID + col(size=4, val=99)
        data.extend_from_slice(&1i32.to_be_bytes());
        data.extend_from_slice(&[0u8; SIZE_OID]);
        data.extend_from_slice(&4i32.to_be_bytes());
        data.extend_from_slice(&99i32.to_be_bytes());

        let (result, _) = parse_prepare_and_execute(&data, 1).unwrap();
        assert_eq!(result.query_handle, 7);
        assert_eq!(result.statement_type, StatementType::Select);
        assert_eq!(result.columns.len(), 1);
        assert_eq!(result.columns[0].name, "val");
        assert_eq!(result.tuple_count, 1);
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0][0], Value::Int(99));
    }

    #[test]
    fn test_parse_execute_select_with_rows() {
        let col = ColumnMetaData {
            column_type: DataType::String,
            scale: 0,
            precision: 255,
            name: "name".to_string(),
            real_name: "name".to_string(),
            table_name: "t".to_string(),
            is_nullable: true,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // response code = total_tuple_count
        data.extend_from_slice(&1i32.to_be_bytes());
        // cache_reusable
        data.push(0);
        // result count = 1
        data.extend_from_slice(&1i32.to_be_bytes());
        // result info
        data.extend_from_slice(&build_result_info(StatementType::Select as u8, 1));

        // proto_version=1, no extras

        // inline fetch for SELECT
        data.extend_from_slice(&0i32.to_be_bytes()); // fetch_code
        data.extend_from_slice(&1i32.to_be_bytes()); // tuple_count

        // row data
        data.extend_from_slice(&1i32.to_be_bytes()); // row_index
        data.extend_from_slice(&[0u8; SIZE_OID]); // OID
        let val = b"world\0";
        data.extend_from_slice(&(val.len() as i32).to_be_bytes());
        data.extend_from_slice(val);

        let (result, _) = parse_execute(&data, &[col], StatementType::Select, 1).unwrap();
        assert_eq!(result.total_tuple_count, 1);
        assert_eq!(result.tuple_count, 1);
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0][0], Value::String("world".to_string()));
    }

    #[test]
    fn test_parse_row_data_null_typed_column() {
        // Test CALL/SP result type detection: column with Null type gets type from first byte
        let col = ColumnMetaData {
            column_type: DataType::Null,
            scale: 0,
            precision: 255,
            name: "result".to_string(),
            real_name: "result".to_string(),
            table_name: "".to_string(),
            is_nullable: true,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // row_index
        data.extend_from_slice(&1i32.to_be_bytes());
        // OID
        data.extend_from_slice(&[0u8; SIZE_OID]);
        // column size = 5 (1 byte type + 4 bytes int)
        data.extend_from_slice(&5i32.to_be_bytes());
        // type byte = Int (4)
        data.push(DataType::Int as u8);
        // actual value: 42
        data.extend_from_slice(&42i32.to_be_bytes());

        let mut reader = PacketReader::new(&data);
        let rows = parse_row_data(&mut reader, 1, &[col], StatementType::Call).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Int(42));
    }

    #[test]
    fn test_parse_row_data_null_typed_column_null_value() {
        // Null-typed column with size=1 (type byte only, no data) → Null
        let col = ColumnMetaData {
            column_type: DataType::Null,
            scale: 0,
            precision: 255,
            name: "result".to_string(),
            real_name: "result".to_string(),
            table_name: "".to_string(),
            is_nullable: true,
            default_value: String::new(),
            is_auto_increment: false,
            is_unique_key: false,
            is_primary_key: false,
            is_foreign_key: false,
        };

        let mut data = Vec::new();
        // row_index
        data.extend_from_slice(&1i32.to_be_bytes());
        // OID
        data.extend_from_slice(&[0u8; SIZE_OID]);
        // column size = 1 (type byte only)
        data.extend_from_slice(&1i32.to_be_bytes());
        // type byte = Int, but actual_size after subtracting type byte = 0
        data.push(DataType::Int as u8);

        let mut reader = PacketReader::new(&data);
        let rows = parse_row_data(&mut reader, 1, &[col], StatementType::Call).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Null);
    }

    #[test]
    fn test_parse_execute_error() {
        let mut data = Vec::new();
        // CAS_INFO
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // negative response code = error
        data.extend_from_slice(&(-1i32).to_be_bytes());
        // error code + message
        data.extend_from_slice(&(-500i32).to_be_bytes());
        data.extend_from_slice(b"execute failed\0");

        let err = parse_execute(&data, &[], StatementType::Select, 1).unwrap_err();
        match err {
            ProtocolError::ServerError { code, message } => {
                assert_eq!(code, -500);
                assert_eq!(message, "execute failed");
            }
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn hostile_counts_are_errors_not_allocations() {
        for count in [-1, i32::MIN, i32::MAX] {
            let data = [0u8; 8];
            assert!(parse_column_metadata(&mut PacketReader::new(&data), count).is_err());
            assert!(parse_result_infos(&mut PacketReader::new(&data), count).is_err());
            let mut reader = PacketReader::new(&data);
            assert!(parse_row_data(&mut reader, count, &[], StatementType::Select).is_err());
        }
    }

    #[test]
    fn a_negative_fetch_tuple_count_is_an_error() {
        let mut data = vec![0u8; 8]; // CAS_INFO, response code 0
        data.extend_from_slice(&(-1i32).to_be_bytes());
        assert!(parse_fetch(&data, &[], StatementType::Select).is_err());
    }

    // The bytes of the tests below were recorded from CUBRID 11.4.7.

    fn column_of(type_bytes: &[u8]) -> ColumnMetaData {
        let mut w = crate::codec::PacketWriter::new();
        w.write_raw_bytes(type_bytes);
        w.write_short(0); // scale
        w.write_int(0); // precision
        for name in ["c", "c", "t"] {
            w.write_null_term_string(name);
        }
        w.write_byte(0);
        w.write_null_term_string("");
        w.write_filler(7);
        let bytes = w.into_bytes();
        parse_column_metadata(&mut PacketReader::new(&bytes), 1)
            .unwrap()
            .remove(0)
    }

    /// One row of columns with these type bytes and values, followed by `INT` 7.
    fn decode_row(cells: &[(&[u8], &[u8])]) -> Result<Vec<Value>, ProtocolError> {
        let mut columns: Vec<_> = cells.iter().map(|(t, _)| column_of(t)).collect();
        columns.push(column_of(&[0x80, 8]));
        let mut w = crate::codec::PacketWriter::new();
        w.write_int(1);
        w.write_filler(SIZE_OID);
        for (_, value) in cells {
            w.add_bytes(value);
        }
        w.add_int(7);
        let bytes = w.into_bytes();
        let mut reader = PacketReader::new(&bytes);
        let mut row = parse_row_data(&mut reader, 1, &columns, StatementType::Select)?.remove(0);
        assert_eq!(reader.remaining(), 0);
        assert_eq!(row.pop(), Some(Value::Int(7)));
        Ok(row)
    }

    #[test]
    fn collections_keep_their_type_and_elements() {
        assert_eq!(column_of(&[0xA0, 8]).column_type, DataType::Set);
        assert_eq!(column_of(&[0xC5, 2]).column_type, DataType::Multiset);
        assert_eq!(column_of(&[0xE0, 0]).column_type, DataType::Sequence);

        let set = [
            8, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 2,
        ];
        let multiset = [2, 0, 0, 0, 2, 0, 0, 0, 2, 0x61, 0, 0, 0, 0, 2, 0x61, 0];
        let with_null = [8, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0, 1, 255, 255, 255, 255];
        let empty = [8, 0, 0, 0, 0];
        let row = decode_row(&[
            (&[0xA0, 8], &set),
            (&[0xC5, 2], &multiset),
            (&[0xE0, 0], &with_null),
            (&[0xA0, 8], &empty),
        ])
        .unwrap();
        let empty = Collection {
            kind: CollectionKind::Set,
            element_type: DataType::Int,
            elements: Vec::new(),
        };
        assert_eq!(
            row,
            [
                Collection::new(CollectionKind::Set, [1, 2]).into(),
                Collection::new(CollectionKind::Multiset, ["a", "a"]).into(),
                Collection::new(CollectionKind::Sequence, [Some(1), None]).into(),
                Value::Collection(empty),
            ]
        );
    }

    #[test]
    fn a_collection_count_is_bounded_by_its_own_size() {
        let hundred_elements = [8, 0, 0, 0, 100];
        let next_value = [0; 400];
        let error =
            decode_row(&[(&[0xA0, 8], &hundred_elements), (&[8], &next_value)]).unwrap_err();
        assert!(
            error.to_string().contains("does not fit in 0 bytes"),
            "{error}"
        );
    }

    #[test]
    fn lob_and_object_values_are_references() {
        let mut blob = vec![0, 0, 0, 33, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7];
        blob.extend_from_slice(b"file:a\0");
        let object = [0, 0, 0x10, 0xC1, 0, 2, 0, 0];
        let row = decode_row(&[(&[0x80, 23], &blob), (&[0x80, 19], &object)]).unwrap();
        assert_eq!(
            row,
            [
                Value::Lob(Lob {
                    kind: LobKind::Blob,
                    size: 2,
                    locator: "file:a".to_string(),
                }),
                Value::Oid(Oid {
                    page: 4289,
                    slot: 2,
                    volume: 0,
                }),
            ]
        );
    }

    /// `SELECT ?` announces type 0 and puts the type in front of the value.
    #[test]
    fn a_bound_value_in_a_select_list_carries_its_own_type() {
        let untyped = [0x80, 0];
        let set = [0xA0, 8, 8, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 5];
        let row = decode_row(&[
            (&untyped, &[0x85, 8, 0, 0, 0, 7]),
            (&untyped, &[0x85, 1, 0xED, 0x95, 0x9C, 0]),
            (&untyped, &set),
            (&untyped, &[]),
        ])
        .unwrap();
        assert_eq!(
            row,
            [
                Value::Int(7),
                Value::from("한"),
                Collection::new(CollectionKind::Set, [5]).into(),
                Value::Null,
            ]
        );
    }

    fn from_hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    /// The replies to PREPARE and EXECUTE of `SELECT id + ?, SUM(id * ?) OVER (),
    /// COALESCE(NULL, ?), ? + NULL FROM t` with `id` 2 and the values 1, 2, '한' and 1.
    #[test]
    fn an_expression_with_a_bound_value_carries_its_own_type() {
        let prepared = from_hex(
            "01fffffb00000008ffffffff1500000004000000000480000000000000000000000869642b203f3a30\
             0000000001000000000100000000000100000000000000008000000000000000000000167375\
             6d2869642a203f3a312029206f7665722028290000000001000000000100000000000100000000\
             00000000800000000000000000000016636f616c65736365286e756c6c2c20203f3a3220290000\
             0000010000000001000000000001000000000000000080000000000000000000000a3f3a33202b\
             6e756c6c000000000100000000010000000000010000000000000000",
        );
        let executed = from_hex(
            "00fffffb0000000100000000011500000001000000000000000000000000000000\
             0000fffffffe000000000000000100000001000000000000000000000006850800000003\
             00000006850800000004000000068501ed959c00ffffffff01",
        );
        let (statement, _) = parse_prepare(&prepared).unwrap();
        let types: Vec<_> = statement.columns.iter().map(|c| c.column_type).collect();
        assert_eq!(types, [DataType::Null; 4]);
        let (result, _) = parse_execute(
            &executed,
            &statement.columns,
            statement.statement_type,
            CAS_PROTOCOL_VERSION.into(),
        )
        .unwrap();
        assert_eq!(
            result.rows,
            [[Value::Int(3), Value::Int(4), Value::from("한"), Value::Null]]
        );
    }

    /// Values of `SELECT <column> + ?`. The low bits of the first byte are the charset: 5 is
    /// UTF-8, and 3 was recorded from CUBRID 10.2. The other bytes are from 11.4. The one-byte form
    /// was recorded with a client that announced protocol version 6.
    #[test]
    fn a_value_with_its_own_type_has_one_or_two_type_bytes() {
        let cases: [(&[u8], Value); 9] = [
            (&[0x85, 8, 0, 0, 0, 2], Value::Int(2)),
            (&[0x83, 8, 0, 0, 0, 2], Value::Int(2)),
            (&[8, 0, 0, 0, 2], Value::Int(2)),
            (&[0x85, 21, 0, 0, 0, 0, 0, 0, 0, 4], Value::Long(4)),
            (&[0x85, 11, 0x40, 0x20, 0, 0], Value::Float(2.5)),
            (
                &[0x85, 12, 0x40, 0x0C, 0, 0, 0, 0, 0, 0],
                Value::Double(3.5),
            ),
            (&[0x85, 7, 0x32, 0x2E, 0x32, 0x35, 0], Value::from("2.25")),
            (&[0x85, 2, 0x61, 0], Value::from("a")),
            (
                &[0x85, 13, 0x07, 0xE8, 0, 1, 0, 3],
                Value::Date {
                    year: 2024,
                    month: 1,
                    day: 3,
                },
            ),
        ];
        for (bytes, expected) in cases {
            let row = decode_row(&[(&[0x80, 0], bytes)]).unwrap();
            assert_eq!(row, [expected], "{bytes:?}");
        }
    }

    /// `EVALUATE JSON_OBJECT('a', 1)`: the server sends the text without a type in front of
    /// it. No JSON text starts with a byte that is a type code.
    #[test]
    fn json_without_a_type_is_an_error() {
        let fetched = from_hex(
            "00fffffb00000000000000010000000100000000000000000000\
             00087b2261223a317d0001",
        );
        let error =
            parse_fetch(&fetched, &[column_of(&[0x85, 0])], StatementType::Evaluate).unwrap_err();
        assert!(matches!(error, ProtocolError::UnsupportedType(b'{')));
        for first in b"{[\"-0123456789tfn" {
            assert_eq!(DataType::from_u8(*first), None);
        }
    }

    #[test]
    fn values_that_do_not_match_their_type_are_errors() {
        let cases: [(&[u8], &[u8]); 10] = [
            (&[8], &[0, 0, 0, 1, 0]),                       // INT with 5 bytes
            (&[9], &[0, 0, 0, 1]),                          // SMALLINT with 4 bytes
            (&[0], &[99, 1]),                               // unknown type
            (&[0], &[0x80]),                                // type cut short
            (&[0], &[0x85, 8, 0, 0]),                       // own type INT with 2 bytes
            (&[0], &[8, 0, 0]),                             // the same after one type byte
            (&[0xA0, 8], &[8, 0x7F, 0xFF, 0xFF, 0xFF]),     // impossible count
            (&[0xA0, 8], &[8, 0, 0, 0, 0, 1]),              // bytes left over
            (&[0xA0, 8], &[16, 0, 0, 0, 1, 0, 0, 0, 1, 8]), // nested collection
            (&[23], &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), // unknown LOB
        ];
        for (column, value) in cases {
            assert!(
                decode_row(&[(column, value)]).is_err(),
                "{column:?} {value:?}"
            );
        }
    }
}
